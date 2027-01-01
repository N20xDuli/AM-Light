use super::*;

impl AppUi {
    /// Checks NetEase copyright / VIP access before playback. Returns `false` if playback should abort.
    pub(in crate::app_ui) fn check_netease_track_play_access(
        &mut self,
        tr: &AgentTrackInput,
    ) -> bool {
        if self.settings.playback_backend == PlaybackBackend::CustomSource
            || self.effective_playing_backend() == PlaybackBackend::CustomSource
        {
            return true;
        }
        if !(tr.id.starts_with("ne:") || tr.kind.as_deref() == Some("ne-song")) {
            return true;
        }
        let acc = netease_api::inspect_ne_track_access(tr);
        match acc.play {
            netease_api::NePlayAccess::Unavailable => {
                if !ne_track_blocked(tr, self.netease_account.is_vip) {
                    return true;
                }
                if let Some((msg, is_err)) = acc.play_blocked_banner(&tr.name) {
                    self.set_banner(msg, is_err);
                }
                false
            }
            netease_api::NePlayAccess::TrialOnly => {
                if !self.netease_account.is_vip || acc.is_paid_album {
                    if let Some((msg, is_err)) = acc.play_blocked_banner(&tr.name) {
                        self.set_banner(msg, is_err);
                    }
                }
                true
            }
            netease_api::NePlayAccess::Full => true,
        }
    }

    pub(in crate::app_ui) fn play_tracks_async(&mut self, tracks: Vec<AgentTrackInput>, start_index: usize) {
        self.play_tracks_async_for_backend(tracks, start_index, None, None);
    }

    /// Plays any tracklist — if the list spans multiple playback engines (e.g. Apple Music + NetEase +
    /// QQ + `am-pending:` in a hybrid/virtual playlist or merged search), activates the unified mixed
    /// `hybrid_queue` so ZERO tracks are dropped and Next/Prev/auto-advance seamlessly cross engines!
    pub fn play_tracklist_unified(
        &mut self,
        list: Vec<AgentTrackInput>,
        start_index: usize,
        container_id: Option<String>,
    ) {
        if list.is_empty() {
            return;
        }
        let clamped = start_index.min(list.len() - 1);
        let fallback_be = self.settings.playback_backend;
        let first_be = track_playback_backend(&list[0], fallback_be);
        let is_mixed = list.len() > 1
            && list
                .iter()
                .any(|t| track_playback_backend(t, fallback_be) != first_be);
        if is_mixed {
            self.hybrid_original_queue.clear();
            self.hybrid_queue = list;
            self.hybrid_queue_index = clamped;
            if self.shuffle_on && self.hybrid_queue.len() > 1 {
                let seed = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64)
                    ^ self.hybrid_queue_ver.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                self.hybrid_queue_index = hot_enable_shuffle(
                    &mut self.hybrid_queue,
                    &mut self.hybrid_original_queue,
                    self.hybrid_queue_index,
                    seed,
                );
            }
            self.hybrid_queue_active = true;
            self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
            self.set_all_engines_repeat(RepeatMode::Off);
            let play_idx = self.hybrid_queue_index;
            self.play_single_hybrid_track_at(play_idx, container_id);
        } else {
            self.play_tracks_async_for_backend(list, clamped, container_id, None);
        }
    }

    pub(in crate::app_ui) fn is_current_nav_context_local(&self) -> bool {
        let is_local_id = |id: &str| {
            id.starts_with("local:") || id.starts_with("webdav:") || id.starts_with("subsonic:")
        };
        let is_local_kind = |kind: &str| {
            kind.starts_with("local-")
                || kind.starts_with("webdav-")
                || kind.starts_with("subsonic-")
        };
        if self.route == PageRoute::LocalMusic {
            return true;
        }
        if matches!(&self.route, PageRoute::ContainerDetail { kind, .. } if is_local_kind(kind)) {
            return true;
        }
        if let Some(ref cm) = self.context_menu {
            match &cm.target {
                ContextMenuTarget::Track(tr) if is_local_id(&tr.id) => return true,
                ContextMenuTarget::Container { kind, .. } if is_local_kind(kind) => return true,
                ContextMenuTarget::PlaylistCard { card, .. } if is_local_kind(&card.kind) => {
                    return true;
                }
                ContextMenuTarget::NowPlaying
                    if self.smtc.adam_id.as_deref().is_some_and(is_local_id) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        if self.show_lyrics_overlay && self.smtc.adam_id.as_deref().is_some_and(is_local_id) {
            return true;
        }
        false
    }

    pub(in crate::app_ui) fn navigate_to_artist_exact(&mut self, artist_name: String) {
        let is_local_ctx = self.is_current_nav_context_local();
        self.context_menu = None;
        self.show_more_popover = false;
        self.more_popover_artist_submenu_open = false;
        if let Some(ap) = self.artist_picker_modal.take() {
            self.closing_artist_picker_modal = Some(ap);
        }
        let clean = artist_name.trim().to_string();
        if clean.is_empty() {
            return;
        }
        #[cfg(test)]
        {
            self.test_artist_lookup = Some(clean.clone());
        }
        let backend = if is_local_ctx {
            PlaybackBackend::Local
        } else {
            self.settings.playback_backend
        };
        let norm_key = clean.to_lowercase();
        // Fast path 1: instant cache / already-loaded library artist match (0 ms, zero search RTT).
        let cached_hit = self
            .artist_name_id_cache
            .get(&(backend, norm_key.clone()))
            .cloned()
            .or_else(|| {
                self.lib_cards.get("artists").and_then(|cards| {
                    cards.iter().find_map(|c| {
                        (is_artist_media_kind(&c.kind)
                            && c.title.trim().eq_ignore_ascii_case(&clean))
                        .then(|| {
                            (
                                c.kind.clone(),
                                c.id.clone(),
                                c.title.clone(),
                                c.artwork_url.clone(),
                            )
                        })
                    })
                })
            });
        if let Some((kind, id, name, art)) = cached_hit {
            if self.show_lyrics_overlay {
                self.show_lyrics_overlay = false;
                self.sync_fullscreen_eligibility();
                self.update_viz_subscription();
            }
            self.pending_detail_id = id.clone();
            self.pending_detail_title = name.clone();
            self.pending_detail_artwork = art;
            self.pending_detail_motion_url = None;
            self.navigate_to(PageRoute::ContainerDetail {
                kind,
                id,
                title_hint: name,
            });
            return;
        }
        // Fast path 2: immediately transition to the circular artist loading page while resolving ID.
        if self.wake_hwnd != 0 {
            let pending_kind = match backend {
                PlaybackBackend::NetEase => "ne-artist",
                PlaybackBackend::QQMusic => "qq-artist",
                PlaybackBackend::KuGou => "kg-artist",
                PlaybackBackend::Local => "local-artist",
                PlaybackBackend::Bilibili => "bili-up",
                PlaybackBackend::Spotify => "sp-artist",
                _ => "artists",
            }
            .to_string();
            let pending_id = format!("resolving:{clean}");
            if self.show_lyrics_overlay {
                self.show_lyrics_overlay = false;
                self.sync_fullscreen_eligibility();
                self.update_viz_subscription();
            }
            self.pending_detail_id = pending_id.clone();
            self.pending_detail_title = clean.clone();
            self.pending_detail_artwork = None;
            self.pending_detail_motion_url = None;
            self.navigate_to(PageRoute::ContainerDetail {
                kind: pending_kind,
                id: pending_id,
                title_hint: clean.clone(),
            });
        }
        let sf = self.settings.storefront.clone();
        let utok = self.am_user_token_opt();
        let ne_ck = non_empty_opt(&self.settings.netease_cookie);
        let qq_ck = non_empty_opt(&self.settings.qq_cookie);
        let kg_ck = non_empty_opt(&self.settings.kugou_cookie);
        let local_sources = self.settings.local_sources.clone();
        let bili_ck = non_empty_opt(&self.settings.bili_cookie);
        let sp_tok = self.settings.spotify_token.trim().to_string();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let found: Option<(String, String, String)> = match backend {
                PlaybackBackend::NetEase => {
                    netease_api::resolve_artist_by_name(&clean, ne_ck.as_deref())
                        .await
                        .map(|(id, nm)| ("ne-artist".to_string(), id, nm))
                }
                PlaybackBackend::QQMusic => {
                    qq_api::resolve_artist_by_name(&clean, qq_ck.as_deref())
                        .await
                        .map(|(id, nm)| ("qq-artist".to_string(), id, nm))
                }
                PlaybackBackend::KuGou => kugou_api::resolve_artist_by_name(&clean, kg_ck.as_deref())
                    .await
                    .map(|(id, nm)| ("kg-artist".to_string(), id, nm)),
                PlaybackBackend::Local => local_media::search_library(&local_sources, &clean)
                    .await
                    .ok()
                    .and_then(|sr| sr.artists.into_iter().next())
                    .map(|a| (a.kind, a.id, a.title)),
                PlaybackBackend::Bilibili => bilibili_api::resolve_up_by_name(&clean, bili_ck.as_deref())
                    .await
                    .ok()
                    .flatten()
                    .map(|(id, nm)| ("bili-up".to_string(), id, nm)),
                PlaybackBackend::Spotify => spotify_api::search(&clean, &sp_tok)
                    .await
                    .ok()
                    .and_then(|sr| sr.artists.into_iter().next())
                    .map(|a| (a.kind, a.id, a.title)),
                _ => am_api::resolve_artist_by_name(&clean, &sf, utok)
                    .await
                    .map(|(id, nm)| ("artists".to_string(), id, nm)),
            };
            if let Some((kind, id, name)) = found {
                let _ = tx.send(AsyncMsg::ResolvedArtistNav {
                    backend,
                    kind,
                    id,
                    name,
                });
            } else if get_active_playback_backend() == backend {
                let _ = tx.send(AsyncMsg::ResolvedArtistNavFailed {
                    backend,
                    name: clean.clone(),
                });
                let _ = tx.send(AsyncMsg::BannerError(format!(
                    "未找到艺人“{clean}”"
                )));
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn play_single_hybrid_track_at(&mut self, idx: usize, container_id: Option<String>) {
        if idx >= self.hybrid_queue.len() {
            return;
        }
        self.hybrid_queue_index = idx;
        self.hybrid_queue_active = true;
        self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
        let tr = self.hybrid_queue[idx].clone();
        let target_be = self.queued_track_backend(&tr, self.settings.playback_backend);
        self.play_tracks_async_for_backend_ex(vec![tr], 0, container_id, Some(target_be), true);
    }

    pub fn advance_hybrid_queue(&mut self, delta: isize) -> bool {
        if !self.hybrid_queue_active || self.hybrid_queue.is_empty() {
            return false;
        }
        let len = self.hybrid_queue.len() as isize;
        let cur = self.hybrid_queue_index as isize;
        let next_raw = cur + delta;
        if next_raw >= 0 && next_raw < len {
            self.play_single_hybrid_track_at(next_raw as usize, None);
            true
        } else if self.repeat_mode.is_active() || self.repeat_on {
            let wrapped = next_raw.rem_euclid(len) as usize;
            self.play_single_hybrid_track_at(wrapped, None);
            true
        } else {
            false
        }
    }

    pub(in crate::app_ui) fn play_tracks_async_for_backend(
        &mut self,
        tracks: Vec<AgentTrackInput>,
        start_index: usize,
        container_id: Option<String>,
        backend_override: Option<PlaybackBackend>,
    ) {
        self.play_tracks_async_for_backend_ex(tracks, start_index, container_id, backend_override, false);
    }

    pub(in crate::app_ui) fn play_tracks_async_for_backend_ex(
        &mut self,
        tracks: Vec<AgentTrackInput>,
        start_index: usize,
        container_id: Option<String>,
        backend_override: Option<PlaybackBackend>,
        preserve_hybrid_queue: bool,
    ) {
        if tracks.is_empty() {
            return;
        }
        self.optimistic_pause_until = None;
        self.clear_netease_personal_fm();
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
        let auto = self.auto_starting;
        if !auto {
            self.note_user_navigation();
        }
        self.pending_hybrid_start = None;
        self.new_start_request();
        let ticket = self.start_ticket();
        let clamped_idx = start_index.min(tracks.len() - 1);
        let first_id = tracks[clamped_idx].id.clone();
        let fallback_be = backend_override.unwrap_or(self.settings.playback_backend);
        let target_be = track_playback_backend(&tracks[clamped_idx], fallback_be);

        if target_be.uses_native_stream_player() {
            let is_am_pending = first_id.starts_with(am_import::AM_PENDING_ID_PREFIX);
            let is_ne = target_be == PlaybackBackend::NetEase && !is_am_pending;
            let tag = if is_am_pending {
                "am-pending"
            } else {
                match target_be {
                    PlaybackBackend::Local => "local",
                    PlaybackBackend::Bilibili => "bilibili",
                    PlaybackBackend::QQMusic => "qqmusic",
                    PlaybackBackend::KuGou => "kugou",
                    PlaybackBackend::CustomSource => "custom-source",
                    PlaybackBackend::ApplePodcasts => "podcasts",
                    PlaybackBackend::AppleMusicWeb => "web-am",
                    _ => "netease",
                }
            }
            .to_string();
            let target_track = tracks[clamped_idx].clone();
            // Strict single-song mutual exclusion + bind playback controls/progress bar to `target_be`!
            if target_be != PlaybackBackend::Bilibili {
                self.bili_video_engine.cancel_portrait_preload(true);
            }
            self.activate_playing_backend_ex(target_be, preserve_hybrid_queue);
            if is_ne && self.listen_together.in_room {
                self.report_listen_together_local_play(&tracks, clamped_idx);
            }
            // Immediately stop outgoing WASAPI audio & lock playhead at 0:00 while resolving the new track!
            // The new list becomes the live queue at once: should its first song fail, Play and
            // Next still act on what the user chose. (A UI without a window must not mark the
            // shared player active.)
            let (transition_gen, live_index) = if self.wake_hwnd != 0 || native_player::is_active()
            {
                native_player::begin_track_transition_with_queue(&tag, &tracks, clamped_idx)
            } else {
                (native_player::begin_track_transition_gen(), None)
            };
            if auto {
                native_player::mark_auto_start(transition_gen);
            }
            let queue_replace = match live_index {
                Some(_) => None,
                None => Some((tracks, clamped_idx)),
            };
            self.begin_optimistic_playback_loading(Some(&target_track), container_id);
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            let track_title_notice = target_track.name.clone();
            let resolve_timeout_secs = if target_be == PlaybackBackend::AppleMusicWeb { 120 } else { 25 };
            self.rt.spawn(async move {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(resolve_timeout_secs),
                    resolve_and_start_native_track(
                        &tag,
                        queue_replace,
                        live_index,
                        &target_track,
                        Some(transition_gen),
                    ),
                )
                .await
                {
                    Ok(Ok(mut st)) => {
                        let active_now = get_active_playing_backend();
                        let handed_over_to_cs = active_now == PlaybackBackend::CustomSource
                            && matches!(
                                target_be,
                                PlaybackBackend::NetEase
                                    | PlaybackBackend::QQMusic
                                    | PlaybackBackend::KuGou
                            );
                        if active_now != target_be && !handed_over_to_cs {
                            let _ = tokio::task::spawn_blocking(|| {
                                let _ = native_player::stop_and_clear_timed(
                                    std::time::Duration::from_millis(400),
                                );
                            })
                            .await;
                            return;
                        }
                        if handed_over_to_cs {
                            let _ = tokio::task::spawn_blocking(|| {
                                let _ = native_player::set_backend_tag("custom-source");
                            })
                            .await;
                            st.backend_mode = "custom-source".to_string();
                        }
                        if is_ne
                            && st
                                .audio_quality
                                .as_deref()
                                .is_some_and(|q| q.contains("试听"))
                        {
                            let _ = tx.send(AsyncMsg::BannerNotice(format!(
                                "《{track_title_notice}》为试听片段，登录黑胶 VIP 账号后可完整播放"
                            )));
                        }
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                    }
                    Ok(Err(e)) => {
                        if !native_player::is_download_cancelled_err(&e) {
                            fail_native_start(transition_gen).await;
                            let _ = tx.send(ticket.failed(e, auto));
                        }
                    }
                    Err(_) => {
                        crate::logger::error(
                            "playback",
                            &format!(
                                "Native track start timed out after {}s (backend={:?})",
                                resolve_timeout_secs, target_be
                            ),
                        );
                        fail_native_start(transition_gen).await;
                        let _ = tx.send(ticket.failed("播放超时，请重试", auto));
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        if target_be == PlaybackBackend::Spotify {
            let tok = non_empty_opt(&self.settings.spotify_token);
            self.bili_video_engine.cancel_portrait_preload(true);
            self.activate_playing_backend_ex(PlaybackBackend::Spotify, preserve_hybrid_queue);
            self.begin_optimistic_playback_loading(tracks.get(clamped_idx), container_id);
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(25),
                    spotify_player::play_tracks(tracks, clamped_idx, tok.as_deref()),
                )
                .await
                {
                    Ok(Ok(mut st)) => {
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        if get_active_playing_backend() != PlaybackBackend::Spotify {
                            let _ = spotify_player::control("pause", None, tok.as_deref()).await;
                            return;
                        }
                        if !ticket.is_newest() {
                            return;
                        }
                        if ticket.is_paused() {
                            st = spotify_player::control("pause", None, tok.as_deref())
                                .await
                                .unwrap_or(st);
                        }
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        let _ = tx.send(ticket.failed(e, auto));
                    }
                    Err(_) => {
                        crate::logger::error("playback", "Spotify track start timed out after 25s");
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        let _ = tx.send(ticket.failed("播放超时，请重试", auto));
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        if target_be == PlaybackBackend::ExternalSmtc {
            #[cfg(test)]
            if self.test_base_queue.is_some() {
                self.test_base_queue = Some(tracks);
            }
            self.set_banner("外置 SMTC 模式下请在原播放器中选择歌曲".to_string(), false);
            return;
        }

        if !self.settings.use_builtin_service {
            let aid = tracks[clamped_idx].effective_adam_id();
            let uri = format!(
                "https://music.apple.com/{}/song/{aid}",
                self.settings.storefront
            );
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    am_api::launch_official_apple_music_uri(&uri)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                if let Err(e) = res {
                    let _ = tx.send(AsyncMsg::BannerError(e));
                    Self::post_ui_wake(hwnd);
                }
            });
            return;
        }
        self.bili_video_engine.cancel_portrait_preload(true);
        self.activate_playing_backend_ex(PlaybackBackend::AppleMusicNative, preserve_hybrid_queue);
        self.begin_optimistic_playback_loading(tracks.get(clamped_idx), container_id);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            match tokio::time::timeout(
                std::time::Duration::from_secs(25),
                tokio::task::spawn_blocking(move || am_agent::play_tracks(tracks, clamped_idx)),
            )
            .await
            {
                Ok(Ok(Ok(mut st))) => {
                    if get_active_playing_backend() != PlaybackBackend::AppleMusicNative {
                        let _ = tokio::task::spawn_blocking(|| am_agent::control("pause", None)).await;
                        return;
                    }
                    if !ticket.is_newest() {
                        return;
                    }
                    if ticket.is_paused() {
                        let paused =
                            tokio::task::spawn_blocking(|| am_agent::control("pause", None)).await;
                        if let Ok(Ok(now)) = paused {
                            st = now;
                        }
                    }
                    let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                }
                Ok(Ok(Err(e))) => {
                    let _ = tx.send(ticket.failed(e, auto));
                }
                Ok(Err(e)) => {
                    let _ = tx.send(ticket.failed(e.to_string(), auto));
                }
                Err(_) => {
                    crate::logger::error("playback", "AM Native track start timed out after 25s");
                    let _ = tx.send(ticket.failed("播放超时，请重试", auto));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    /// Jumps directly to `base_idx` inside the active backend's live playback queue WITHOUT
    /// overwriting `original_queue` or double-shuffling when Shuffle is active.
    pub(in crate::app_ui) fn jump_to_base_queue_index(
        &mut self,
        base_idx: usize,
        base: Vec<AgentTrackInput>,
        playing_be: PlaybackBackend,
    ) {
        if base.is_empty() {
            return;
        }
        let clamped = base_idx.min(base.len() - 1);
        self.note_user_navigation();
        self.new_start_request();
        let ticket = self.start_ticket();
        self.optimistic_pause_until = None;
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);

        if playing_be.uses_native_stream_player() {
            if playing_be == PlaybackBackend::Bilibili
                && (self.is_bili_video_mode() || self.bili_video_stage.open)
            {
                crate::native_player::set_bili_video_startup_hold(true);
                self.bili_video_engine.stop();
                self.bili_video_stage.presented_frame_session_id = 0;
                self.bili_video_engine.set_startup_hold(true);
                if self.wake_hwnd != 0 {
                    self.bili_video_stage.active_track_id.clear();
                    self.bili_video_stage.active_bvid.clear();
                    self.bili_video_stage.active_cid = 0;
                }
            }
            self.begin_optimistic_playback_loading(base.get(clamped), None);
            if self.wake_hwnd == 0 {
                let _ = native_player::jump_to_queue_index(clamped);
                return;
            }
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                match tokio::task::spawn_blocking(move || native_player::jump_to_queue_index(clamped))
                    .await
                {
                    Ok(Ok(st)) => {
                        if ticket.is_newest() {
                            let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                        }
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(ticket.failed(e, false));
                    }
                    Err(e) => {
                        let _ = tx.send(ticket.failed(e.to_string(), false));
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        if playing_be == PlaybackBackend::Spotify {
            let tok = non_empty_opt(&self.settings.spotify_token);
            self.begin_optimistic_playback_loading(base.get(clamped), None);
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(25),
                    spotify_player::jump_to_queue_index(clamped, tok.as_deref()),
                )
                .await
                {
                    Ok(Ok(mut st)) => {
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        if ticket.is_newest() {
                            if ticket.is_paused() {
                                st = spotify_player::control("pause", None, tok.as_deref())
                                    .await
                                    .unwrap_or(st);
                            }
                            let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                        }
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(AsyncMsg::SpotifyStatusUpdated(
                            spotify_player::get_status(),
                        ));
                        let _ = tx.send(ticket.failed(e, false));
                    }
                    Err(_) => {
                        let _ = tx.send(ticket.failed("播放超时，请重试", false));
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        if playing_be == PlaybackBackend::AppleMusicNative && self.settings.use_builtin_service {
            self.begin_optimistic_playback_loading(base.get(clamped), None);
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(25),
                    tokio::task::spawn_blocking(move || am_agent::jump_to_queue_index(clamped)),
                )
                .await
                {
                    Ok(Ok(Ok(mut st))) => {
                        if ticket.is_newest() {
                            if ticket.is_paused() {
                                let paused =
                                    tokio::task::spawn_blocking(|| am_agent::control("pause", None)).await;
                                if let Ok(Ok(now)) = paused {
                                    st = now;
                                }
                            }
                            let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                        }
                    }
                    Ok(Ok(Err(e))) => {
                        let _ = tx.send(ticket.failed(e, false));
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(ticket.failed(e.to_string(), false));
                    }
                    Err(_) => {
                        let _ = tx.send(ticket.failed("播放超时，请重试", false));
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        self.play_tracks_async_for_backend(base, clamped, None, Some(playing_be));
    }

    /// Whether the last skip was sent and the song it left is still shown.
    fn is_skip_settling(&self) -> bool {
        const LONGEST: std::time::Duration = std::time::Duration::from_secs(5);
        self.skipped_from.as_ref().is_some_and(|(at, id, title)| {
            at.elapsed() < LONGEST && *id == self.smtc.adam_id && *title == self.smtc.title
        })
    }

    /// What to say when there is no next (or previous) song in the list Spotify plays.
    fn spotify_list_ends(&self, forward: bool) -> Option<&'static str> {
        let base = self.base_queue_tracks();
        let at = self.current_base_index(&base)?;
        // Which of two equal songs is playing is not known.
        if base.iter().filter(|t| same_queue_song(t, &base[at])).count() > 1 {
            return None;
        }
        if forward {
            (at + 1 == base.len()).then_some("已是最后一首")
        } else {
            (at == 0).then_some("已是第一首")
        }
    }

    /// Whether the built-in player rests at the end of a song that others follow.
    fn rests_before_next_song(&self, backend: PlaybackBackend) -> bool {
        backend.uses_native_stream_player()
            && !self.playback_loading
            && !self.repeat_mode.is_one()
            // Not after a seek back into the song.
            && self.smtc.position_sec + 3.0 >= self.smtc.duration_sec
            && native_player::ended_naturally()
            && (!self.play_next_queue.is_empty()
                || self.repeat_mode.is_active()
                || if self.hybrid_queue_active {
                    self.hybrid_queue_index + 1 < self.hybrid_queue.len()
                } else {
                    native_player::get_queue_index() + 1 < native_player::queue_len()
                })
    }

    pub(in crate::app_ui) fn control_player(&mut self, action: &str, seek_sec: Option<f64>) {
        let backend = self.effective_playing_backend();
        // Deterministically resolve `"toggle"` on the UI thread into explicit `"pause"` / `"play"`
        // BEFORE mutating optimistic UI state or calling `am_agent::notify_optimistic_pause()`
        // so backends never interpret an already-paused optimistic snapshot as resume!
        let effective_act: &str = if action.eq_ignore_ascii_case("toggle") {
            if self.smtc.status == "Playing" || self.playback_loading {
                "pause"
            } else {
                "play"
            }
        } else {
            action
        };
        if let Some(sec) = seek_sec {
            if !sec.is_finite() {
                return;
            }
        }

        if !self.bili_video_stage.internal_seek_pause_guard {
            match effective_act.to_ascii_lowercase().as_str() {
                "pause" | "stop" => {
                    self.paused_by_user = true;
                    self.newest_start.send_modify(|n| n.paused = true);
                }
                "play" => {
                    self.paused_by_user = false;
                    self.newest_start.send_modify(|n| n.paused = false);
                }
                _ => {}
            }
        }
        // Stopped by the sleep timer at the end of a song: that song has been heard.
        if effective_act == "play"
            && !self.bili_video_stage.internal_seek_pause_guard
            && self.rests_before_next_song(backend)
        {
            return self.control_player("next", None);
        }
        let is_next = effective_act.eq_ignore_ascii_case("next");
        let is_prev = effective_act.eq_ignore_ascii_case("prev");
        let is_bili_video_nav = (is_next || is_prev)
            && ((backend == PlaybackBackend::Bilibili
                && (self.is_bili_video_mode() || self.bili_video_stage.open))
                || (self.bili_video_stage.open && self.is_playing_bilibili_track()));
        let is_prev_restart_only =
            is_prev && self.smtc.position_sec > native_player::PREVIOUS_RESTARTS_AFTER_SEC && !self.playback_loading;

        if !self.bili_video_stage.internal_seek_pause_guard
            && (is_next
                || is_prev
                || effective_act.eq_ignore_ascii_case("pause")
                || effective_act.eq_ignore_ascii_case("play")
                || effective_act.eq_ignore_ascii_case("stop"))
        {
            self.clear_bili_video_seek_wait();
            let launch_blocking = self.bili_video_stage.is_launch_anim_active();
            if is_bili_video_nav && !is_prev_restart_only {
                crate::native_player::set_bili_video_startup_hold(true);
                self.bili_video_engine.set_startup_hold(true);
            } else if launch_blocking && effective_act.eq_ignore_ascii_case("pause") {
                // User manually paused during cover-zoom launch hold: keep hold armed and stay
                // paused once zoom finishes.
                self.bili_video_stage.startup_resume_playing = false;
            } else if launch_blocking && effective_act.eq_ignore_ascii_case("play") {
                // Never unpause mid-zoom; record desire to resume once cover zoom completes.
                self.bili_video_stage.startup_resume_playing = true;
                return;
            } else if !is_bili_video_nav {
                crate::native_player::set_bili_video_startup_hold(false);
                self.clear_bili_video_startup_wait();
            }
        }

        if is_next || is_prev {
            self.note_user_navigation();
            self.player_fx.skipped(is_next);
        }
        if is_next && !self.play_next_queue.is_empty() && is_bili_video_nav {
            self.bili_video_engine.stop();
            self.bili_video_stage.presented_frame_session_id = 0;
        }
        if is_next && self.play_queued_next() {
            return;
        }
        if self.control_pending_hybrid_song(effective_act, seek_sec) {
            return;
        }

        if is_next || is_prev {
            if backend != PlaybackBackend::ExternalSmtc
                && !self.has_active_playback()
                && !self.hybrid_queue_active
            {
                if is_bili_video_nav && !is_prev_restart_only {
                    crate::native_player::set_bili_video_startup_hold(false);
                    self.bili_video_engine.set_startup_hold(false);
                }
                self.set_banner("未在播放".to_string(), false);
                return;
            }
            if self.hybrid_queue_active {
                let wraps_hybrid = self.repeat_mode.is_active() || self.repeat_on;
                if is_next {
                    let can_advance = !self.hybrid_queue.is_empty()
                        && (self.hybrid_queue_index + 1 < self.hybrid_queue.len() || wraps_hybrid);
                    if can_advance && is_bili_video_nav {
                        self.bili_video_engine.stop();
                        self.bili_video_stage.presented_frame_session_id = 0;
                    }
                    if self.advance_hybrid_queue(1) {
                        return;
                    }
                    if is_bili_video_nav {
                        crate::native_player::set_bili_video_startup_hold(false);
                        self.bili_video_engine.set_startup_hold(false);
                    }
                    self.set_banner("已是最后一首".to_string(), false);
                    return;
                } else {
                    let should_restart_only =
                        self.smtc.position_sec > native_player::PREVIOUS_RESTARTS_AFTER_SEC && !self.playback_loading;
                    if !should_restart_only {
                        let can_retreat = !self.hybrid_queue.is_empty()
                            && (self.hybrid_queue_index > 0 || wraps_hybrid);
                        if can_retreat && is_bili_video_nav {
                            self.bili_video_engine.stop();
                            self.bili_video_stage.presented_frame_session_id = 0;
                        }
                        if self.advance_hybrid_queue(-1) {
                            return;
                        }
                        if is_bili_video_nav {
                            crate::native_player::set_bili_video_startup_hold(false);
                            self.bili_video_engine.set_startup_hold(false);
                        }
                        self.set_banner("已是第一首".to_string(), false);
                        return;
                    }
                }
            }
            // These show the song before for a moment after a skip; it says nothing about where
            // the player is by then.
            let own_transport = matches!(backend, PlaybackBackend::Spotify);
            let settling = own_transport && self.is_skip_settling();
            // The other players restart a song well under way and stop at the ends of the list by
            // themselves.
            if own_transport
                && is_prev
                && !settling
                && !self.playback_loading
                && self.live_position() > native_player::PREVIOUS_RESTARTS_AFTER_SEC
            {
                self.control_player("seek", Some(0.0));
                return;
            }
            if backend == PlaybackBackend::Spotify
                && !settling
                && !self.hybrid_queue_active
                && !self.repeat_on
                && !self.repeat_mode.is_active()
            {
                if let Some(edge) = self.spotify_list_ends(is_next) {
                    self.set_banner(edge.to_string(), false);
                    return;
                }
            }
            if own_transport {
                self.skipped_from =
                    Some((Instant::now(), self.smtc.adam_id.clone(), self.smtc.title.clone()));
            }
        } else if (effective_act.eq_ignore_ascii_case("play")
            || effective_act.eq_ignore_ascii_case("pause")
            || effective_act.eq_ignore_ascii_case("stop")
            || effective_act.eq_ignore_ascii_case("seek"))
            && backend != PlaybackBackend::ExternalSmtc
            && !self.has_active_playback()
        {
            if effective_act.eq_ignore_ascii_case("play") {
                self.set_banner("请先选择歌曲".to_string(), false);
            }
            return;
        }

        if effective_act.eq_ignore_ascii_case("seek") {
            self.optimistic_pause_until = None;
            self.post_resume_sync_until = None;
            self.reset_playhead_startup_floor(false);
            if let Some(sec) = seek_sec {
                let clamped = sec.max(0.0);
                if backend == PlaybackBackend::AppleMusicNative {
                    am_agent::notify_optimistic_seek(clamped);
                }
                let seek_now = Instant::now();
                self.seek_antibounce_lock = Some((clamped, seek_now));
                self.smtc_optimistic_seek = Some((clamped, seek_now));
                self.smtc_seek_pre_univ = self
                    .smtc
                    .timeline_updated_univ
                    .max(self.last_smtc_timeline_univ);
                self.native_seek_wait_seq =
                    if backend.uses_native_stream_player() && native_player::is_active() {
                        native_player::notify_seek_dispatched()
                    } else {
                        0
                    };
                self.smtc.position_sec = clamped;
                self.playhead_anchor_sec = clamped;
                self.playhead_anchor_inst = seek_now;
                self.lyrics_view.animator.reset_word_clamps();
                self.sync_smtc_publisher(true);
            }
        } else if is_next || is_prev {
            self.optimistic_pause_until = None;
            self.post_resume_sync_until = None;
            self.seek_antibounce_lock = None;
            self.smtc_optimistic_seek = None;
            self.native_seek_wait_seq = 0;
            self.reset_playhead_startup_floor(false);
            // On native streaming backends, check queue occupancy BEFORE entering buffering state
            // so idle/empty or single-track non-repeating queues never stick the loading spinner!
            if backend.uses_native_stream_player() {
                let should_restart_only =
                    is_prev && self.smtc.position_sec > native_player::PREVIOUS_RESTARTS_AFTER_SEC && !self.playback_loading;
                let enforce_native_queue = self.wake_hwnd != 0
                    || (native_player::is_active()
                        && !self.smtc.title.is_empty()
                        && native_player::get_playback_state().title == self.smtc.title);
                let q_len = native_player::queue_len();
                let q_idx = native_player::get_queue_index();
                let at_edge = if is_next { q_idx + 1 >= q_len } else { q_idx == 0 };
                let wraps = self.repeat_on || self.repeat_mode.is_active();
                if enforce_native_queue && q_len == 0 {
                    if is_bili_video_nav && !is_prev_restart_only {
                        crate::native_player::set_bili_video_startup_hold(false);
                        self.bili_video_engine.set_startup_hold(false);
                    }
                    self.playback_loading = false;
                    self.playback_loading_started = None;
                    self.playback_loading_track_id = None;
                    self.playback_loading_container_id = None;
                    self.set_banner("未在播放".to_string(), false);
                    return;
                }
                if enforce_native_queue && !should_restart_only && at_edge && !wraps {
                    if is_bili_video_nav {
                        crate::native_player::set_bili_video_startup_hold(false);
                        self.bili_video_engine.set_startup_hold(false);
                    }
                    self.playback_loading = false;
                    self.playback_loading_started = None;
                    self.playback_loading_track_id = None;
                    self.playback_loading_container_id = None;
                    let msg = if is_next {
                        "已是最后一首"
                    } else {
                        "已是第一首"
                    };
                    self.set_banner(msg.to_string(), false);
                    return;
                }
                self.smtc.position_sec = 0.0;
                self.playhead_anchor_sec = 0.0;
                self.playhead_anchor_inst = Instant::now();
                self.smtc_anchor_calibrated = false;
                self.last_smtc_timeline_univ = 0;
                self.lyrics_view.animator.reset_word_clamps();
                if !should_restart_only {
                    self.new_start_request();
                    self.playback_loading = true;
                    self.playback_loading_started = Some(Instant::now());
                    self.playback_loading_track_id = None;
                    self.smtc.status = "Paused".to_string();
                    if is_bili_video_nav {
                        crate::native_player::set_bili_video_startup_hold(true);
                        self.bili_video_engine.stop();
                        self.bili_video_stage.presented_frame_session_id = 0;
                        self.bili_video_engine.set_startup_hold(true);
                        if self.wake_hwnd != 0 {
                            self.bili_video_stage.active_track_id.clear();
                            self.bili_video_stage.active_bvid.clear();
                            self.bili_video_stage.active_cid = 0;
                        }
                    }
                }
            }
        } else if effective_act.eq_ignore_ascii_case("pause") {
            let now = Instant::now();
            let was_playing = self.smtc.status == "Playing";
            let mut frozen_pos = if was_playing {
                if let Some((lock_target, lock_inst)) = self.seek_antibounce_lock {
                    let lock_elapsed = lock_inst.elapsed();
                    if lock_elapsed < std::time::Duration::from_millis(UNIFIED_SEEK_ANTIBOUNCE_MS) {
                        lock_target + lock_elapsed.as_secs_f64()
                    } else {
                        self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64()
                    }
                } else if backend == PlaybackBackend::AppleMusicNative {
                    if let Some((_, ref agent_status, live_pos, _, _)) =
                        am_agent::get_live_agent_playhead_ext()
                    {
                        if agent_status == "Playing" {
                            live_pos
                        } else {
                            self.playhead_anchor_sec
                                + self.playhead_anchor_inst.elapsed().as_secs_f64()
                        }
                    } else {
                        self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64()
                    }
                } else {
                    self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64()
                }
            } else {
                self.smtc.position_sec.max(0.0)
            };
            if self.smtc.duration_sec > 0.0 {
                frozen_pos = frozen_pos.min(self.smtc.duration_sec);
            }
            frozen_pos = frozen_pos.max(0.0);

            // Clicking Pause before playback starts must immediately exit loading/buffering state
            // so the play button and progress bar never stay stuck spinning for 14 seconds.
            self.playback_loading = false;
            self.playback_loading_started = None;
            self.playback_loading_track_id = None;
            self.playback_loading_container_id = None;
            self.smtc.status = "Paused".to_string();
            self.smtc.position_sec = frozen_pos;
            self.playhead_anchor_sec = frozen_pos;
            self.playhead_anchor_inst = now;
            if let Some((_, lock_inst)) = self.seek_antibounce_lock {
                if lock_inst.elapsed() < std::time::Duration::from_millis(UNIFIED_SEEK_ANTIBOUNCE_MS)
                {
                    self.seek_antibounce_lock = Some((frozen_pos, now));
                } else {
                    self.seek_antibounce_lock = None;
                }
            }
            if let Some((_, seek_inst)) = self.smtc_optimistic_seek {
                if seek_inst.elapsed().as_secs_f64() < 2.5 {
                    self.smtc_optimistic_seek = Some((frozen_pos, now));
                } else {
                    self.smtc_optimistic_seek = None;
                }
            }
            self.optimistic_pause_until = Some(now + std::time::Duration::from_millis(600));
            self.post_resume_sync_until = None;
            if was_playing {
                self.lyrics_view.reset_on_pause_resume();
            }
            if backend == PlaybackBackend::AppleMusicNative {
                am_agent::notify_optimistic_pause();
            }
            self.sync_smtc_publisher(true);
        } else if effective_act.eq_ignore_ascii_case("play")
            || effective_act.eq_ignore_ascii_case("stop")
        {
            self.optimistic_pause_until = None;
            if effective_act.eq_ignore_ascii_case("play") && self.smtc.status != "Playing" {
                self.post_resume_sync_until =
                    Some(Instant::now() + std::time::Duration::from_millis(2500));
                self.lyrics_view.reset_on_pause_resume();
            } else if effective_act.eq_ignore_ascii_case("stop") {
                self.post_resume_sync_until = None;
            }
            if backend == PlaybackBackend::AppleMusicNative {
                am_agent::clear_optimistic_pause();
            }
        }
        if backend == PlaybackBackend::NetEase
            && self.listen_together.in_room
            && !self
                .smtc
                .adam_id
                .as_deref()
                .unwrap_or_default()
                .starts_with(am_import::AM_PENDING_ID_PREFIX)
        {
            if is_next || is_prev {
                // Defer broadcast until `native_player` transitions so we send the REAL new songId via `GOTO`!
                self.listen_together.remote_loading_song_id = None;
                self.listen_together.remote_failed_retry = None;
                self.listen_together.remote_apply_guard_until = Instant::now();
                self.listen_together.pending_local_track_broadcast = true;
                self.listen_together.last_local_cmd_at = Instant::now();
            } else {
                self.report_listen_together_local_control(effective_act, seek_sec);
            }
        }
        if self.wake_hwnd == 0
            && !(backend == PlaybackBackend::AppleMusicNative && am_agent::is_agent_active())
            && !native_player::is_active()
            && !spotify_player::is_active()
        {
            return;
        }
        let act = effective_act.to_string();
        let dispatch_seq = self
            .control_dispatch_seq
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        let dispatch_seq_arc = self.control_dispatch_seq.clone();
        let coalesce_nav_or_seek = is_next || is_prev || act.eq_ignore_ascii_case("seek");
        let is_seek_cmd = act.eq_ignore_ascii_case("seek");
        let play_pause = (act.eq_ignore_ascii_case("play") || act.eq_ignore_ascii_case("pause"))
            .then(|| self.play_pause_lane.enter());
        let suppress_native_nav_snapshot = backend.uses_native_stream_player() && (is_next || is_prev);
        let native_nav = suppress_native_nav_snapshot.then(|| self.start_ticket());
        // The native player's Next and Previous start a song; other commands only failed to act.
        let failed = move |error: String| match &native_nav {
            Some(ticket) => ticket.failed(error, false),
            None => AsyncMsg::BannerError(error),
        };
        let builtin = self.settings.use_builtin_service;
        let sp_tok = non_empty_opt(&self.settings.spotify_token);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            if is_seek_cmd
                && dispatch_seq_arc.load(std::sync::atomic::Ordering::Acquire) != dispatch_seq
            {
                return;
            }
            let _turn = match &play_pause {
                Some(p) => match p.wait().await {
                    Some(turn) => Some(turn),
                    None => return,
                },
                None => None,
            };
            let act_for_log = act.clone();
            let tx_inner = tx.clone();
            let timed = tokio::time::timeout(std::time::Duration::from_secs(12), async move {
                let res = backends::backend_for(backend)
                    .control_transport(backends::TransportControlRequest {
                        action: act,
                        seek_sec,
                        spotify_token: sp_tok,
                        am_builtin_enabled: builtin,
                    })
                    .await;
                if backend == PlaybackBackend::Spotify {
                    let _ = tx_inner.send(AsyncMsg::SpotifyStatusUpdated(
                        spotify_player::get_status(),
                    ));
                }
                res
            })
            .await;
            match timed {
                Err(_elapsed) => {
                    crate::logger::error(
                        "playback",
                        &format!(
                            "control_player timed out after 12s (backend={:?}, action={})",
                            backend, act_for_log
                        ),
                    );
                    let _ = tx.send(failed("操作超时，请重试".to_string()));
                }
                Ok(Ok(st)) if suppress_native_nav_snapshot => {
                    // If backend returned idle/inactive state, clear `playback_loading` immediately
                    // so the buffering spinner NEVER sticks for 14s!
                    if !st.active && st.title.trim().is_empty() {
                        let _ = tx.send(AsyncMsg::ClearPlaybackLoading);
                    }
                }
                Ok(Ok(st)) => {
                    let outdated = match &play_pause {
                        Some(p) => !p.is_newest(),
                        None => {
                            coalesce_nav_or_seek
                                && dispatch_seq_arc.load(std::sync::atomic::Ordering::Acquire)
                                    != dispatch_seq
                        }
                    };
                    if !outdated {
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                    }
                }
                Ok(Err(e)) => {
                    if backend == PlaybackBackend::ExternalSmtc || is_seek_cmd {
                        let refresh = tokio::task::spawn_blocking(unified_playback_snapshot)
                            .await
                            .ok();
                        let _ = tx.send(AsyncMsg::PlaybackControlRejected { error: e, refresh });
                    } else {
                        let _ = tx.send(failed(e));
                    }
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn save_audio_prefs_async(&mut self, prefs: AudioPrefs) {
        self.audio_prefs = prefs.clone();
        runtime_ctx::set_audio_prefs(&self.audio_prefs);
        runtime_ctx::persist_audio_prefs(&self.audio_prefs);
        self.smtc_catalog_cache.clear();
        self.enriched_adam_ids.retain(|k| !k.starts_with("smtc:"));
        // The pure-Rust web backend applies quality locally (AudioPrefs is
        // read from runtime_ctx); it must not depend on AMPLibraryAgent being
        // installed/connected. Only sync the official agent for the native
        // backend, or opportunistically when an agent is already connected.
        if self.settings.playback_backend != PlaybackBackend::AppleMusicNative
            && !am_agent::is_agent_connected()
        {
            return;
        }
        let report_errors =
            self.settings.playback_backend == PlaybackBackend::AppleMusicNative;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            match tokio::task::spawn_blocking(move || am_agent::set_audio_prefs(prefs)).await {
                Ok(Ok(saved)) => {
                    let _ = tx.send(AsyncMsg::AudioPrefsLoaded(saved));
                    let snap = tokio::task::spawn_blocking(unified_playback_snapshot)
                        .await
                        .unwrap_or_default();
                    let _ = tx.send(AsyncMsg::PlaybackUpdated(snap));
                }
                Ok(Err(e)) => {
                    if report_errors {
                        let _ = tx.send(AsyncMsg::BannerError(e));
                    } else {
                        crate::logger::warn(
                            "audio_prefs",
                            &format!("optimistic AMPLibraryAgent sync failed: {e}"),
                        );
                    }
                }
                _ => {}
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn add_to_library_async(&self, kind: String, id: String) {
        let Some(utok) = self.am_user_token_opt() else {
            let _ = self
                .tx
                .send(AsyncMsg::BannerError("请先在设置中配置个人资料库授权".to_string()));
            Self::post_ui_wake(self.wake_hwnd);
            return;
        };
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            match am_api::add_to_library(&kind, &id, Some(utok), Some(sf)).await {
                Ok(()) => {
                    let _ = tx.send(AsyncMsg::AmLibraryItemAdded);
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::BannerError(e));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    /// Returns whether the currently playing track supports one-click like/favorite from the
    /// tray menu or global hotkey.
    pub fn can_like_current_track(&self) -> bool {
        let Some(aid) = self.smtc.adam_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if self.is_playing_bilibili_track() || aid.starts_with("bili:") {
            return !self.bili_video_stage.active_bvid.is_empty();
        }
        if self.is_netease_track(aid, None, true) {
            return !self.settings.netease_cookie.trim().is_empty();
        }
        !Self::is_foreign_am_track_id(aid) && non_empty_opt(&self.settings.user_token).is_some()
    }

    /// Returns whether `id`/`kind` belongs to NetEase Cloud Music without colliding with numeric
    /// Apple Music catalog IDs.
    pub(in crate::app_ui) fn is_netease_track(
        &self,
        id: &str,
        kind: Option<&str>,
        for_now_playing: bool,
    ) -> bool {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if trimmed.starts_with("ne:") || kind == Some("ne-song") {
            return true;
        }
        if !trimmed.contains(':') && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            let be = if for_now_playing {
                self.effective_playing_backend()
            } else {
                self.settings.playback_backend
            };
            return be == PlaybackBackend::NetEase;
        }
        false
    }

    #[cfg(test)]
    pub(in crate::app_ui) fn can_like_current_netease_track(&self) -> bool {
        let Some(aid) = self
            .smtc
            .adam_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        if self.is_playing_bilibili_track() || aid.starts_with("bili:") {
            return false;
        }
        self.is_netease_track(aid, None, true)
    }

    pub(in crate::app_ui) fn can_like_current_netease_or_am_track(&self) -> bool {
        let Some(aid) = self
            .smtc
            .adam_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        if self.is_playing_bilibili_track() || aid.starts_with("bili:") {
            return false;
        }
        if self.is_netease_track(aid, None, true) {
            return true;
        }
        self.effective_playing_backend().is_apple_music() && !Self::is_foreign_am_track_id(aid)
    }

    #[inline]
    pub(in crate::app_ui) fn favorite_icon_for_backend(
        &self,
        be: PlaybackBackend,
        liked: bool,
    ) -> SfIcon {
        let use_star = be.is_apple_music() || self.settings.use_star_like_icon;
        match (use_star, liked) {
            (true, true) => SfIcon::Star,
            (true, false) => SfIcon::StarOutline,
            (false, true) => SfIcon::HeartFilled,
            (false, false) => SfIcon::Heart,
        }
    }

    pub(in crate::app_ui) fn is_am_song_favorited(&self, tr: &AgentTrackInput) -> bool {
        let raw = tr.id.trim();
        let eff = tr.effective_adam_id_str();
        (!raw.is_empty() && self.am_favorited_ids.contains(raw))
            || (!eff.is_empty() && self.am_favorited_ids.contains(eff))
    }

    pub(in crate::app_ui) fn fetch_am_favorites_for_tracks(&mut self, tracks: &[AgentTrackInput]) {
        if !self.settings.playback_backend.is_apple_music() || self.wake_hwnd == 0 {
            return;
        }
        let Some(user_token) = non_empty_opt(&self.settings.user_token) else {
            return;
        };
        let mut to_query: Vec<String> = Vec::new();
        for tr in tracks {
            for cand in [tr.effective_adam_id_str(), tr.id.trim()] {
                if cand.is_empty()
                    || Self::is_foreign_am_track_id(cand)
                    || (!cand.starts_with("i.") && !cand.bytes().all(|b| b.is_ascii_digit()))
                {
                    continue;
                }
                if self.am_favorite_queried_ids.insert(cand.to_string()) {
                    to_query.push(cand.to_string());
                }
            }
        }
        if to_query.is_empty() {
            return;
        }
        let storefront_hint = non_empty_opt(&self.settings.storefront);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            if let Ok(ids) =
                am_api::fetch_song_favorite_ids(&to_query, Some(user_token), storefront_hint).await
            {
                if !ids.is_empty() {
                    let _ = tx.send(AsyncMsg::AmFavoritedIdsLoaded(ids));
                    Self::post_ui_wake(hwnd);
                }
            }
        });
    }

    pub(in crate::app_ui) fn toggle_am_favorite_by_track(&mut self, tr: &AgentTrackInput) {
        let eff = tr.effective_adam_id_str();
        let raw = tr.id.trim();
        let target_id = if !eff.is_empty() { eff } else { raw }.to_string();
        if target_id.is_empty() || Self::is_foreign_am_track_id(&target_id) {
            self.set_banner("当前曲目不支持 Apple Music 收藏".to_string(), false);
            return;
        }
        let is_library_id = target_id.starts_with("i.");
        self.toggle_am_favorite_by_id(&target_id, is_library_id);
    }

    pub(in crate::app_ui) fn toggle_am_favorite_by_id(
        &mut self,
        song_id: &str,
        is_library_id: bool,
    ) {
        let Some(user_token) = non_empty_opt(&self.settings.user_token) else {
            self.set_banner("请先在设置中配置个人资料库授权".to_string(), true);
            return;
        };
        let clean = song_id.trim().to_string();
        if clean.is_empty() {
            return;
        }
        let next_fav = !self.am_favorited_ids.contains(&clean);
        if next_fav {
            self.am_favorited_ids.insert(clean.clone());
            self.liked_track_ids_optimistic.insert(clean.clone());
        } else {
            self.am_favorited_ids.remove(&clean);
            self.liked_track_ids_optimistic.remove(&clean);
        }
        if self.wake_hwnd == 0 {
            return;
        }
        let storefront_hint = non_empty_opt(&self.settings.storefront);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            match am_api::set_song_favorite(
                &clean,
                is_library_id,
                next_fav,
                Some(user_token),
                storefront_hint,
            )
            .await
            {
                Ok(()) => {
                    let msg = if next_fav { "已收藏" } else { "已取消收藏" };
                    let _ = tx.send(AsyncMsg::BannerNotice(msg.to_string()));
                }
                Err(error) => {
                    let _ = tx.send(AsyncMsg::AmFavoriteFailed {
                        song_id: clean,
                        revert_to: !next_fav,
                        error,
                    });
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn is_netease_song_liked(&self, raw_id: &str) -> bool {
        let clean = raw_id.trim().strip_prefix("ne:").unwrap_or(raw_id.trim());
        !clean.is_empty() && self.netease_liked_ids.contains(clean)
    }

    /// Toggles NetEase Red-Heart ("喜欢") state for any NetEase track ID with optimistic UI update
    /// and rollback via `AsyncMsg::NetEaseLikeFailed` if the request fails.
    pub(in crate::app_ui) fn toggle_netease_like_by_id(&mut self, raw_id: &str) {
        let Some(cookie) = non_empty_opt(&self.settings.netease_cookie) else {
            self.set_banner("请先登录网易云音乐账号".to_string(), true);
            return;
        };
        let clean = raw_id
            .trim()
            .strip_prefix("ne:")
            .unwrap_or(raw_id.trim())
            .to_string();
        if clean.is_empty() {
            return;
        }
        let next_liked = !self.netease_liked_ids.contains(&clean);
        if next_liked {
            self.netease_liked_ids.insert(clean.clone());
        } else {
            self.netease_liked_ids.remove(&clean);
        }
        if self.wake_hwnd == 0 {
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            match netease_api::set_song_liked(&clean, next_liked, &cookie).await {
                Ok(()) => {
                    let msg = if next_liked { "已喜欢" } else { "已取消喜欢" };
                    let _ = tx.send(AsyncMsg::BannerNotice(msg.to_string()));
                }
                Err(error) => {
                    let _ = tx.send(AsyncMsg::NetEaseLikeFailed {
                        song_id: clean,
                        revert_to: !next_liked,
                        error,
                    });
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    /// Returns the known liked state of the currently playing track (honest optimistic state).
    pub fn is_current_track_liked(&self) -> bool {
        let Some(aid) = self.smtc.adam_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if self.is_playing_bilibili_track() || aid.starts_with("bili:") {
            return self.bili_video_stage.liked;
        }
        if self.is_netease_track(aid, None, true) {
            return self.is_netease_song_liked(aid);
        }
        self.am_favorited_ids.contains(aid) || self.liked_track_ids_optimistic.contains(aid)
    }

    /// Toggles like/favorite for the currently playing track across Apple Music, NetEase, and Bilibili.
    pub fn toggle_like_current_track(&mut self) {
        let Some(aid) = self.smtc.adam_id.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
            self.set_banner("当前没有可收藏的曲目".to_string(), false);
            return;
        };
        if self.is_playing_bilibili_track() || aid.starts_with("bili:") {
            self.execute_action(UiAction::ToggleBiliVideoLike);
            return;
        }
        if self.is_netease_track(&aid, None, true) {
            self.toggle_netease_like_by_id(&aid);
            return;
        }
        if !Self::is_foreign_am_track_id(&aid) {
            let is_lib = aid.starts_with("i.");
            self.toggle_am_favorite_by_id(&aid, is_lib);
            return;
        }
        self.set_banner("当前音源暂不支持一键喜欢".to_string(), false);
    }

    pub(in crate::app_ui) fn is_owned_netease_playlist(&self, id: &str) -> bool {
        self.sidebar_playlists
            .iter()
            .any(|p| p.id == id && !Self::is_netease_subscribed_playlist_card(p))
    }

    pub(in crate::app_ui) fn is_foreign_am_track_id(id: &str) -> bool {
        id.starts_with("ne:")
            || id.starts_with("qq:")
            || id.starts_with("kg:")
            || id.starts_with("bili:")
            || id.starts_with("sp:")
            || id.starts_with("local:")
            || id.starts_with("webdav:")
            || id.starts_with("subsonic:")
            || id.starts_with(crate::custom_sources::CUSTOM_TRACK_ID_PREFIX)
            || id.starts_with(am_import::AM_PENDING_ID_PREFIX)
    }

    fn is_local_like_track_id(id: &str) -> bool {
        id.starts_with("local:") || id.starts_with("webdav:") || id.starts_with("subsonic:")
    }

    fn is_netease_track_id(id: &str) -> bool {
        id.starts_with("ne:")
            || (!id.is_empty() && !id.contains(':') && id.chars().all(|c| c.is_ascii_digit()))
    }

    pub(in crate::app_ui) fn can_remove_track_from_playlist(
        &self,
        playlist_kind: &str,
        playlist_id: &str,
        track_id: &str,
    ) -> bool {
        let tid = track_id.trim();
        if tid.is_empty() || Self::is_local_like_track_id(tid) {
            return false;
        }
        match playlist_kind {
            "ne-liked" => {
                !self.settings.netease_cookie.trim().is_empty() && Self::is_netease_track_id(tid)
            }
            "ne-playlist" => {
                if self.settings.netease_cookie.trim().is_empty()
                    || !Self::is_netease_track_id(tid)
                {
                    return false;
                }
                playlist_id == "liked" || self.is_owned_netease_playlist(playlist_id)
            }
            "qq-liked" => {
                !self.settings.qq_cookie.trim().is_empty() && !qq_api::is_qq_foreign_track_id(tid)
            }
            "qq-playlist" => {
                if self.settings.qq_cookie.trim().is_empty()
                    || qq_api::is_qq_foreign_track_id(tid)
                {
                    return false;
                }
                if playlist_id == "liked" || playlist_id == "201" {
                    return true;
                }
                playlist_id.trim().parse::<u64>().is_ok_and(|n| n > 0)
                    && self
                        .sidebar_playlists
                        .iter()
                        .any(|p| p.id == playlist_id && p.badge.as_deref() != Some("收藏歌单"))
            }
            "bili-fav" => !self.settings.bili_cookie.trim().is_empty() && !playlist_id.trim().is_empty(),
            "bili-toview" => !self.settings.bili_cookie.trim().is_empty(),
            "sp-liked" => {
                (!self.settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session())
                    && tid.starts_with("sp:")
            }
            _ => false,
        }
    }

    pub(in crate::app_ui) fn can_remove_song_from_library(&self, track_id: &str) -> bool {
        let tid = track_id.trim();
        if tid.is_empty() || Self::is_local_like_track_id(tid) {
            return false;
        }
        let in_lib_view_or_cache =
            self.route == PageRoute::LibSongs || self.lib_songs.iter().any(|t| t.id == tid);
        match self.settings.playback_backend {
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                !self.settings.user_token.trim().is_empty()
                    && !Self::is_foreign_am_track_id(tid)
                    && (tid.starts_with("i.") || in_lib_view_or_cache)
            }
            PlaybackBackend::NetEase => {
                !self.settings.netease_cookie.trim().is_empty()
                    && Self::is_netease_track_id(tid)
                    && in_lib_view_or_cache
            }
            PlaybackBackend::QQMusic => {
                !self.settings.qq_cookie.trim().is_empty()
                    && !qq_api::is_qq_foreign_track_id(tid)
                    && in_lib_view_or_cache
            }
            PlaybackBackend::Spotify => {
                (!self.settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session())
                    && tid.starts_with("sp:")
                    && in_lib_view_or_cache
            }
            _ => false,
        }
    }

    pub(in crate::app_ui) fn can_remove_container_from_library(
        &self,
        kind: &str,
        id: &str,
    ) -> bool {
        let cid = id.trim();
        if cid.is_empty()
            || local_media::is_user_playlist_id(cid)
            || am_import::is_virtual_playlist_id(cid)
            || matches!(
                kind,
                "ne-liked" | "qq-liked" | "sp-liked" | "bili-toview" | "bili-history"
            )
            || matches!(cid, "liked" | "201" | "sp-liked")
        {
            return false;
        }
        let in_saved_lists = || {
            self.sidebar_playlists.iter().any(|p| p.id == cid)
                || self
                    .lib_cards
                    .values()
                    .any(|list| list.iter().any(|c| c.kind == kind && c.id == cid))
                || (self.detail_is_subscribed == Some(true)
                    && self
                        .detail_data
                        .as_ref()
                        .is_some_and(|d| d.kind == kind && d.id == cid))
        };
        match kind {
            "library-albums" | "library-playlists" => !self.settings.user_token.trim().is_empty(),
            "albums" | "playlists" => {
                self.settings.playback_backend.is_apple_music()
                    && !self.settings.user_token.trim().is_empty()
                    && (cid.starts_with("l.") || cid.starts_with("p."))
            }
            "ne-playlist" | "ne-album" | "ne-artist" => {
                !self.settings.netease_cookie.trim().is_empty() && in_saved_lists()
            }
            "qq-playlist" => {
                if self.settings.qq_cookie.trim().is_empty()
                    || cid.parse::<u64>().ok().filter(|&n| n > 0).is_none()
                {
                    return false;
                }
                self.sidebar_playlists
                    .iter()
                    .any(|p| p.id == cid && p.badge.as_deref() == Some("收藏歌单"))
                    || self.lib_cards.get("playlists").is_some_and(|list| {
                        list.iter()
                            .any(|c| c.kind == kind && c.id == cid && c.badge.as_deref() == Some("收藏歌单"))
                    })
                    || (self.detail_is_subscribed == Some(true)
                        && self
                            .detail_data
                            .as_ref()
                            .is_some_and(|d| d.kind == kind && d.id == cid))
            }
            "sp-album" | "sp-artist" | "sp-playlist" => {
                (!self.settings.spotify_token.trim().is_empty() || spotify_api::has_saved_session())
                    && in_saved_lists()
            }
            _ => false,
        }
    }

    pub(in crate::app_ui) fn remove_track_from_playlist_async(
        &self,
        playlist_id: String,
        playlist_kind: String,
        playlist_name: String,
        track: AgentTrackInput,
    ) {
        let ne_cookie = self.settings.netease_cookie.clone();
        let qq_cookie = self.settings.qq_cookie.clone();
        let bili_cookie = self.settings.bili_cookie.clone();
        let sp_tok = self.settings.spotify_token.trim().to_string();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let track_id = track.id.clone();
        self.rt.spawn(async move {
            let res: Result<(), String> = match playlist_kind.as_str() {
                "ne-liked" => netease_api::set_song_liked(&track_id, false, &ne_cookie).await,
                "ne-playlist" => {
                    if playlist_id == "liked" {
                        netease_api::set_song_liked(&track_id, false, &ne_cookie).await
                    } else {
                        netease_api::remove_tracks_from_playlist(
                            &playlist_id,
                            std::slice::from_ref(&track_id),
                            &ne_cookie,
                        )
                        .await
                    }
                }
                "qq-liked" => qq_api::like_or_unlike_song(&track_id, false, &qq_cookie)
                    .await
                    .map(|_| ()),
                "qq-playlist" => {
                    if playlist_id == "liked" || playlist_id == "201" {
                        qq_api::like_or_unlike_song(&track_id, false, &qq_cookie)
                            .await
                            .map(|_| ())
                    } else {
                        let tid = playlist_id.trim().parse::<u64>().unwrap_or(0);
                        if tid == 0 {
                            Err("无法从该歌单移除歌曲".to_string())
                        } else {
                            qq_api::add_or_remove_playlist_tracks(
                                0,
                                tid,
                                std::slice::from_ref(&track_id),
                                false,
                                &qq_cookie,
                            )
                            .await
                            .map(|_| ())
                        }
                    }
                }
                "bili-fav" => {
                    bilibili_api::deal_favorite_video(
                        &track_id,
                        &[],
                        std::slice::from_ref(&playlist_id),
                        &bili_cookie,
                    )
                    .await
                }
                "bili-toview" => bilibili_api::delete_toview(&track_id, &bili_cookie).await,
                "sp-liked" => spotify_api::set_track_liked(&track_id, false, &sp_tok).await,
                _ => Err("当前平台暂不支持从播放列表移除此曲目".to_string()),
            };
            match res {
                Ok(()) => {
                    let _ = tx.send(AsyncMsg::TrackRemovedFromPlaylist {
                        playlist_id,
                        track_id,
                        playlist_name,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::BannerError(e));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn remove_from_library_async(
        &self,
        kind: String,
        id: String,
        title: String,
    ) {
        let backend = if kind == "songs" {
            self.settings.playback_backend
        } else {
            Self::infer_backend_for_container_kind(&kind, self.settings.playback_backend)
        };
        let utok = non_empty_opt(&self.settings.user_token);
        let sf = self.settings.storefront.clone();
        let ne_cookie = self.settings.netease_cookie.clone();
        let qq_cookie = self.settings.qq_cookie.clone();
        let sp_tok = self.settings.spotify_token.trim().to_string();
        let owned_ne = kind == "ne-playlist" && self.is_owned_netease_playlist(&id);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let res: Result<(), String> = match backend {
                PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                    am_api::remove_from_library(&kind, &id, utok, Some(sf)).await
                }
                PlaybackBackend::NetEase => match kind.as_str() {
                    "songs" => netease_api::set_song_liked(&id, false, &ne_cookie).await,
                    "ne-album" => netease_api::set_album_subscribed(&id, false, &ne_cookie).await,
                    "ne-artist" => netease_api::set_artist_subscribed(&id, false, &ne_cookie).await,
                    "ne-playlist" => {
                        if owned_ne {
                            netease_api::delete_playlist(&id, &ne_cookie).await
                        } else {
                            netease_api::set_playlist_subscribed(&id, false, &ne_cookie).await
                        }
                    }
                    _ => Err("当前平台暂不支持从资料库移除此项目".to_string()),
                },
                PlaybackBackend::QQMusic => match kind.as_str() {
                    "songs" => qq_api::like_or_unlike_song(&id, false, &qq_cookie)
                        .await
                        .map(|_| ()),
                    "qq-playlist" => {
                        let pid = id.trim().parse::<u64>().unwrap_or(0);
                        if pid == 0 {
                            Err("无效的 QQ 音乐歌单 ID".to_string())
                        } else {
                            qq_api::fav_or_unfav_playlist(pid, false, &qq_cookie)
                                .await
                                .map(|_| ())
                        }
                    }
                    _ => Err("当前平台暂不支持从资料库移除此项目".to_string()),
                },
                PlaybackBackend::Spotify => match kind.as_str() {
                    "songs" => spotify_api::set_track_liked(&id, false, &sp_tok).await,
                    "sp-album" | "sp-artist" | "sp-playlist" => {
                        let prefix = kind.trim_start_matches("sp-");
                        let raw_id = id
                            .strip_prefix("sp-album:")
                            .or_else(|| id.strip_prefix("sp-artist:"))
                            .or_else(|| id.strip_prefix("sp-playlist:"))
                            .or_else(|| id.strip_prefix("sp:"))
                            .unwrap_or(&id);
                        spotify_api::set_saved(&format!("spotify:{prefix}:{raw_id}"), false, &sp_tok)
                            .await
                    }
                    _ => Err("当前平台暂不支持从资料库移除此项目".to_string()),
                },
                _ => Err("当前平台暂不支持从资料库移除此项目".to_string()),
            };
            match res {
                Ok(()) => {
                    let _ = tx.send(AsyncMsg::LibraryItemRemoved {
                        backend,
                        kind,
                        id,
                        title,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::BannerError(e));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn open_confirm_prompt(&mut self, prompt: ConfirmPrompt) {
        self.forget_prompt_focus();
        self.confirm_prompt = Some(prompt);
        self.close_prompt_open = true;
        self.context_menu = None;
    }

    pub(in crate::app_ui) fn recycle_download_async(&self, path: String) {
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let dl_dir = crate::custom_sources::downloader::resolve_download_dir(&self.settings.download_dir);
        self.rt.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                let hint = am_agent::get_cached_library_url();
                downloads::delete_download_item_with_extra_dir(
                    &path,
                    hint.as_deref(),
                    Some(&dl_dir),
                )?;
                downloads::list_downloads_with_extra_dir(hint.as_deref(), Some(&dl_dir))
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            let _ = tx.send(AsyncMsg::DownloadsLoaded(res));
            Self::post_ui_wake(hwnd);
        });
    }

    fn local_folder_name(dir: &Path) -> String {
        dir.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| dir.to_string_lossy().trim().to_string(), str::to_string)
    }

    pub(in crate::app_ui) fn add_local_folder_sources(&mut self, dirs: Vec<PathBuf>) {
        let mut added_dirs = 0usize;
        for dir in dirs {
            let path_str = dir.to_string_lossy().trim().to_string();
            if path_str.is_empty() {
                continue;
            }
            let id = local_media::make_source_id(LocalSourceKind::LocalFolder, &path_str);
            if self.settings.local_sources.iter().any(|s| s.id == id) {
                continue;
            }
            self.settings.local_sources.push(LocalNasSource {
                id,
                name: Self::local_folder_name(&dir),
                kind: LocalSourceKind::LocalFolder,
                path_or_url: path_str,
                username: String::new(),
                password: String::new(),
                enabled: true,
                recursive: true,
            });
            added_dirs += 1;
        }
        if added_dirs == 0 {
            self.set_banner("此文件夹已添加".to_string(), false);
            return;
        }
        sync_backend_runtime_globals(&self.settings);
        self.save_settings();
        self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
        self.sync_local_library_watcher_and_lyrics_index();
        self.scan_local_library(true);
        self.set_banner(
            "正在扫描…".to_string(),
            false,
        );
    }

    /// Scoped drag-drop audio handler (`WM_DROPFILES`):
    /// - In `PlaybackBackend::AppleMusicNative` / `AppleMusicWeb`: stages local audio files for
    ///   AM Library upload (`am_staging` + pending sync ledger).
    /// - In `PlaybackBackend::Local` (or any non-AM backend): plays dropped audio files immediately
    ///   via `local_media::tracks_from_local_file_paths` and NEVER hijacks into AM Library upload!
    pub fn handle_dropped_audio_files(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let (dirs, files): (Vec<PathBuf>, Vec<PathBuf>) =
            paths.into_iter().partition(|p| p.is_dir());

        if self.route == PageRoute::LocalMusic {
            if !dirs.is_empty() {
                self.add_local_folder_sources(dirs);
            }
            if !files.is_empty() {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let tracks = tokio::task::spawn_blocking(move || {
                        local_media::tracks_from_local_file_paths(&files)
                    })
                    .await
                    .unwrap_or_default();
                    let _ = tx.send(AsyncMsg::LocalAudioTracksResolved {
                        tracks,
                        from_drop: true,
                    });
                    Self::post_ui_wake(hwnd);
                });
            }
            return;
        }

        // Elsewhere a folder drop is less obviously meant for the local library, so ask first.
        if !dirs.is_empty() {
            let names: Vec<String> = dirs.iter().map(|d| Self::local_folder_name(d)).collect();
            self.open_confirm_prompt(ConfirmPrompt {
                title: "添加到本地音乐？",
                subject: names.join("、"),
                note: "添加后将扫描文件夹中的歌曲。",
                confirm_label: "添加",
                destructive: false,
                action: ConfirmAction::AddLocalFolders(dirs),
            });
        }
        if files.is_empty() {
            return;
        }
        if self.settings.playback_backend.is_apple_music() {
            self.upload_local_audio_files_to_am_library(files);
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let tracks = tokio::task::spawn_blocking(move || {
                local_media::tracks_from_local_file_paths(&files)
            })
            .await
            .unwrap_or_default();
            let _ = tx.send(AsyncMsg::LocalAudioTracksResolved {
                tracks,
                from_drop: true,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn find_pending_entry_key_for_track(&self, track: &AgentTrackInput) -> Option<String> {
        if let Some(key) = am_import::pending_entry_key_from_track(track) {
            if self.am_pending_sync.iter().any(|e| e.id == key) {
                return Some(key);
            }
        }
        let by_id = self
            .am_pending_sync
            .iter()
            .find(|e| {
                e.status != am_import::AmSyncVerifyStatus::VerifiedSynced
                    && (!e.source_track_id.is_empty() && e.source_track_id == track.id)
            })
            .map(|e| e.id.clone());
        if by_id.is_some() {
            return by_id;
        }
        if track.audio_traits.iter().any(|t| t == "am-pending-sync") {
            let key = am_import::make_pending_entry_key(&track.artist_name, &track.name);
            if self.am_pending_sync.iter().any(|e| e.id == key) {
                return Some(key);
            }
        }
        None
    }

    pub(in crate::app_ui) fn import_track_to_am_library_async(
        &mut self,
        track: AgentTrackInput,
        target_playlist: Option<(String, String)>,
    ) {
        let ne_acc = netease_api::inspect_ne_track_access(&track);
        let title_lbl = track.name.clone();
        let initial_banner = if ne_acc.is_netease
            && (ne_acc.play == netease_api::NePlayAccess::Unavailable
                || ne_acc.download == netease_api::NeDownloadAccess::Restricted)
        {
            format!("无法从网易云音乐下载《{title_lbl}》，正在尝试其他音源…")
        } else {
            format!("正在下载《{title_lbl}》…")
        };
        self.set_banner(initial_banner, false);

        let import_cfg = am_import::AmImportConfig {
            netease_cookie: non_empty_opt(&self.settings.netease_cookie),
            netease_quality: self.settings.netease_quality,
            qq_cookie: non_empty_opt(&self.settings.qq_cookie),
            qq_quality: self.settings.qq_quality,
            library_location_hint: self.audio_prefs.library_location_url.clone(),
            allow_other_streams: true,
        };
        let utok = self.am_user_token_opt();
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        self.rt.spawn(async move {
            // Entry points #1 (single upload) & #2 (add-to-playlist): check if the exact edition
            // already exists in Apple Music Cloud Library to avoid redundant download & duplicates!
            if let Some(ref tok) = utok {
                let empty_ex = HashSet::new();
                if let Ok(Some(existing_hit)) = am_api::search_library_song_checked(
                    tok,
                    &sf,
                    &track.name,
                    &track.artist_name,
                    track.duration_sec,
                    &empty_ex,
                )
                .await
                {
                    if let Some((ref pid, ref pname)) = target_playlist {
                        if !am_import::is_virtual_playlist_id(pid) {
                            let already_in_pl = am_api::fetch_library_playlist_track_ids(tok, &sf, pid)
                                .await
                                .map(|ids| ids.contains(&existing_hit.library_id))
                                .unwrap_or(false);
                            if already_in_pl {
                                let _ = tx.send(AsyncMsg::AmPlaylistTracksMutated {
                                    playlist_id: pid.clone(),
                                    notice: format!(
                                        "《{}》已在“{pname}”中",
                                        track.name
                                    ),
                                });
                                Self::post_ui_wake(hwnd);
                                return;
                            }
                            match am_api::add_tracks_to_library_playlist(
                                pid,
                                &[existing_hit.library_id],
                                Some(tok.clone()),
                                Some(sf.clone()),
                            )
                            .await
                            {
                                Ok(()) => {
                                    let _ = tx.send(AsyncMsg::AmPlaylistTracksMutated {
                                        playlist_id: pid.clone(),
                                        notice: format!("已添加到“{pname}”"),
                                    });
                                    Self::post_ui_wake(hwnd);
                                    return;
                                }
                                Err(e) => {
                                    let _ = tx.send(AsyncMsg::BannerError(format!(
                                        "无法添加到“{pname}”：{e}"
                                    )));
                                    Self::post_ui_wake(hwnd);
                                    return;
                                }
                            }
                        }
                    } else {
                        let _ = tx.send(AsyncMsg::BannerNotice(format!(
                            "《{}》已在资料库中",
                            track.name
                        )));
                        Self::post_ui_wake(hwnd);
                        return;
                    }
                }
            }

            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            match am_import::download_convert_and_import_track_to_am_library(&track, &import_cfg, cancel)
                .await
            {
                Ok(res) => {
                    let mut target_pls = Vec::new();
                    if let Some((ref pid, ref pname)) = target_playlist {
                        target_pls.push((pid.clone(), pname.clone()));
                    }
                    let final_title = if res.title.trim().is_empty() {
                        track.name.clone()
                    } else {
                        res.title.clone()
                    };
                    let final_artist = if res.artist.trim().is_empty() {
                        track.artist_name.clone()
                    } else {
                        res.artist.clone()
                    };
                    let entry = am_import::AmPendingSyncEntry {
                        id: am_import::make_pending_entry_key(&final_artist, &final_title),
                        title: final_title,
                        artist: final_artist,
                        album: if !res.album.trim().is_empty() {
                            res.album.clone()
                        } else {
                            track.album_name.clone()
                        },
                        duration_sec: if res.duration_sec > 0.5 {
                            res.duration_sec
                        } else {
                            track.duration_sec
                        },
                        artwork_url: res.artwork_url.clone().or_else(|| track.artwork_url.clone()),
                        staged_path: res.final_path.to_string_lossy().to_string(),
                        source_track_id: track.id.clone(),
                        source_platform: res.source_platform.to_string(),
                        output_format: res.output_format.clone(),
                        target_playlists: target_pls,
                        linked_playlist_ids: Vec::new(),
                        auto_add_filename: String::new(),
                        pre_sync_existing_ids: Vec::new(),
                        last_error: String::new(),
                        added_at_unix: current_unix_sec(),
                        status: am_import::AmSyncVerifyStatus::PendingLocal,
                        synced_lib_id: None,
                    };
                    let _ = tx.send(AsyncMsg::AmPendingSyncUpserted(entry));

                    if let Some((_, pname)) = target_playlist {
                        let _ = tx.send(AsyncMsg::BannerNotice(format!(
                            "已下载《{}》并添加到“{pname}”，同步后可在 Apple Music 中播放",
                            track.name
                        )));
                    } else {
                        let _ = tx.send(AsyncMsg::BannerNotice(format!(
                            "已下载《{}》，同步后可在 Apple Music 中播放",
                            track.name
                        )));
                    }
                    Self::post_ui_wake(hwnd);
                }
                Err(err) => {
                    let prefix = match err.kind {
                        am_import::AmImportFailureKind::VipTrialOnly => {
                            format!("《{}》仅可试听，无法下载：{}", track.name, err.message)
                        }
                        _ => format!("无法导入《{}》：{}", track.name, err.message),
                    };
                    let _ = tx.send(AsyncMsg::BannerError(prefix));
                    Self::post_ui_wake(hwnd);
                }
            }
        });
    }

    #[inline]
    pub fn pending_am_sync_count(&self) -> usize {
        let active_ledger = self
            .am_pending_sync
            .iter()
            .filter(|e| e.status != am_import::AmSyncVerifyStatus::VerifiedSynced)
            .count();
        active_ledger.max(self.am_auto_add_pending_count)
    }

    #[inline]
    pub fn pending_sync_count_for_playlist(&self, playlist_id: &str) -> usize {
        if playlist_id.is_empty() {
            return 0;
        }
        am_import::count_pending_for_playlist(&self.am_pending_sync, playlist_id)
    }

    pub(in crate::app_ui) fn save_pending_sync_if_live(&self) {
        if self.wake_hwnd != 0 {
            PENDING_SYNC_DIRTY.store(true, std::sync::atomic::Ordering::Release);
            let gen =
                PENDING_SYNC_SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            let entries = self.am_pending_sync.clone();
            self.rt.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    let Some(_guard) =
                        runtime_ctx::lock_pending_sync_disk("app_ui::save_pending_sync_async")
                    else {
                        return;
                    };
                    if PENDING_SYNC_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                        am_import::save_pending_sync_entries(&entries);
                        if PENDING_SYNC_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                            PENDING_SYNC_DIRTY.store(false, std::sync::atomic::Ordering::Release);
                        }
                    }
                })
                .await;
            });
        }
    }

    pub(in crate::app_ui) fn save_virtual_playlists_if_live(&self) {
        if self.wake_hwnd != 0 {
            VIRTUAL_PL_DIRTY.store(true, std::sync::atomic::Ordering::Release);
            let gen = VIRTUAL_PL_SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            let pls = self.am_virtual_playlists.clone();
            self.rt.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    let Some(_guard) =
                        runtime_ctx::lock_virtual_pl_disk("app_ui::save_virtual_playlists_async")
                    else {
                        return;
                    };
                    if VIRTUAL_PL_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                        am_import::save_virtual_playlists(&pls);
                        if VIRTUAL_PL_SAVE_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                            VIRTUAL_PL_DIRTY.store(false, std::sync::atomic::Ordering::Release);
                        }
                    }
                })
                .await;
            });
        }
    }

    /// Returns the currently displayed detail tracklist merged with any pending unsynced
    /// external/local tracks targeting this Apple Music or local virtual playlist!
    pub fn detail_tracks_with_hybrid(&self) -> Vec<AgentTrackInput> {
        let Some(ref det) = self.detail_data else {
            return Vec::new();
        };
        if self.settings.playback_backend.is_apple_music()
            && (am_import::is_virtual_playlist_id(&det.id)
                || self.pending_sync_count_for_playlist(&det.id) > 0)
        {
            am_import::merge_hybrid_tracks(&det.tracks, &self.am_pending_sync, Some(&det.id))
        } else {
            det.tracks.clone()
        }
    }

    /// Filters sidebar playlists for the context-menu "Add to playlist" submenu.
    /// For QQ Music, excludes read-only collected playlists (`badge == "收藏歌单"`) so only writable
    /// owned playlists (`"我喜欢"` / `"自建歌单"`) are shown and count toward the 8-item cap.
    pub fn filter_writable_context_playlists(
        backend: PlaybackBackend,
        playlists: Vec<MediaCardItem>,
    ) -> Vec<MediaCardItem> {
        playlists
            .into_iter()
            .filter(|pl| {
                backend != PlaybackBackend::QQMusic
                    || pl.kind == "qq-liked"
                    || pl.badge.as_deref() != Some("收藏歌单")
            })
            .collect()
    }

    /// Infers the owning backend for a container kind (falls back to `fallback_backend`).
    pub fn infer_backend_for_container_kind(
        kind: &str,
        fallback_backend: PlaybackBackend,
    ) -> PlaybackBackend {
        if kind.starts_with("ne-") {
            PlaybackBackend::NetEase
        } else if kind.starts_with("qq-") {
            PlaybackBackend::QQMusic
        } else if kind.starts_with("kg-") {
            PlaybackBackend::KuGou
        } else if kind == "podcast-show" || kind == "podcast-episode" {
            PlaybackBackend::ApplePodcasts
        } else if kind.starts_with("bili-") || kind.eq_ignore_ascii_case("hires") {
            PlaybackBackend::Bilibili
        } else if kind.starts_with("sp-") {
            PlaybackBackend::Spotify
        } else if kind.starts_with("local-")
            || kind.starts_with("webdav-")
            || kind.starts_with("subsonic-")
        {
            PlaybackBackend::Local
        } else {
            fallback_backend
        }
    }

    /// Builds a schema v1 [`playlist_export::PlaylistExportDocument`] from container detail + tracks.
    pub fn build_playlist_export_document(
        backend: PlaybackBackend,
        det: &ContainerDetailData,
        tracks: &[AgentTrackInput],
        creator_name: Option<&str>,
    ) -> playlist_export::PlaylistExportDocument {
        let effective_be = Self::infer_backend_for_container_kind(&det.kind, backend);
        let source_backend = playlist_export::backend_export_id(effective_be);
        playlist_export::PlaylistExportDocument::from_input(playlist_export::PlaylistExportInput {
            source_backend,
            id: &det.id,
            kind: &det.kind,
            title: &det.title,
            subtitle: &det.subtitle,
            description: &det.description,
            creator_name,
            artwork_url: det.artwork_url.as_deref(),
            tracks,
        })
    }

    pub(in crate::app_ui) fn spawn_save_playlist_json_dialog(&self, doc: playlist_export::PlaylistExportDocument) {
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
        let hwnd = self.wake_hwnd;
        let default_name = doc.default_filename();
        let track_count = doc.tracks.len();
        self.rt.spawn(async move {
            let picked = tokio::task::spawn_blocking(move || {
                let res = playlist_export::pick_export_json_path(hwnd, &default_name);
                restore_foreground_window_best_effort(hwnd);
                res
            })
            .await
            .ok()
            .flatten();
            FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
            let Some(path) = picked else {
                // Silent on user cancel
                return;
            };
            let write_path = path.clone();
            let write_res = tokio::task::spawn_blocking(move || {
                playlist_export::write_playlist_json_atomic(&write_path, &doc)
            })
            .await
            .map_err(|e| format!("导出失败：{e}"))
            .and_then(|r| r);
            match write_res {
                Ok(()) => {
                    let fname = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("playlist.json");
                    let _ = tx.send(AsyncMsg::BannerNotice(format!(
                        "已导出 {track_count} 首歌曲：{fname}"
                    )));
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::BannerError(format!("导出失败：{e}")));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn export_current_detail_json_async(&mut self) {
        let tracks = self.detail_tracks_with_hybrid();
        let Some(ref det) = self.detail_data else {
            self.set_banner("没有可导出的歌曲".to_string(), false);
            return;
        };
        if tracks.is_empty() {
            self.set_banner("没有可导出的歌曲".to_string(), false);
            return;
        }
        let creator = self.detail_creator.as_ref().map(|(name, _, _)| name.as_str());
        let doc = Self::build_playlist_export_document(
            self.settings.playback_backend,
            det,
            &tracks,
            creator,
        );
        self.spawn_save_playlist_json_dialog(doc);
    }

    pub(in crate::app_ui) fn export_playlist_card_json_async(&mut self, backend: PlaybackBackend, card: MediaCardItem) {
        let effective_be = Self::infer_backend_for_container_kind(&card.kind, backend);
        let is_virtual_pl =
            card.kind == "am-virtual-playlist" || am_import::is_virtual_playlist_id(&card.id);

        // 1. Virtual Apple Music playlist: immediately available in local ledger
        if is_virtual_pl {
            let tracks = am_import::merge_hybrid_tracks(&[], &self.am_pending_sync, Some(&card.id));
            if tracks.is_empty() {
                self.set_banner("没有可导出的歌曲".to_string(), false);
                return;
            }
            let det = ContainerDetailData {
                id: card.id.clone(),
                kind: "am-virtual-playlist".to_string(),
                title: card.title.clone(),
                subtitle: card.subtitle.clone(),
                description: card.description.clone(),
                artwork_url: card.artwork_url.clone(),
                motion_video_url: None,
                tracks: Vec::new(),
                related_albums: Vec::new(),
                release_sections: Vec::new(),
            };
            let doc = Self::build_playlist_export_document(effective_be, &det, &tracks, None);
            self.spawn_save_playlist_json_dialog(doc);
            return;
        }

        // 2. Active open detail page match (zero network calls)
        if let Some(ref det) = self.detail_data {
            if det.id == card.id && (det.kind == card.kind || card.kind.is_empty()) {
                let tracks = self.detail_tracks_with_hybrid();
                if !tracks.is_empty() {
                    let creator = self.detail_creator.as_ref().map(|(name, _, _)| name.as_str());
                    let doc = Self::build_playlist_export_document(effective_be, det, &tracks, creator);
                    self.spawn_save_playlist_json_dialog(doc);
                    return;
                }
            }
        }

        // 3. In-memory detail SWR cache match (zero network calls)
        let mem_key = Self::detail_cache_key(effective_be, &card.kind, &card.id);
        if let Some((cached_arc, _)) = self.detail_mem_cache.get(&mem_key) {
            let tracks = if effective_be.is_apple_music()
                && self.pending_sync_count_for_playlist(&cached_arc.id) > 0
            {
                am_import::merge_hybrid_tracks(
                    &cached_arc.tracks,
                    &self.am_pending_sync,
                    Some(&cached_arc.id),
                )
            } else {
                cached_arc.tracks.clone()
            };
            if !tracks.is_empty() {
                let creator = self
                    .detail_mem_meta_cache
                    .get(&mem_key)
                    .and_then(|m| m.creator.as_ref().map(|(n, _, _)| n.as_str()));
                let doc =
                    Self::build_playlist_export_document(effective_be, cached_arc, &tracks, creator);
                self.spawn_save_playlist_json_dialog(doc);
                return;
            }
        }

        // 4. Schema-current disk playlist cache match (zero network calls)
        if self.playlist_cache.schema_version >= PLAYLIST_CACHE_SCHEMA_VERSION {
            if let Some(cached) = self
                .playlist_cache
                .details
                .get(&card.id)
                .filter(|c| c.kind == card.kind && !c.tracks.is_empty())
            {
                let det = cached.to_detail();
                let tracks = if effective_be.is_apple_music()
                    && self.pending_sync_count_for_playlist(&det.id) > 0
                {
                    am_import::merge_hybrid_tracks(
                        &det.tracks,
                        &self.am_pending_sync,
                        Some(&det.id),
                    )
                } else {
                    det.tracks.clone()
                };
                if !tracks.is_empty() {
                    let doc = Self::build_playlist_export_document(effective_be, &det, &tracks, None);
                    self.spawn_save_playlist_json_dialog(doc);
                    return;
                }
            }
        }

        // 5. Async fetch tracks for that backend, then open Win32 Save-As dialog and atomically write JSON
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
        self.set_banner("正在导出…".to_string(), false);
        let sf = self.settings.storefront.clone();
        let utok = self.am_user_token_opt();
        let pending_snap = if effective_be.is_apple_music() {
            self.am_pending_sync.clone()
        } else {
            Vec::new()
        };
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let fetched = Self::fetch_container_detail_with_meta(
                sf,
                utok,
                card.kind.clone(),
                card.id.clone(),
                card.title.clone(),
            )
            .await;
            let (det, meta) = match fetched {
                Ok(pair) => pair,
                Err(e) => {
                    FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    let _ = tx.send(AsyncMsg::BannerError(format!("导出失败：{e}")));
                    Self::post_ui_wake(hwnd);
                    return;
                }
            };
            let tracks = if effective_be.is_apple_music() && !pending_snap.is_empty() {
                am_import::merge_hybrid_tracks(&det.tracks, &pending_snap, Some(&det.id))
            } else {
                det.tracks.clone()
            };
            if tracks.is_empty() {
                FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                let _ = tx.send(AsyncMsg::BannerError("没有可导出的歌曲".to_string()));
                Self::post_ui_wake(hwnd);
                return;
            }
            let creator = meta
                .as_ref()
                .and_then(|m| m.creator.as_ref().map(|(n, _, _)| n.as_str()));
            let doc = Self::build_playlist_export_document(effective_be, &det, &tracks, creator);
            let default_name = doc.default_filename();
            let track_count = doc.tracks.len();
            let picked = tokio::task::spawn_blocking(move || {
                let res = playlist_export::pick_export_json_path(hwnd, &default_name);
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
            let write_path = path.clone();
            let write_res = tokio::task::spawn_blocking(move || {
                playlist_export::write_playlist_json_atomic(&write_path, &doc)
            })
            .await
            .map_err(|e| format!("导出失败：{e}"))
            .and_then(|r| r);
            match write_res {
                Ok(()) => {
                    let fname = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("playlist.json");
                    let _ = tx.send(AsyncMsg::BannerNotice(format!(
                        "已导出 {track_count} 首歌曲：{fname}"
                    )));
                }
                Err(e) => {
                    let _ = tx.send(AsyncMsg::BannerError(format!("导出失败：{e}")));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn abort_hover_detail_prefetch(&mut self) {
        self.hover_prefetch_candidate = None;
        if let Some((_, handle)) = self.hover_prefetch_in_flight.take() {
            handle.abort();
        }
    }

    pub(in crate::app_ui) fn maybe_dispatch_hover_detail_prefetch(&mut self) {
        if !self.settings.page_cache_enabled || self.has_active_scroll_or_drag() {
            return;
        }
        if !self.hover_card_seen_this_frame {
            self.hover_prefetch_candidate = None;
            return;
        }
        let Some((kind, id, title, since)) = self.hover_prefetch_candidate.clone() else {
            return;
        };
        if since.elapsed() < std::time::Duration::from_millis(180) {
            return;
        }
        let backend = self.settings.playback_backend;
        if !Self::is_detail_kind_compatible_with_backend(&kind, backend) {
            return;
        }
        let cache_key = Self::detail_cache_key(backend, &kind, &id);
        if let Some((_, fetched_at)) = self.detail_mem_cache.get(&cache_key) {
            if fetched_at.elapsed().as_secs() < Self::SWR_FRESH_TTL_SECS {
                return;
            }
        }
        if self
            .hover_prefetch_in_flight
            .as_ref()
            .is_some_and(|(k, _)| *k == cache_key)
        {
            return;
        }
        // Skip external network prefetch in offline unit tests (`wake_hwnd == 0`) unless local
        if self.wake_hwnd == 0
            && !kind.starts_with("local-")
            && !kind.starts_with("webdav-")
            && !kind.starts_with("subsonic-")
        {
            return;
        }
        if let Some((_, prev)) = self.hover_prefetch_in_flight.take() {
            prev.abort();
        }
        let sf = self.settings.storefront.clone();
        let utok = self.am_user_token_opt();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let req_kind = kind.clone();
        let expected_id = id.clone();
        let account_epoch = runtime_ctx::am_account_epoch();
        let handle = self.rt.spawn(async move {
            let res = Self::fetch_container_detail_with_meta(sf, utok, kind, id, title).await;
            if backend.is_apple_music() && runtime_ctx::am_account_epoch() != account_epoch {
                return;
            }
            let _ = tx.send(AsyncMsg::DetailPrefetched {
                backend,
                epoch: account_epoch,
                req_kind,
                expected_id,
                res,
            });
            Self::post_ui_wake(hwnd);
        });
        self.hover_prefetch_in_flight = Some((cache_key, handle.abort_handle()));
    }

    /// Zero-clone cached detail tracks (`Arc<[AgentTrackInput]>`), merging pending Apple Music
    /// hybrid entries only when invalidated by `(id, tracks_sig, pending_sig, backend)`.
    pub fn detail_tracks_with_hybrid_arc_for(
        &self,
        det: &ContainerDetailData,
    ) -> std::sync::Arc<[AgentTrackInput]> {
        let is_virtual_pl =
            det.kind == "am-virtual-playlist" || am_import::is_virtual_playlist_id(&det.id);
        let t_sig = track_slice_o1_sig(&det.tracks, self.detail_data_rev);
        let p_sig = pending_sync_o1_sig(&self.am_pending_sync);
        let be_u8 = backend_to_u8(self.settings.playback_backend);
        let mut cache = self.cached_detail_tracks_hybrid.borrow_mut();
        if let Some((ref cid, c_tsig, c_psig, c_be)) = cache.sig {
            if cid == &det.id && c_tsig == t_sig && c_psig == p_sig && c_be == be_u8 {
                return std::sync::Arc::clone(&cache.tracks);
            }
        }
        let merged: std::sync::Arc<[AgentTrackInput]> = if self.settings.playback_backend.is_apple_music()
            && (is_virtual_pl || self.pending_sync_count_for_playlist(&det.id) > 0)
        {
            std::sync::Arc::from(am_import::merge_hybrid_tracks(
                &det.tracks,
                &self.am_pending_sync,
                Some(&det.id),
            ))
        } else {
            std::sync::Arc::from(det.tracks.as_slice())
        };
        cache.sig = Some((det.id.clone(), t_sig, p_sig, be_u8));
        cache.tracks = std::sync::Arc::clone(&merged);
        merged
    }

    pub fn detail_tracks_with_hybrid_arc(&self) -> std::sync::Arc<[AgentTrackInput]> {
        let Some(ref det) = self.detail_data else {
            return std::sync::Arc::from(Vec::<AgentTrackInput>::new());
        };
        self.detail_tracks_with_hybrid_arc_for(det)
    }

    /// Zero-clone cached detail tracks (`Arc<[AgentTrackInput]>`) sorted according to the active
    /// `self.detail_sort_mode`. Keeps `detail_tracks_with_hybrid*` in canonical order for export
    /// and cross-platform playlist transfer while keeping display and playback indices in lockstep.
    pub fn detail_tracks_sorted_arc_for(
        &self,
        det: &ContainerDetailData,
    ) -> std::sync::Arc<[AgentTrackInput]> {
        let base = self.detail_tracks_with_hybrid_arc_for(det);
        let mode = self.detail_sort_mode;
        if (mode.field == DetailSortField::Default && !mode.descending)
            || mode.field == DetailSortField::Year
            || base.len() <= 1
        {
            return base;
        }
        let t_sig = track_slice_o1_sig(&det.tracks, self.detail_data_rev);
        let p_sig = pending_sync_o1_sig(&self.am_pending_sync);
        let be_u8 = backend_to_u8(self.settings.playback_backend);
        let mut cache = self.cached_detail_tracks_sorted.borrow_mut();
        if let Some((ref cid, c_tsig, c_psig, c_be, c_mode)) = cache.sig {
            if cid == &det.id
                && c_tsig == t_sig
                && c_psig == p_sig
                && c_be == be_u8
                && c_mode == mode
            {
                return std::sync::Arc::clone(&cache.tracks);
            }
        }
        let mut sorted = base.to_vec();
        sort_detail_tracks_in_place(&mut sorted, mode);
        let arc: std::sync::Arc<[AgentTrackInput]> = std::sync::Arc::from(sorted);
        cache.sig = Some((det.id.clone(), t_sig, p_sig, be_u8, mode));
        cache.tracks = std::sync::Arc::clone(&arc);
        arc
    }

    pub fn detail_tracks_sorted(&self) -> Vec<AgentTrackInput> {
        let Some(ref det) = self.detail_data else {
            return Vec::new();
        };
        self.detail_tracks_sorted_arc_for(det).to_vec()
    }

    /// The rows a `TrackListSource` index refers to. Must stay the exact list the page draws.
    pub(in crate::app_ui) fn tracks_for_list_source(
        &self,
        source: TrackListSource,
    ) -> Vec<AgentTrackInput> {
        match source {
            TrackListSource::HomeSongs => self.home_songs.clone(),
            TrackListSource::SearchSongs => self.search_songs.clone(),
            TrackListSource::SearchLocalSongs => self.search_local_songs.clone(),
            TrackListSource::LibrarySongs => self.lib_songs_with_hybrid(),
            TrackListSource::LocalMusicSongs => self.current_local_visible_tracks(),
            TrackListSource::DetailTracks => self.detail_tracks_sorted(),
        }
    }

    pub(in crate::app_ui) fn history_tab_tracks(&self, tab: PlayHistoryTab) -> Vec<AgentTrackInput> {
        let entries = match tab {
            PlayHistoryTab::RecentTracks => self.merged_recent_history_tracks(),
            PlayHistoryTab::TopWeek => self.recent_history_bundle.top_week.clone(),
            PlayHistoryTab::TopAllTime => self.recent_history_bundle.top_all_time.clone(),
            PlayHistoryTab::RecentContainers => Vec::new(),
        };
        entries.into_iter().map(|e| e.track).collect()
    }

    pub(in crate::app_ui) fn sync_detail_sort_for_container(&mut self, kind: &str, id: &str) {
        let key = format!("{kind}:{id}");
        self.detail_sort_mode = self
            .detail_sort_overrides
            .get(&key)
            .copied()
            .unwrap_or_default();
    }

    pub(in crate::app_ui) fn persist_current_detail_sort(&mut self) {
        let key = match self.detail_data.as_ref() {
            Some(d) => Some(format!("{}:{}", d.kind, d.id)),
            None => match &self.route {
                PageRoute::ContainerDetail { kind, id, .. } => Some(format!("{kind}:{id}")),
                _ => None,
            },
        };
        if let Some(k) = key {
            if self.detail_sort_mode == DetailSortMode::default() {
                self.detail_sort_overrides.remove(&k);
            } else {
                if self.detail_sort_overrides.len() >= 64
                    && !self.detail_sort_overrides.contains_key(&k)
                {
                    if let Some(first_k) = self.detail_sort_overrides.keys().next().cloned() {
                        self.detail_sort_overrides.remove(&first_k);
                    }
                }
                self.detail_sort_overrides.insert(k, self.detail_sort_mode);
            }
        }
    }

    /// Zero-clone cached Library -> Songs slice (`Arc<[AgentTrackInput]>`), eliminating O(N)
    /// per-frame deep clones on 10k–20k+ song libraries!
    pub fn lib_songs_with_hybrid_arc(&self) -> std::sync::Arc<[AgentTrackInput]> {
        let t_sig = track_slice_o1_sig(&self.lib_songs, self.lib_songs_rev);
        let p_sig = pending_sync_o1_sig(&self.am_pending_sync);
        let be_u8 = backend_to_u8(self.settings.playback_backend);
        let mut cache = self.cached_lib_songs_hybrid.borrow_mut();
        if cache.sig == Some((t_sig, p_sig, be_u8)) {
            return std::sync::Arc::clone(&cache.tracks);
        }
        let merged: std::sync::Arc<[AgentTrackInput]> =
            if self.settings.playback_backend.is_apple_music() && !self.am_pending_sync.is_empty() {
                std::sync::Arc::from(am_import::merge_hybrid_tracks(
                    &self.lib_songs,
                    &self.am_pending_sync,
                    None,
                ))
            } else {
                std::sync::Arc::from(self.lib_songs.as_slice())
            };
        cache.sig = Some((t_sig, p_sig, be_u8));
        cache.tracks = std::sync::Arc::clone(&merged);
        merged
    }

    /// Returns Library -> Songs merged with any pending unsynced external/local library tracks.
    pub fn lib_songs_with_hybrid(&self) -> Vec<AgentTrackInput> {
        self.lib_songs_with_hybrid_arc().to_vec()
    }

    pub fn refresh_am_auto_add_pending_count_async(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        let lib_hint = self.audio_prefs.library_location_url.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let cnt = tokio::task::spawn_blocking(move || {
                am_import::list_staged_am_auto_add_files(lib_hint.as_deref()).len()
            })
            .await
            .unwrap_or(0);
            let _ = tx.send(AsyncMsg::AmAutoAddPendingCountUpdated(cnt));
            Self::post_ui_wake(hwnd);
        });
    }

    /// Directly converts & stages one or more local audio files (`.flac`, `.ncm`, `.mp3`, `.m4a`, `.wav`, `.aiff`)
    /// into AM-Light's own `am_staging` directory + pending Apple Music Library ledger without disrupting
    /// playback or popping up Apple Music. Runs pre-upload cloud existence check when `user_token` is configured!
    pub fn upload_local_audio_files_to_am_library(&mut self, paths: Vec<PathBuf>) {
        let supported: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| p.is_file() && am_import::is_supported_local_audio_path(p))
            .collect();
        if supported.is_empty() {
            self.set_banner(
                "不支持的文件格式。支持 FLAC、NCM、MP3、M4A、WAV 和 AIFF"
                    .to_string(),
                true,
            );
            return;
        }
        if self.local_am_upload_running {
            self.set_banner("正在上传，请等待完成".to_string(), false);
            return;
        }
        self.local_am_upload_running = true;
        let total = supported.len();
        self.set_banner(
            if total == 1 {
                let name = supported[0]
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("本地音频");
                format!("正在处理《{name}》…")
            } else {
                format!("正在处理 {total} 首歌曲…")
            },
            false,
        );

        let lib_hint = self.audio_prefs.library_location_url.clone();
        let utok = self.am_user_token_opt();
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        self.rt.spawn(async move {
            // Entry point #3 pre-upload cloud library check: fetch snapshot ONCE before converting batch!
            let cloud_snapshot = if let Some(ref tok) = utok {
                am_api::fetch_library_songs_snapshot(tok, &sf)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            let lib_hint_blk = lib_hint.clone();
            let tx_item = tx.clone();
            let batch_res = tokio::task::spawn_blocking(move || {
                let mut ok_count = 0usize;
                let mut fail_count = 0usize;
                let mut skipped_existing_count = 0usize;
                let mut first_title = String::new();
                let mut first_err: Option<String> = None;
                let empty_ex = HashSet::new();

                for p in &supported {
                    // Check embedded tags + duration against iCloud snapshot before transcoding!
                    if !cloud_snapshot.is_empty() {
                        let meta = local_media::read_local_audio_metadata(p);
                        if !meta.title.trim().is_empty()
                            && am_api::match_library_song_in_snapshot(
                                &cloud_snapshot,
                                &meta.title,
                                &meta.artist,
                                meta.duration_sec,
                                &empty_ex,
                            )
                            .is_some()
                        {
                            skipped_existing_count += 1;
                            continue;
                        }
                    }

                    match am_import::import_local_audio_file_to_am_library(p, lib_hint_blk.as_deref())
                    {
                        Ok(res) => {
                            ok_count += 1;
                            if first_title.is_empty() {
                                first_title = res.title.clone();
                            }
                            let key = am_import::make_pending_entry_key(&res.artist, &res.title);
                            let staged_str = res.final_path.to_string_lossy().to_string();
                            let entry = am_import::AmPendingSyncEntry {
                                id: key.clone(),
                                title: res.title.clone(),
                                artist: res.artist.clone(),
                                album: res.album.clone(),
                                duration_sec: res.duration_sec,
                                artwork_url: res.artwork_url.clone(),
                                staged_path: staged_str,
                                source_track_id: format!("{}{key}", am_import::AM_PENDING_ID_PREFIX),
                                source_platform: res.source_platform.to_string(),
                                output_format: res.output_format.clone(),
                                target_playlists: Vec::new(),
                                linked_playlist_ids: Vec::new(),
                                auto_add_filename: String::new(),
                                pre_sync_existing_ids: Vec::new(),
                                last_error: String::new(),
                                added_at_unix: current_unix_sec(),
                                status: am_import::AmSyncVerifyStatus::PendingLocal,
                                synced_lib_id: None,
                            };
                            let _ = tx_item.send(AsyncMsg::AmPendingSyncUpserted(entry));
                        }
                        Err(e) => {
                            fail_count += 1;
                            if first_err.is_none() {
                                first_err = Some(e.message);
                            }
                        }
                    }
                }
                (
                    ok_count,
                    fail_count,
                    skipped_existing_count,
                    first_title,
                    first_err,
                )
            })
            .await;

            let Ok((
                ok_count,
                fail_count,
                skipped_existing_count,
                first_title,
                first_err,
            )) = batch_res
            else {
                let _ = tx.send(AsyncMsg::LocalAmUploadDone {
                    ok_count: 0,
                    fail_count: total,
                    skipped_existing_count: 0,
                    first_title: String::new(),
                    err_summary: Some("上传失败，请重试".to_string()),
                });
                Self::post_ui_wake(hwnd);
                return;
            };

            let _ = tx.send(AsyncMsg::LocalAmUploadDone {
                ok_count,
                fail_count,
                skipped_existing_count,
                first_title,
                err_summary: first_err,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn sync_am_library_and_verify_async(&mut self, playlist_id: Option<String>) {
        self.sync_am_library_and_verify_async_scoped(playlist_id, None);
    }

    /// Hardened two-layer Apple Music library sync & verification pipeline:
    /// 1. Snapshots `pre_sync_existing_ids` via `fetch_library_songs_snapshot` BEFORE handoff.
    /// 2. Atomically copies staged files from `am_staging` into `Automatically Add to Apple Music`.
    /// 3. Launches Apple Music silently only when not already running (NEVER calls `ActivateForFile`).
    /// 4. Hoists `downloads::list_downloads()` ONCE per round, detects `LocalIngestState::RejectedNotAdded`,
    ///    distinguishes `AuthExpired` vs `RateLimited` backoff, deduplicates playlist writes via
    ///    `fetch_library_playlist_track_ids`, and tracks per-playlist `linked_playlist_ids` — NEVER
    ///    marking `VerifiedSynced` or deleting `am_staging` files until ALL cloud playlists link!
    pub fn sync_am_library_and_verify_async_scoped(
        &mut self,
        playlist_id: Option<String>,
        single_entry_id: Option<String>,
    ) {
        if self.am_sync_running {
            self.set_banner("正在同步…".to_string(), false);
            return;
        }
        // Strict single-song mutual exclusion before waking Apple Music!
        if self.smtc.status == "Playing" {
            self.control_player("pause", None);
        }

        let mut targets: Vec<am_import::AmPendingSyncEntry> = self
            .am_pending_sync
            .iter()
            .filter(|e| {
                if e.status == am_import::AmSyncVerifyStatus::VerifiedSynced {
                    return false;
                }
                if let Some(ref only_id) = single_entry_id {
                    return e.id == *only_id;
                }
                playlist_id
                    .as_deref()
                    .is_none_or(|pid| e.targets_unlinked_playlist(pid))
            })
            .cloned()
            .collect();

        for ent in &mut self.am_pending_sync {
            if targets.iter().any(|t| t.id == ent.id) {
                ent.status = am_import::AmSyncVerifyStatus::Syncing;
                ent.last_error.clear();
            }
        }
        self.am_sync_running = true;
        self.am_sync_status_text = Some("正在同步…".to_string());
        self.am_sync_last_report = None;
        self.set_banner("正在同步…".to_string(), false);

        if self.wake_hwnd == 0 {
            return;
        }

        let cancel_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_bg = std::sync::Arc::clone(&cancel_flag);
        let lib_hint = self.audio_prefs.library_location_url.clone();
        let utok = self.am_user_token_opt();
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        let handle = self.rt.spawn(async move {
            let is_cancelled = || cancel_bg.load(std::sync::atomic::Ordering::Acquire);

            // Pick up any untracked files already sitting in `Automatically Add` during full-library sync
            if playlist_id.is_none() && single_entry_id.is_none() {
                let lib_hint_scan = lib_hint.clone();
                let disk_files = tokio::task::spawn_blocking(move || {
                    am_import::list_staged_am_auto_add_files(lib_hint_scan.as_deref())
                })
                .await
                .unwrap_or_default();
                for df in disk_files {
                    let df_str = df.to_string_lossy().to_string();
                    let df_name = df
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let already = targets.iter().any(|t| {
                        t.staged_path.eq_ignore_ascii_case(&df_str)
                            || (!t.auto_add_filename.is_empty()
                                && t.auto_add_filename.eq_ignore_ascii_case(&df_name))
                    });
                    if !already {
                        let meta = local_media::read_local_audio_metadata(&df);
                        let (fallback_artist, fallback_title) =
                            am_import::infer_artist_title_from_filename(&df);
                        let title = if !meta.title.trim().is_empty() {
                            meta.title
                        } else {
                            fallback_title
                        };
                        let artist = if !meta.artist.trim().is_empty() {
                            meta.artist
                        } else {
                            fallback_artist
                        };
                        let key = am_import::make_pending_entry_key(&artist, &title);
                        if !targets.iter().any(|t| t.id == key) {
                            let ext = df
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("m4a")
                                .to_ascii_uppercase();
                            let entry = am_import::AmPendingSyncEntry {
                                id: key.clone(),
                                title,
                                artist,
                                album: meta.album,
                                duration_sec: meta.duration_sec,
                                artwork_url: meta.artwork_url,
                                staged_path: df_str,
                                source_track_id: format!("{}{key}", am_import::AM_PENDING_ID_PREFIX),
                                source_platform: "本地文件".to_string(),
                                output_format: ext,
                                target_playlists: Vec::new(),
                                linked_playlist_ids: Vec::new(),
                                auto_add_filename: df_name,
                                pre_sync_existing_ids: Vec::new(),
                                last_error: String::new(),
                                added_at_unix: current_unix_sec(),
                                status: am_import::AmSyncVerifyStatus::Syncing,
                                synced_lib_id: None,
                            };
                            let _ = tx.send(AsyncMsg::AmPendingSyncUpserted(entry.clone()));
                            targets.push(entry);
                        }
                    }
                }
            }

            if is_cancelled() {
                return;
            }

            // Phase 0: Snapshot existing cloud library IDs BEFORE handing files to `Automatically Add`
            // so pre-existing tracks are never confused for newly uploaded editions!
            let mut pre_sync_ids: HashSet<String> = HashSet::new();
            let mut pre_existing_matches: HashMap<String, String> = HashMap::new();
            if let Some(ref tok) = utok {
                let _ = tx.send(AsyncMsg::AmSyncVerifyProgress {
                    status_text: "正在同步…".to_string(),
                });
                Self::post_ui_wake(hwnd);
                match am_api::fetch_library_songs_snapshot(tok, &sf).await {
                    Ok(snap) => {
                        let empty_ex = HashSet::new();
                        for m in &snap {
                            pre_sync_ids.insert(m.library_id.clone());
                        }
                        for ent in &targets {
                            if let Some(m) = am_api::match_library_song_in_snapshot(
                                &snap,
                                &ent.title,
                                &ent.artist,
                                ent.duration_sec,
                                &empty_ex,
                            ) {
                                pre_existing_matches.insert(ent.id.clone(), m.library_id.clone());
                            }
                        }
                    }
                    Err(am_api::LibraryCheckError::AuthExpired) => {
                        let err_msg = "授权已过期，请在设置中重新配置个人资料库授权".to_string();
                        for ent in &targets {
                            let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                entry_id: ent.id.clone(),
                                status: am_import::AmSyncVerifyStatus::VerifyFailed(err_msg.clone()),
                                synced_lib_id: None,
                                linked_playlist_ids: Vec::new(),
                                auto_add_filename: None,
                                last_error: Some(err_msg.clone()),
                            });
                        }
                        let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                            verified_count: 0,
                            local_only_count: 0,
                            failed_count: targets.len(),
                            playlist_linked_count: 0,
                            playlist_id,
                            affected_playlist_ids: Vec::new(),
                            summary: err_msg,
                            is_err: true,
                        });
                        Self::post_ui_wake(hwnd);
                        return;
                    }
                    Err(am_api::LibraryCheckError::RateLimited) => {
                        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    }
                    Err(am_api::LibraryCheckError::Transient(_)) => {}
                }
            }

            if is_cancelled() {
                return;
            }

            if targets.is_empty() {
                let wake_res = tokio::task::spawn_blocking(am_import::launch_apple_music_app_for_sync)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
                let (summary, is_err) = match wake_res {
                    Ok(()) => (
                        "没有待同步的歌曲".to_string(),
                        false,
                    ),
                    Err(e) => (format!("无法打开 Apple Music：{e}"), true),
                };
                let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                    verified_count: 0,
                    local_only_count: 0,
                    failed_count: 0,
                    playlist_linked_count: 0,
                    playlist_id,
                    affected_playlist_ids: Vec::new(),
                    summary,
                    is_err,
                });
                Self::post_ui_wake(hwnd);
                return;
            }

            // Phase 1: Copy staged files from AM-Light's `am_staging` into `Automatically Add`
            // ONLY for entries not already matched in cloud library, then launch Apple Music silently
            // (NEVER call `ActivateForFile("open")` on files in `Automatically Add`!).
            let mut need_copy_targets: Vec<am_import::AmPendingSyncEntry> = targets
                .iter()
                .filter(|e| e.synced_lib_id.is_none() && !pre_existing_matches.contains_key(&e.id))
                .cloned()
                .collect();
            if !need_copy_targets.is_empty() {
                let hint_cp = lib_hint.clone();
                let copy_res = tokio::task::spawn_blocking(move || {
                    let outcomes =
                        am_import::copy_staged_files_to_am_auto_add(&mut need_copy_targets, hint_cp.as_deref())?;
                    Ok::<_, String>((need_copy_targets, outcomes))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);

                match copy_res {
                    Ok((updated_slice, outcomes)) => {
                        for upd in updated_slice {
                            if let Some(t) = targets.iter_mut().find(|x| x.id == upd.id) {
                                t.auto_add_filename = upd.auto_add_filename.clone();
                            }
                        }
                        for oc in outcomes {
                            let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                entry_id: oc.entry_id,
                                status: am_import::AmSyncVerifyStatus::Syncing,
                                synced_lib_id: None,
                                linked_playlist_ids: Vec::new(),
                                auto_add_filename: Some(oc.auto_add_filename),
                                last_error: None,
                            });
                        }
                    }
                    Err(e) => {
                        crate::logger::warn("am_sync", &format!("copy to the auto-add folder failed: {e}"));
                    }
                }
                Self::post_ui_wake(hwnd);
            }

            if is_cancelled() {
                return;
            }

            let wake_res = tokio::task::spawn_blocking(am_import::launch_apple_music_app_for_sync)
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            if let Err(e) = wake_res {
                let e = format!("无法打开 Apple Music：{e}");
                for ent in &targets {
                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                        entry_id: ent.id.clone(),
                        status: am_import::AmSyncVerifyStatus::VerifyFailed(e.clone()),
                        synced_lib_id: None,
                        linked_playlist_ids: Vec::new(),
                        auto_add_filename: None,
                        last_error: Some(e.clone()),
                    });
                }
                let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                    verified_count: 0,
                    local_only_count: 0,
                    failed_count: targets.len(),
                    playlist_linked_count: 0,
                    playlist_id,
                    affected_playlist_ids: Vec::new(),
                    summary: e,
                    is_err: true,
                });
                Self::post_ui_wake(hwnd);
                return;
            }

            let total_n = targets.len();
            let _ = tx.send(AsyncMsg::AmSyncVerifyProgress {
                status_text: "正在同步…".to_string(),
            });
            Self::post_ui_wake(hwnd);

            // Phase 2: Multi-round verification with hoisted `list_downloads()`, `Not Added` detection,
            // `AuthExpired` fail-fast, `RateLimited` exponential backoff, and strict per-playlist linking!
            let mut verified_ids: HashSet<String> = HashSet::new();
            let mut local_ingested_ids: HashSet<String> = HashSet::new();
            let mut rejected_reasons: HashMap<String, String> = HashMap::new();
            let mut link_errors: HashMap<String, String> = HashMap::new();
            let mut affected_playlist_ids: Vec<String> = Vec::new();
            let mut playlist_linked_count = 0usize;
            let mut rate_limit_backoff_sec: u64 = 4;

            let intervals: &[u64] = if utok.is_some() {
                &[4, 6, 8, 10, 12, 16]
            } else {
                &[3, 4, 5]
            };

            for &wait_sec in intervals {
                if is_cancelled() {
                    return;
                }
                if verified_ids.len() + rejected_reasons.len() >= targets.len() {
                    break;
                }
                // Sleep in 500ms slices so cancellation is responsive
                let mut slept_ms = 0u64;
                let target_ms = wait_sec * 1000;
                while slept_ms < target_ms {
                    if is_cancelled() {
                        return;
                    }
                    let step = (target_ms - slept_ms).min(500);
                    tokio::time::sleep(std::time::Duration::from_millis(step)).await;
                    slept_ms += step;
                }
                if is_cancelled() {
                    return;
                }

                // Hoist `downloads::list_downloads()` ONCE per polling round!
                let hint_dl = lib_hint.clone();
                let media_items = tokio::task::spawn_blocking(move || {
                    downloads::list_downloads(hint_dl.as_deref())
                        .map(|d| d.items)
                        .unwrap_or_default()
                })
                .await
                .unwrap_or_default();

                // Fetch cloud library snapshot ONCE per polling round!
                let mut cloud_snap_opt: Option<Vec<am_api::LibrarySongMatch>> = None;
                let mut playlist_members_cache: HashMap<String, HashSet<String>> = HashMap::new();
                if let Some(ref tok) = utok {
                    match am_api::fetch_library_songs_snapshot(tok, &sf).await {
                        Ok(snap) => {
                            cloud_snap_opt = Some(snap);
                            rate_limit_backoff_sec = 4;
                        }
                        Err(am_api::LibraryCheckError::AuthExpired) => {
                            let err_msg = "授权已过期，请在设置中重新配置个人资料库授权".to_string();
                            for ent in &targets {
                                if !verified_ids.contains(&ent.id) {
                                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                        entry_id: ent.id.clone(),
                                        status: am_import::AmSyncVerifyStatus::VerifyFailed(err_msg.clone()),
                                        synced_lib_id: ent.synced_lib_id.clone(),
                                        linked_playlist_ids: ent.linked_playlist_ids.clone(),
                                        auto_add_filename: None,
                                        last_error: Some(err_msg.clone()),
                                    });
                                }
                            }
                            let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                                verified_count: verified_ids.len(),
                                local_only_count: local_ingested_ids.len(),
                                failed_count: targets.len().saturating_sub(verified_ids.len()),
                                playlist_linked_count,
                                playlist_id,
                                affected_playlist_ids,
                                summary: err_msg,
                                is_err: true,
                            });
                            Self::post_ui_wake(hwnd);
                            return;
                        }
                        Err(am_api::LibraryCheckError::RateLimited) => {
                            let _ = tx.send(AsyncMsg::AmSyncVerifyProgress {
                                status_text: format!(
                                    "请求过于频繁，{rate_limit_backoff_sec} 秒后重试"
                                ),
                            });
                            Self::post_ui_wake(hwnd);
                            tokio::time::sleep(std::time::Duration::from_secs(rate_limit_backoff_sec)).await;
                            rate_limit_backoff_sec = (rate_limit_backoff_sec * 2).min(32);
                            continue;
                        }
                        Err(am_api::LibraryCheckError::Transient(_)) => {}
                    }
                }

                let mut auth_expired_abort_msg: Option<String> = None;
                for ent in &mut targets {
                    if is_cancelled() {
                        return;
                    }
                    if verified_ids.contains(&ent.id) || rejected_reasons.contains_key(&ent.id) {
                        continue;
                    }

                    let pre_matched_id = pre_existing_matches.get(&ent.id).cloned();
                    let local_state = if ent.synced_lib_id.is_some() || pre_matched_id.is_some() {
                        am_import::LocalIngestState::Ingested
                    } else {
                        am_import::check_local_am_media_ingested(
                            ent,
                            &media_items,
                            lib_hint.as_deref(),
                        )
                    };

                    match local_state {
                        am_import::LocalIngestState::RejectedNotAdded(reason) => {
                            let full_reason = if let Some(rest) =
                                reason.strip_prefix("被 Apple Music 拒收 (Not Added): ")
                            {
                                format!("Apple Music 不支持此文件：{rest}")
                            } else if let Some(rest) =
                                reason.strip_prefix("被 Apple Music 拒收 (Not Added)：")
                            {
                                format!("Apple Music 不支持此文件：{rest}")
                            } else if reason.starts_with("Apple Music 不支持此文件：") {
                                reason
                            } else {
                                format!("Apple Music 不支持此文件：{reason}")
                            };
                            rejected_reasons.insert(ent.id.clone(), full_reason.clone());
                            ent.status = am_import::AmSyncVerifyStatus::VerifyFailed(full_reason.clone());
                            ent.last_error = full_reason.clone();
                            let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                entry_id: ent.id.clone(),
                                status: am_import::AmSyncVerifyStatus::VerifyFailed(full_reason.clone()),
                                synced_lib_id: ent.synced_lib_id.clone(),
                                linked_playlist_ids: ent.linked_playlist_ids.clone(),
                                auto_add_filename: None,
                                last_error: Some(full_reason),
                            });
                            Self::post_ui_wake(hwnd);
                            continue;
                        }
                        am_import::LocalIngestState::Ingested => {
                            if local_ingested_ids.insert(ent.id.clone()) && utok.is_some() {
                                let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                    entry_id: ent.id.clone(),
                                    status: am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud,
                                    synced_lib_id: ent.synced_lib_id.clone(),
                                    linked_playlist_ids: ent.linked_playlist_ids.clone(),
                                    auto_add_filename: None,
                                    last_error: None,
                                });
                                Self::post_ui_wake(hwnd);
                            }
                        }
                        am_import::LocalIngestState::Pending => {}
                    }

                    let locally_in = local_ingested_ids.contains(&ent.id);

                    if let Some(ref tok) = utok {
                        let mut resolved_lib_id: Option<String> =
                            ent.synced_lib_id.clone().or(pre_matched_id);

                        if resolved_lib_id.is_none() && locally_in {
                            let mut exclude_ids = pre_sync_ids.clone();
                            for pid_ex in &ent.pre_sync_existing_ids {
                                exclude_ids.insert(pid_ex.clone());
                            }
                            if let Some(ref snap) = cloud_snap_opt {
                                if let Some(hit) = am_api::match_library_song_in_snapshot(
                                    snap,
                                    &ent.title,
                                    &ent.artist,
                                    ent.duration_sec,
                                    &exclude_ids,
                                ) {
                                    resolved_lib_id = Some(hit.library_id.clone());
                                }
                            }
                            if resolved_lib_id.is_none() {
                                match am_api::search_library_song_checked(
                                    tok,
                                    &sf,
                                    &ent.title,
                                    &ent.artist,
                                    ent.duration_sec,
                                    &exclude_ids,
                                )
                                .await
                                {
                                    Ok(Some(hit)) => {
                                        resolved_lib_id = Some(hit.library_id);
                                    }
                                    Ok(None) => {}
                                    Err(am_api::LibraryCheckError::AuthExpired) => {
                                        auth_expired_abort_msg = Some(
                                            "授权已过期，请在设置中重新配置个人资料库授权"
                                                .to_string(),
                                        );
                                        break;
                                    }
                                    Err(am_api::LibraryCheckError::RateLimited) => {
                                        tokio::time::sleep(std::time::Duration::from_secs(rate_limit_backoff_sec)).await;
                                        rate_limit_backoff_sec = (rate_limit_backoff_sec * 2).min(32);
                                    }
                                    Err(am_api::LibraryCheckError::Transient(_)) => {}
                                }
                            }
                        }

                        if let Some(lib_id) = resolved_lib_id {
                            ent.synced_lib_id = Some(lib_id.clone());
                            let unlinked = ent.unlinked_cloud_playlists();
                            let mut newly_linked: Vec<String> = Vec::new();
                            let mut failed_pl_err: Option<String> = None;

                            for (pid, pname) in &unlinked {
                                if !playlist_members_cache.contains_key(pid) {
                                    if let Ok(ids) =
                                        am_api::fetch_library_playlist_track_ids(tok, &sf, pid).await
                                    {
                                        playlist_members_cache.insert(pid.clone(), ids);
                                    }
                                }
                                let already_member = playlist_members_cache
                                    .get(pid)
                                    .is_some_and(|set| set.contains(&lib_id));
                                if already_member {
                                    ent.mark_playlist_linked(pid);
                                    newly_linked.push(pid.clone());
                                    if !affected_playlist_ids.iter().any(|x| x == pid) {
                                        affected_playlist_ids.push(pid.clone());
                                    }
                                    continue;
                                }
                                match am_api::add_tracks_to_library_playlist(
                                    pid,
                                    std::slice::from_ref(&lib_id),
                                    Some(tok.clone()),
                                    Some(sf.clone()),
                                )
                                .await
                                {
                                    Ok(()) => {
                                        ent.mark_playlist_linked(pid);
                                        newly_linked.push(pid.clone());
                                        playlist_linked_count += 1;
                                        playlist_members_cache
                                            .entry(pid.clone())
                                            .or_default()
                                            .insert(lib_id.clone());
                                        if !affected_playlist_ids.iter().any(|x| x == pid) {
                                            affected_playlist_ids.push(pid.clone());
                                        }
                                    }
                                    Err(e) => {
                                        // Only the answer may have been lost: look again before
                                        // the next try, or the song ends up in the list twice.
                                        playlist_members_cache.remove(pid);
                                        failed_pl_err = Some(format!("无法添加到“{pname}”：{e}"));
                                    }
                                }
                            }

                            if ent.all_cloud_playlists_linked() && failed_pl_err.is_none() {
                                verified_ids.insert(ent.id.clone());
                                ent.status = am_import::AmSyncVerifyStatus::VerifiedSynced;
                                ent.last_error.clear();
                                let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                    entry_id: ent.id.clone(),
                                    status: am_import::AmSyncVerifyStatus::VerifiedSynced,
                                    synced_lib_id: Some(lib_id),
                                    linked_playlist_ids: ent.linked_playlist_ids.clone(),
                                    auto_add_filename: None,
                                    last_error: Some(String::new()),
                                });
                                Self::post_ui_wake(hwnd);
                            } else {
                                // NEVER mark `VerifiedSynced` or delete staged file if any cloud playlist link failed!
                                let err_str = failed_pl_err
                                    .unwrap_or_else(|| "部分歌曲未能添加到播放列表，请重试".to_string());
                                link_errors.insert(ent.id.clone(), err_str.clone());
                                ent.last_error = err_str.clone();
                                let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                                    entry_id: ent.id.clone(),
                                    status: am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud,
                                    synced_lib_id: Some(lib_id),
                                    linked_playlist_ids: ent.linked_playlist_ids.clone(),
                                    auto_add_filename: None,
                                    last_error: Some(err_str),
                                });
                                Self::post_ui_wake(hwnd);
                            }
                        }
                    } else if locally_in && ent.all_cloud_playlists_linked() {
                        // Without cloud token and with no cloud playlists waiting to link,
                        // local Apple Music Media ingestion is our verified signal!
                        verified_ids.insert(ent.id.clone());
                        ent.status = am_import::AmSyncVerifyStatus::VerifiedSynced;
                        let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                            entry_id: ent.id.clone(),
                            status: am_import::AmSyncVerifyStatus::VerifiedSynced,
                            synced_lib_id: None,
                            linked_playlist_ids: ent.linked_playlist_ids.clone(),
                            auto_add_filename: None,
                            last_error: Some(String::new()),
                        });
                        Self::post_ui_wake(hwnd);
                    }
                }

                if let Some(err_msg) = auth_expired_abort_msg {
                    for ent in &mut targets {
                        if verified_ids.contains(&ent.id) || rejected_reasons.contains_key(&ent.id) {
                            continue;
                        }
                        ent.status = am_import::AmSyncVerifyStatus::VerifyFailed(err_msg.clone());
                        ent.last_error = err_msg.clone();
                        let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                            entry_id: ent.id.clone(),
                            status: am_import::AmSyncVerifyStatus::VerifyFailed(err_msg.clone()),
                            synced_lib_id: ent.synced_lib_id.clone(),
                            linked_playlist_ids: ent.linked_playlist_ids.clone(),
                            auto_add_filename: None,
                            last_error: Some(err_msg.clone()),
                        });
                    }
                    let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                        verified_count: verified_ids.len(),
                        local_only_count: local_ingested_ids.len(),
                        failed_count: targets.len().saturating_sub(verified_ids.len()),
                        playlist_linked_count,
                        playlist_id,
                        affected_playlist_ids,
                        summary: err_msg,
                        is_err: true,
                    });
                    Self::post_ui_wake(hwnd);
                    return;
                }

                if verified_ids.len() + rejected_reasons.len() < targets.len() {
                    let done_n = verified_ids.len();
                    let rej_n = rejected_reasons.len();
                    let rej_note = if rej_n > 0 {
                        format!("，{rej_n} 首不受支持")
                    } else {
                        String::new()
                    };
                    let prog_msg = format!("正在同步 {done_n}/{total_n}{rej_note}");
                    let _ = tx.send(AsyncMsg::AmSyncVerifyProgress {
                        status_text: prog_msg,
                    });
                    Self::post_ui_wake(hwnd);
                }
            }

            if is_cancelled() {
                return;
            }

            // Phase 3: Honestly report remaining unverified / rejected / partially-linked entries
            let mut local_only_count = 0usize;
            let mut failed_count = 0usize;
            for ent in &targets {
                if verified_ids.contains(&ent.id) {
                    continue;
                }
                if let Some(reason) = rejected_reasons.get(&ent.id) {
                    failed_count += 1;
                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                        entry_id: ent.id.clone(),
                        status: am_import::AmSyncVerifyStatus::VerifyFailed(reason.clone()),
                        synced_lib_id: ent.synced_lib_id.clone(),
                        linked_playlist_ids: ent.linked_playlist_ids.clone(),
                        auto_add_filename: None,
                        last_error: Some(reason.clone()),
                    });
                } else if let Some(lerr) = link_errors.get(&ent.id) {
                    failed_count += 1;
                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                        entry_id: ent.id.clone(),
                        status: am_import::AmSyncVerifyStatus::VerifyFailed(lerr.clone()),
                        synced_lib_id: ent.synced_lib_id.clone(),
                        linked_playlist_ids: ent.linked_playlist_ids.clone(),
                        auto_add_filename: None,
                        last_error: Some(lerr.clone()),
                    });
                } else if local_ingested_ids.contains(&ent.id) {
                    local_only_count += 1;
                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                        entry_id: ent.id.clone(),
                        status: am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud,
                        synced_lib_id: ent.synced_lib_id.clone(),
                        linked_playlist_ids: ent.linked_playlist_ids.clone(),
                        auto_add_filename: None,
                        last_error: None,
                    });
                } else {
                    failed_count += 1;
                    let reason = "未完成".to_string();
                    let _ = tx.send(AsyncMsg::AmSyncEntryStatusUpdated {
                        entry_id: ent.id.clone(),
                        status: am_import::AmSyncVerifyStatus::VerifyFailed(reason.clone()),
                        synced_lib_id: ent.synced_lib_id.clone(),
                        linked_playlist_ids: ent.linked_playlist_ids.clone(),
                        auto_add_filename: None,
                        last_error: Some(reason),
                    });
                }
            }

            let verified_count = verified_ids.len();
            let rejected_count = rejected_reasons.len();
            let (summary, is_err) = if verified_count == targets.len() {
                if utok.is_some() {
                        (format!("已同步 {verified_count}/{total_n} 首"), false)
                    } else {
                    (
                        format!(
                            "已添加 {verified_count}/{total_n} 首。配置个人资料库授权后可确认是否已同步到 iCloud"
                        ),
                        false,
                    )
                }
            } else if rejected_count > 0 && verified_count == 0 && local_only_count == 0 {
                (
                    format!(
                        "同步失败：{rejected_count} 首歌曲的格式不受支持"
                    ),
                    true,
                )
            } else if verified_count > 0 || local_only_count > 0 {
                let rej_note = if rejected_count > 0 {
                    format!("，其中 {rejected_count} 首不受支持")
                } else {
                    String::new()
                };
                (
                    format!(
                        "已同步 {verified_count} 首，{local_only_count} 首等待上传，{failed_count} 首失败{rej_note}"
                    ),
                    failed_count > 0,
                )
            } else {
                (
                    "同步失败。请确认 Apple Music 已登录，并已开启“同步资料库”"
                        .to_string(),
                    true,
                )
            };

            let _ = tx.send(AsyncMsg::AmSyncVerifyFinished {
                verified_count,
                local_only_count,
                failed_count,
                playlist_linked_count,
                playlist_id,
                affected_playlist_ids,
                summary,
                is_err,
            });
            Self::post_ui_wake(hwnd);
        });
        self.am_sync_abort = Some(handle.abort_handle());
        self.am_sync_cancel = Some(cancel_flag);
    }
}
