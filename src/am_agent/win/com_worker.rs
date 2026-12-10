use super::*;

pub(in crate::am_agent::win) static WORKER_TX: Lazy<Mutex<Option<(u64, Sender<WorkerCmd>)>>> = Lazy::new(|| Mutex::new(None));
pub(in crate::am_agent::win) static WORKER_GEN: AtomicU64 = AtomicU64::new(0);
pub(in crate::am_agent::win) static WORKER_TX_POISON_REPORTED: AtomicBool = AtomicBool::new(false);

pub(in crate::am_agent::win) fn report_worker_tx_poison_once(site: &'static str) {
    if !WORKER_TX_POISON_REPORTED.swap(true, Ordering::AcqRel) {
        let msg = crate::sync_guard::format_poison_recovered_banner("am_agent::WORKER_TX", site);
        crate::logger::error("AMAgent", &msg);
        crate::sync_guard::push_lock_fault_banner(msg);
    }
}

pub(in crate::am_agent::win) fn clear_worker_tx_if_gen(worker_gen: u64) {
    let mut guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
        report_worker_tx_poison_once("clear_worker_tx_if_gen");
        poisoned.into_inner()
    });
    if guard.as_ref().is_some_and(|(g, _)| *g == worker_gen) {
        *guard = None;
    }
}

pub(in crate::am_agent::win) struct WorkerTxResetGuard {
    pub(in crate::am_agent::win) worker_gen: u64,
}

impl Drop for WorkerTxResetGuard {
    fn drop(&mut self) {
        clear_worker_tx_if_gen(self.worker_gen);
    }
}

pub(in crate::am_agent::win) unsafe fn execute_worker_play_tracks(
    session: &mut Option<AgentSession>,
    last_queue_sync: &mut Instant,
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
) -> Result<SmtcState, String> {
    if tracks.is_empty() {
        return Err("无可播放曲目".to_string());
    }
    let desired_shuffle = DESIRED_SHUFFLE.load(Ordering::Acquire);
    let seed = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64)
        ^ (PLAY_CMD_EPOCH
            .load(Ordering::Acquire)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let (active_tracks, orig_tracks, active_start_idx, shuffle_active) =
        prepare_play_tracks_queue(tracks, start_index, desired_shuffle, seed);
    execute_worker_start_tracks_inner(
        session,
        last_queue_sync,
        active_tracks,
        active_start_idx,
        Some((orig_tracks, shuffle_active)),
    )
}

pub(in crate::am_agent::win) unsafe fn execute_worker_jump_queue_index(
    session: &mut Option<AgentSession>,
    last_queue_sync: &mut Instant,
    index: usize,
) -> Result<SmtcState, String> {
    let live_queue = SHARED
        .read()
        .ok()
        .map(|s| s.queue_tracks.clone())
        .filter(|q| !q.is_empty())
        .or_else(|| {
            session
                .as_ref()
                .map(|s| s.last_queue.clone())
                .filter(|q| !q.is_empty())
        })
        .unwrap_or_default();
    if live_queue.is_empty() {
        return Err("无可播放曲目".to_string());
    }
    let safe_idx = index.min(live_queue.len() - 1);
    execute_worker_start_tracks_inner(session, last_queue_sync, live_queue, safe_idx, None)
}

unsafe fn execute_worker_start_tracks_inner(
    session: &mut Option<AgentSession>,
    last_queue_sync: &mut Instant,
    tracks: Vec<AgentTrackInput>,
    start_index: usize,
    replace_orig_and_shuffle: Option<(Vec<AgentTrackInput>, bool)>,
) -> Result<SmtcState, String> {
    if tracks.is_empty() {
        return Err("无可播放曲目".to_string());
    }
    let preserved_orig = session
        .as_ref()
        .map(|s| (s.original_queue.clone(), s.shuffle_active));
    if session.is_none() {
        *session = Some(AgentSession::connect()?);
    }

    // Slice bounded window around start_index for fast IPC while retaining full prefix when len <= 120
    let safe_idx = start_index.min(tracks.len() - 1);
    let (windowed, rel_selected) = slice_playback_window(&tracks, safe_idx);

    if let Ok(mut snap) = SHARED.write() {
        snap.queue_tracks = tracks.clone();
        for t in &tracks {
            cache_track_meta_in_snapshot(&mut snap, t);
        }
    }

    let chosen = &tracks[safe_idx];
    let cmd_ep = PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let onset_ep = crate::audio_viz::reset_amp_agent_audio_onset();
    let mut start_cmd_id = session
        .as_ref()
        .map(|s| s.cmds.start_or_queue_playback)
        .unwrap_or(
            crate::amp_compat::PlaybackCommandTable::MODERN_11792_PLUS
                .start_or_queue_playback,
        );
    let chosen_mode = if track_uses_store_catalog_id(chosen) {
        "store"
    } else {
        "library"
    };
    let mut sent_params_summary = format!(
        "mode={chosen_mode}, selectedTrackIndex=0, rel_selected={rel_selected}, window_len={}, req_id={}, adam_id={}, title='{}'",
        windowed.len(),
        chosen.id,
        chosen.effective_adam_id(),
        chosen.name
    );
    // Initialize clean pre-buffering state BEFORE `StartOrQueuePlayback` while
    // preserving `transition_from_pqi = snap.pqi_id` so out-of-proc `pb_invoke`
    // callbacks from the outgoing track are strictly rejected!
    if let Ok(mut snap) = SHARED.write() {
        snap.transition_from_pqi = snap.pqi_id;
        snap.cmd_in_flight = true;
        snap.pending_play_tracks = true;
        snap.cmd_epoch = cmd_ep;
        snap.resolved_epoch = 0;
        snap.settled_play_epoch = 0;
        snap.desired_playing = true;
        snap.audio_onset_watch_epoch = onset_ep;
        snap.play_btn_shows_pause = false;
        snap.seeking_in_flight = 0;
        snap.optimistic_seek_target = None;
        clear_optimistic_pause_atomic();
        snap.optimistic_pause_until = None;
        snap.post_resume_resync_until = None;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.requested_track_id = Some(chosen.id.clone());
        snap.requested_library_item_id = None;
        snap.adam_id = Some(chosen.effective_adam_id());
        snap.current_descriptor = None;
        snap.title = chosen.name.clone();
        snap.artist = chosen.artist_name.clone();
        snap.album = chosen.album_name.clone();
        snap.duration_sec = chosen.duration_sec;
        snap.artwork_url = chosen.artwork_url.clone();
        snap.audio_quality = format_audio_traits_badge(&chosen.audio_traits);
        snap.live_agent_sample_rate = None;
        snap.live_agent_bit_depth = None;
        snap.live_agent_format = None;
        snap.anchor_pos_sec = 0.0;
        snap.anchor_instant = None;
        snap.track_started_at = Some(Instant::now());
        snap.awaiting_audio_onset = true;
        snap.onset_playing_confirmed_at = None;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.pending_reload_seek = None;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: cmd_ep,
            command_id: start_cmd_id,
            expected_adam_id: chosen.effective_adam_id(),
            expected_requested_id: chosen.id.clone(),
            expected_library_item_id: None,
            expected_title: chosen.name.clone(),
            expected_artist: chosen.artist_name.clone(),
            sent_params_summary: sent_params_summary.clone(),
            sent_at: Instant::now(),
        });
        snap.recompute_current_stream_specs();
    }
    bump_state_seq();

    let record_resolved_lib_id = |lib_id: &str| {
        if let Ok(mut snap) = SHARED.write() {
            snap.requested_library_item_id = Some(lib_id.to_string());
            if let Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch,
                expected_library_item_id,
                sent_params_summary: exp_summary,
                ..
            }) = snap.pending_expectation.as_mut()
            {
                if *cmd_epoch == cmd_ep {
                    *expected_library_item_id = Some(lib_id.to_string());
                    if !exp_summary.contains("libraryItemID=") {
                        exp_summary.push_str(", libraryItemID=");
                        exp_summary.push_str(lib_id);
                    }
                }
            }
        }
    };

    crate::am_exclusive::notify_transport(
        crate::am_exclusive::ExclusiveTransportEvent::SelectionArm,
    );
    let mut cmd_res = if let Some(sess) = session.as_mut() {
        start_cmd_id = sess.cmds.start_or_queue_playback;
        sess.start_or_queue_tracks_window(
            windowed,
            rel_selected,
            "play",
            cmd_ep,
            record_resolved_lib_id,
        )
    } else {
        Err(LibraryResolveError::Transport("会话未初始化".to_string()))
    };

    // Auto-reconnect once ONLY on COM/RPC transport failure (never when the
    // track is genuinely missing from the local synced Apple Music library DB).
    if cmd_res.as_ref().is_err_and(LibraryResolveError::is_transport) {
        *session = None;
        if let Ok(mut fresh) = AgentSession::connect() {
            start_cmd_id = fresh.cmds.start_or_queue_playback;
            cmd_res = fresh.start_or_queue_tracks_window(
                windowed,
                rel_selected,
                "play",
                cmd_ep,
                record_resolved_lib_id,
            );
            *session = Some(fresh);
        }
    }

    if let Ok(mut snap) = SHARED.write() {
        snap.cmd_in_flight = false;
    }

    match cmd_res {
        Ok(started) => {
            if let Some(ref lib_id) = started.chosen_library_item_id {
                sent_params_summary.push_str(&format!(
                    ", used_library_params={}, libraryItemID={lib_id}",
                    started.used_library_params
                ));
            }
            let resp = started.response;
            let err_code = resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
            if err_code != 0 {
                if let Some(sess) = session.as_mut() {
                    sess.cancel_pending_queue_later();
                    sess.cancel_pending_user_queue_next();
                }
                let err_rec = if let Ok(mut snap) = SHARED.write() {
                    snap.status = "Stopped".to_string();
                    snap.active = false;
                    snap.desired_playing = false;
                    snap.awaiting_audio_onset = false;
                    snap.onset_playing_confirmed_at = None;
                    snap.audio_onset_watch_epoch = 0;
                    snap.scrubber_indeterminate = false;
                    snap.pending_play_tracks = false;
                    snap.transition_from_pqi = None;
                    snap.settled_play_epoch = 0;
                    snap.requested_library_item_id = None;
                    snap.pending_expectation = None;
                    Some(snap.record_command_error_mismatch(
                        "StartOrQueuePlayback",
                        start_cmd_id,
                        err_code,
                        chosen.name.clone(),
                        chosen.effective_adam_id(),
                        sent_params_summary,
                    ))
                } else {
                    None
                };
                if let Some(rec) = err_rec {
                    log_playback_mismatch(&rec);
                }
                crate::audio_viz::clear_amp_agent_audio_onset_watch();
                bump_state_seq();
                crate::audio_viz::wake_registered_ui_window();
                return Err(format!(
                    "AMPLibraryAgent 返回错误码 err={err_code}（请确认桌面版 Apple Music 已登录订阅账号）"
                ));
            }
            crate::am_exclusive::notify_transport(
                crate::am_exclusive::ExclusiveTransportEvent::Skip,
            );
            let cur_vol = SHARED.read().map(|s| s.volume).unwrap_or(0.75);
            if let Some(sess) = session.as_mut() {
                if let Some((orig_q, shuf_active)) = replace_orig_and_shuffle {
                    sess.original_queue = orig_q;
                    sess.shuffle_active = shuf_active;
                } else if let Some((orig_q, shuf_active)) = preserved_orig {
                    if sess.original_queue.is_empty() && !orig_q.is_empty() {
                        sess.original_queue = orig_q;
                    }
                    sess.shuffle_active = shuf_active;
                }
                let _ = sess.exec_playback_cmd(
                    sess.cmds.set_volume,
                    Some(PlistValue::dict([(
                        "volume",
                        PlistValue::Real(cur_vol.clamp(0.0, 1.0)),
                    )])),
                );
                // Keep AMPLibraryAgent's internal shuffle strictly OFF: AM Light manages
                // shuffle deterministically in Rust so manual/library/mixed queues work
                // identically and mPreflightHandler never clobbers shuffle state.
                let _ = sess.exec_playback_cmd(
                    sess.cmds.set_shuffle_mode,
                    Some(PlistValue::dict([(
                        "shuffle",
                        PlistValue::String("off".to_string()),
                    )])),
                );
                sess.apply_desired_repeat_mode_if_needed();
                // Sync initial `pqiID` & `descriptor` right away so `GetLyrics`
                // and gapless queue tracking have the exact item descriptor immediately!
                let _ = sess.sync_queue_state();
                // Fast-path flush for synchronous `libraryParams` starts whose
                // primary item has already settled; async `storeParams` starts stay
                // deferred until their primary track settles past placeholders!
                sess.try_flush_all_pending_queues();
            }
            let _ = try_complete_audio_onset_from_meter();
            *last_queue_sync = Instant::now();
            let state = if let Ok(mut snap) = SHARED.write() {
                snap.active = true;
                if snap.resolved_epoch == 0 {
                    snap.resolved_epoch = cmd_ep;
                    // Keep `transition_from_pqi` & `pending_play_tracks` armed
                    // when switching away from an outgoing track whose `pqi` has
                    // not yet been replaced by an async `storeParams` load!
                    if snap.transition_from_pqi.is_none() {
                        snap.pending_play_tracks = false;
                    }
                }
                snap.recompute_current_stream_specs();
                snap.to_smtc_state()
            } else {
                SmtcState::default()
            };
            bump_state_seq();
            Ok(state)
        }
        Err(e) => {
            if let Some(sess) = session.as_mut() {
                sess.cancel_pending_queue_later();
                sess.cancel_pending_user_queue_next();
            }
            if let Ok(mut snap) = SHARED.write() {
                snap.status = "Stopped".to_string();
                snap.active = false;
                snap.desired_playing = false;
                snap.awaiting_audio_onset = false;
                snap.onset_playing_confirmed_at = None;
                snap.audio_onset_watch_epoch = 0;
                snap.scrubber_indeterminate = false;
                snap.pending_play_tracks = false;
                snap.transition_from_pqi = None;
                snap.settled_play_epoch = 0;
                snap.requested_library_item_id = None;
                snap.pending_expectation = None;
            }
            crate::audio_viz::clear_amp_agent_audio_onset_watch();
            bump_state_seq();
            Err(e.into_message())
        }
    }
}

pub(in crate::am_agent::win) unsafe fn execute_worker_queue_next(
    session: &mut Option<AgentSession>,
    last_queue_sync: &mut Instant,
    track: AgentTrackInput,
) -> Result<SmtcState, String> {
    let mut just_connected = false;
    if session.is_none() {
        *session = Some(AgentSession::connect()?);
        just_connected = true;
    }

    let (snap_active, snap_stopped, snap_empty_title, snap_queue_empty) = SHARED
        .read()
        .map(|s| {
            (
                s.active,
                s.status == "Stopped",
                s.title.trim().is_empty(),
                s.queue_tracks.is_empty(),
            )
        })
        .unwrap_or((false, true, true, true));

    let mut did_sync = false;
    let mut live_snapshot: Option<LiveQueueSnapshot> = None;
    let need_live_probe = just_connected
        || !snap_active
        || snap_stopped
        || snap_empty_title
        || snap_queue_empty;
    if need_live_probe {
        let mut sync_res = if let Some(sess) = session.as_mut() {
            sess.sync_queue_state_inner(true)
        } else {
            Err("播放服务未连接".to_string())
        };
        if sync_res.is_err() && !just_connected {
            *session = None;
            let mut fresh = AgentSession::connect()?;
            sync_res = fresh.sync_queue_state_inner(true);
            *session = Some(fresh);
        }
        live_snapshot = sync_res?;
        *last_queue_sync = Instant::now();
        did_sync = true;
    }

    let is_idle_after_probe = SHARED
        .read()
        .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
        .unwrap_or(true)
        && live_snapshot
            .as_ref()
            .and_then(|l| l.current.as_ref())
            .is_none();
    if is_idle_after_probe {
        return execute_worker_play_tracks(session, last_queue_sync, vec![track], 0);
    }

    let live_seed: Option<Vec<AgentTrackInput>> = if snap_queue_empty {
        live_snapshot.and_then(|live| {
            let snap_cur = SHARED
                .read()
                .ok()
                .and_then(|s| snapshot_current_track_fallback(&s));
            let cur = snap_cur.or(live.current);
            let mut seeded = Vec::with_capacity(live.up_next.len() + 1);
            if let Some(c) = cur {
                seeded.push(c);
            }
            seeded.extend(live.up_next);
            (!seeded.is_empty()).then_some(seeded)
        })
    } else {
        None
    };

    let (has_pending_later, has_pending_user, active_store_wait) = {
        let Some(sess) = session.as_mut() else {
            return Err("播放服务未连接".to_string());
        };
        // For uploaded iCloud library tracks (`i.*` without numeric catalog ID), eagerly resolve
        // `libraryItemID` and cache metadata so unsynced tracks fail fast without mutating the queue.
        if matches!(
            build_queue_next_segment(&track),
            PlannedPlaybackSegment::Library { .. }
        ) {
            let cid = track.id.trim();
            let resolved_map =
                sess.resolve_cloud_library_item_ids(&[(cid, track.kind.as_deref())]);
            let Some(lib_id) = resolved_map.get(cid) else {
                return Err(CLOUD_TRACK_UNSYNCED_ERROR.to_string());
            };
            cache_library_item_meta(&track, lib_id);
        }
        let has_later = sess.has_pending_queue_later();
        let has_user = sess.has_pending_user_queue_next();
        let store_wait = sess.check_in_flight_store_queue_wait(Instant::now());
        (has_later, has_user, store_wait)
    };

    let (is_settled, cmd_epoch) = SHARED
        .read()
        .map(|s| (s.is_playback_settled_for_queue_next(), s.cmd_epoch))
        .unwrap_or((false, 0));

    if !is_settled || has_pending_later || has_pending_user || active_store_wait.is_some() {
        if let Some(sess) = session.as_mut() {
            let now = Instant::now();
            match sess.pending_user_queue_next.as_mut() {
                Some(p) if p.cmd_epoch == cmd_epoch => {
                    p.enqueue(track.clone(), now);
                    if p.awaiting_store_run_since.is_none() {
                        p.awaiting_store_run_since = active_store_wait;
                    }
                }
                _ => {
                    let mut p = PendingUserQueueNext::new(cmd_epoch, track.clone(), now);
                    p.awaiting_store_run_since = active_store_wait;
                    sess.pending_user_queue_next = Some(p);
                }
            }
        }
    } else {
        if !did_sync {
            let sync_err = session
                .as_mut()
                .map(|sess| sess.sync_queue_state().is_err())
                .unwrap_or(true);
            if sync_err {
                *session = None;
                let mut fresh = AgentSession::connect()?;
                let fresh_live = fresh.sync_queue_state_inner(true)?;
                *last_queue_sync = Instant::now();
                let still_idle = SHARED
                    .read()
                    .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
                    .unwrap_or(true)
                    && fresh_live
                        .as_ref()
                        .and_then(|l| l.current.as_ref())
                        .is_none();
                *session = Some(fresh);
                if still_idle {
                    return execute_worker_play_tracks(
                        session,
                        last_queue_sync,
                        vec![track],
                        0,
                    );
                }
            } else {
                *last_queue_sync = Instant::now();
                let stopped_during_sync = SHARED
                    .read()
                    .map(|s| !s.active || s.status == "Stopped" || s.title.trim().is_empty())
                    .unwrap_or(true);
                if stopped_during_sync {
                    return execute_worker_play_tracks(
                        session,
                        last_queue_sync,
                        vec![track],
                        0,
                    );
                }
            }
        }
        let Some(sess) = session.as_mut() else {
            return Err("播放服务未连接".to_string());
        };
        let pre_up_next_len = sess.last_up_next_len;
        let (mode, _err_code) = sess.dispatch_user_queue_next(&track)?;
        if mode == "storeParams" {
            sess.in_flight_store_queue_wait = Some((Instant::now(), pre_up_next_len));
        } else {
            sess.last_up_next_len = sess.last_up_next_len.saturating_add(1);
        }
    }

    // Immediately insert into `SHARED.queue_tracks` (and `sess.last_queue`) right after the
    // currently playing track, populate caches, and bump `AGENT_STATE_SEQ` so the UI refreshes!
    let (
        state,
        snap_adam_id,
        snap_cloud_id,
        snap_req_id,
        snap_lib_id,
        snap_title,
        snap_artist,
        current_fallback,
    ) = {
        let cloud_lib_cache = session
            .as_ref()
            .map(|s| s.cloud_lib_id_cache.clone())
            .unwrap_or_default();
        if let Ok(mut snap) = SHARED.write() {
            let desc_ids =
                extract_track_identities_from_desc(snap.current_descriptor.as_ref());
            let cur_fallback = snapshot_current_track_fallback(&snap);
            let s_aid = snap.adam_id.clone().or(desc_ids.primary_id);
            let s_cid = desc_ids.cloud_universal_id;
            let s_rid = snap.requested_track_id.clone();
            let s_lid = desc_ids
                .library_item_id
                .or_else(|| snap.requested_library_item_id.clone());
            let s_title = snap.title.clone();
            let s_artist = snap.artist.clone();
            let (_idx, st) = apply_queue_next_to_shared_snapshot(
                &mut snap,
                track.clone(),
                &cloud_lib_cache,
                live_seed.clone(),
            );
            (
                st,
                s_aid,
                s_cid,
                s_rid,
                s_lid,
                s_title,
                s_artist,
                cur_fallback,
            )
        } else {
            (
                SmtcState::default(),
                None,
                None,
                None,
                None,
                String::new(),
                String::new(),
                None,
            )
        }
    };

    if let Some(sess) = session.as_mut() {
        sess.insert_track_into_last_queue(
            track,
            snap_adam_id.as_deref(),
            snap_cloud_id.as_deref(),
            snap_req_id.as_deref(),
            snap_lib_id.as_deref(),
            &snap_title,
            &snap_artist,
            current_fallback,
            live_seed,
        );
    }

    bump_state_seq();
    crate::audio_viz::wake_registered_ui_window();
    Ok(state)
}

unsafe fn seed_live_queue_for_repeat_one_if_empty(
    sess: &mut AgentSession,
    last_queue_backup: &mut Vec<AgentTrackInput>,
    shared_queue_backup: &mut Vec<AgentTrackInput>,
) {
    if !sess.last_queue.is_empty() || !shared_queue_backup.is_empty() {
        return;
    }
    if let Ok(Some(live)) = sess.sync_queue_state_inner(true) {
        let snap_cur = SHARED
            .read()
            .ok()
            .and_then(|s| snapshot_current_track_fallback(&s));
        let mut seeded = Vec::with_capacity(live.up_next.len() + 1);
        if let Some(c) = snap_cur.or(live.current) {
            seeded.push(c);
        }
        seeded.extend(live.up_next);
        if !seeded.is_empty() {
            sess.last_queue = seeded.clone();
            sess.last_queue_pos = 0;
            *last_queue_backup = seeded.clone();
            *shared_queue_backup = seeded.clone();
            if let Ok(mut snap) = SHARED.write() {
                if snap.queue_tracks.is_empty() {
                    snap.queue_tracks = seeded;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn execute_explicit_skip_start(
    sess: &mut AgentSession,
    window: &[AgentTrackInput],
    rel_selected: usize,
    cmd_ep: u64,
    onset_ep: u64,
    sent_cmd_id: u32,
    sent_params_summary: &str,
    prev_snap_backup: &mut Option<SharedSnapshot>,
) -> Result<PlistValue, String> {
    let target = window[rel_selected].clone();
    clear_optimistic_pause_atomic();
    if let Ok(mut snap) = SHARED.write() {
        *prev_snap_backup = Some(snap.clone());
        snap.transition_from_pqi = snap.transition_from_pqi.or(snap.pqi_id);
        snap.cmd_in_flight = true;
        snap.pending_play_tracks = true;
        snap.cmd_epoch = cmd_ep;
        snap.resolved_epoch = 0;
        snap.settled_play_epoch = 0;
        snap.desired_playing = true;
        snap.audio_onset_watch_epoch = onset_ep;
        snap.play_btn_shows_pause = false;
        snap.seeking_in_flight = 0;
        snap.optimistic_seek_target = None;
        snap.optimistic_pause_until = None;
        snap.post_resume_resync_until = None;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.requested_track_id = Some(target.id.clone());
        snap.requested_library_item_id = None;
        snap.adam_id = Some(target.effective_adam_id());
        snap.current_descriptor = None;
        snap.title = target.name.clone();
        snap.artist = target.artist_name.clone();
        snap.album = target.album_name.clone();
        snap.duration_sec = target.duration_sec;
        snap.artwork_url = target.artwork_url.clone();
        snap.audio_quality = format_audio_traits_badge(&target.audio_traits);
        snap.live_agent_sample_rate = None;
        snap.live_agent_bit_depth = None;
        snap.live_agent_format = None;
        snap.anchor_pos_sec = 0.0;
        snap.anchor_instant = None;
        snap.track_started_at = Some(Instant::now());
        snap.awaiting_audio_onset = true;
        snap.onset_playing_confirmed_at = None;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.pending_reload_seek = None;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: cmd_ep,
            command_id: sent_cmd_id,
            expected_adam_id: target.effective_adam_id(),
            expected_requested_id: target.id.clone(),
            expected_library_item_id: None,
            expected_title: target.name.clone(),
            expected_artist: target.artist_name.clone(),
            sent_params_summary: sent_params_summary.to_string(),
            sent_at: Instant::now(),
        });
        snap.recompute_current_stream_specs();
    }
    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
    sess.start_or_queue_tracks_window(window, rel_selected, "play", cmd_ep, |lib_id| {
        if let Ok(mut snap) = SHARED.write() {
            snap.requested_library_item_id = Some(lib_id.to_string());
            if let Some(PendingPlaybackExpectation::PlayTrack {
                cmd_epoch,
                expected_library_item_id,
                ..
            }) = snap.pending_expectation.as_mut()
            {
                if *cmd_epoch == cmd_ep {
                    *expected_library_item_id = Some(lib_id.to_string());
                }
            }
        }
    })
    .map(|started| started.response)
    .map_err(LibraryResolveError::into_message)
}

pub(in crate::am_agent::win) fn get_worker_sender_with_gen() -> Result<(u64, Sender<WorkerCmd>), String> {
    let mut guard = WORKER_TX.lock().unwrap_or_else(|poisoned| {
        report_worker_tx_poison_once("get_worker_sender");
        poisoned.into_inner()
    });
    if let Some((gen_id, tx)) = guard.as_ref() {
        return Ok((*gen_id, tx.clone()));
    }

    let worker_gen = WORKER_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let (tx, rx) = mpsc::channel::<WorkerCmd>();
    std::thread::Builder::new()
        .name("am-playback-service".to_string())
        .stack_size(512 * 1024)
        .spawn(move || unsafe {
            // LIFO drop order guarantees `session` unregisters delegates & releases COM proxy
            // before `_com_guard` calls `CoUninitialize`, and `_tx_reset_guard` clears
            // `WORKER_TX` even if the worker exits unexpectedly or panics.
            let _tx_reset_guard = WorkerTxResetGuard { worker_gen };
            let _com_guard = init_com_and_security();
            let mut session: Option<AgentSession> = None;
            let mut last_queue_sync = Instant::now();

            loop {
                let timeout = if session.is_some() {
                    let has_pending_queue_work = session
                        .as_ref()
                        .is_some_and(AgentSession::has_any_pending_queue_work);
                    let (awaiting, active_playing, has_pending_skip) = SHARED
                        .read()
                        .map(|s| {
                            (
                                s.awaiting_audio_onset && s.desired_playing,
                                s.active && s.status == "Playing",
                                matches!(
                                    s.pending_expectation,
                                    Some(PendingPlaybackExpectation::SkipTrack { .. })
                                ),
                            )
                        })
                        .unwrap_or((false, false, false));
                    if awaiting || has_pending_queue_work {
                        Duration::from_millis(50)
                    } else if has_pending_skip {
                        Duration::from_millis(250)
                    } else if active_playing {
                        Duration::from_millis(950)
                    } else {
                        Duration::from_secs(30)
                    }
                } else {
                    Duration::from_secs(30)
                };

                match rx.recv_timeout(timeout) {
                    Ok(WorkerCmd::EnsureConnected { reply }) => {
                        if session.is_none() {
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        let _ = reply.send(Ok(get_agent_status()));
                    }
                    Ok(WorkerCmd::PlayTracks {
                        tracks,
                        start_index,
                        reply,
                    }) => {
                        let res = execute_worker_play_tracks(
                            &mut session,
                            &mut last_queue_sync,
                            tracks,
                            start_index,
                        );
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::JumpQueueIndex { index, reply }) => {
                        let res = execute_worker_jump_queue_index(
                            &mut session,
                            &mut last_queue_sync,
                            index,
                        );
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::QueueNext { track, reply }) => {
                        let res = execute_worker_queue_next(
                            &mut session,
                            &mut last_queue_sync,
                            track,
                        );
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::GetPrefs { reply }) => {
                        if session.is_none() {
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        let res = if let Some(sess) = session.as_mut() {
                            sess.sync_prefs_from_agent()
                        } else {
                            Err("播放服务未连接".to_string())
                        };
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::SetPrefs { prefs, reply }) => {
                        if session.is_none() {
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        let res = if let Some(sess) = session.as_mut() {
                            sess.apply_prefs_to_agent(prefs)
                        } else {
                            Err("播放服务未连接".to_string())
                        };
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::DownloadQueueAction { pause, reply }) => {
                        if session.is_none() {
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        let cmd_id = if pause { 1005 } else { 1006 };
                        let res = if let Some(sess) = session.as_mut() {
                            sess.exec_subsystem_cmd(4, cmd_id, None).map(|_| ())
                        } else {
                            Err("播放服务未连接".to_string())
                        };
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::Control {
                        action,
                        value,
                        reply,
                    }) => {
                        if let Err(err) = validate_control_value(&action, value) {
                            let _ = reply.send(Err(err));
                            continue;
                        }
                        let (
                            prev_active,
                            prev_status,
                            prev_aid,
                            prev_cloud_id,
                            prev_req_id,
                            prev_lib_id,
                            prev_pqi,
                            prev_title,
                            prev_artist,
                            prev_pos,
                            mut last_queue_backup,
                            mut shared_queue_backup,
                            original_queue_backup,
                            shuffle_active_backup,
                        ) = {
                            let snap_ctx = SHARED
                                .read()
                                .ok()
                                .map(|s| {
                                    let desc_ids = extract_track_identities_from_desc(
                                        s.current_descriptor.as_ref(),
                                    );
                                    (
                                        s.active,
                                        s.status.clone(),
                                        s.adam_id.clone(),
                                        desc_ids.cloud_universal_id,
                                        s.requested_track_id.clone(),
                                        s.requested_library_item_id.clone(),
                                        s.pqi_id,
                                        s.title.clone(),
                                        s.artist.clone(),
                                        s.current_position_sec(),
                                        s.queue_tracks.clone(),
                                    )
                                })
                                .unwrap_or_else(|| {
                                    (
                                        false,
                                        "Stopped".to_string(),
                                        None,
                                        None,
                                        None,
                                        None,
                                        None,
                                        String::new(),
                                        String::new(),
                                        0.0,
                                        Vec::new(),
                                    )
                                });
                            let (q, orig_q, shuf_act) = session
                                .as_ref()
                                .map(|s| {
                                    (
                                        s.last_queue.clone(),
                                        s.original_queue.clone(),
                                        s.shuffle_active,
                                    )
                                })
                                .unwrap_or_default();
                            (
                                snap_ctx.0,
                                snap_ctx.1,
                                snap_ctx.2,
                                snap_ctx.3,
                                snap_ctx.4,
                                snap_ctx.5,
                                snap_ctx.6,
                                snap_ctx.7,
                                snap_ctx.8,
                                snap_ctx.9,
                                q,
                                snap_ctx.10,
                                orig_q,
                                shuf_act,
                            )
                        };

                        let has_any_queue =
                            !last_queue_backup.is_empty() || !shared_queue_backup.is_empty();
                        match decide_idle_control(
                            &action,
                            session.is_some(),
                            prev_active,
                            has_any_queue,
                        ) {
                            IdleControlDecision::NoOpReturnState => {
                                let _ = reply.send(Ok(get_playback_state()));
                                continue;
                            }
                            IdleControlDecision::UpdateLocalVolumeOnly => {
                                let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                if let Ok(mut snap) = SHARED.write() {
                                    snap.volume = vol;
                                }
                                bump_state_seq();
                                let _ = reply.send(Ok(get_playback_state()));
                                continue;
                            }
                            IdleControlDecision::Proceed => {}
                        }

                        let mut just_connected = false;
                        if session.is_none() {
                            match AgentSession::connect() {
                                Ok(mut s) => {
                                    s.last_queue = last_queue_backup.clone();
                                    s.original_queue = original_queue_backup.clone();
                                    s.shuffle_active = shuffle_active_backup;
                                    session = Some(s);
                                    just_connected = true;
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }

                        let mut effective_action = if action == "toggle" {
                            if just_connected || prev_status != "Playing" {
                                "play"
                            } else {
                                "pause"
                            }
                        } else {
                            action.as_str()
                        };

                        let was_paused_before_skip = prev_status != "Playing";
                        let mut used_start_or_queue_play = false;
                        let mut adopted_shared_queue_on_success: Option<Vec<AgentTrackInput>> = None;
                        let mut sent_cmd_name: &'static str = "Control";
                        let mut sent_cmd_id: u32 = 0;
                        let mut sent_params_summary = format!("action={effective_action}");
                        let mut prev_snap_backup: Option<SharedSnapshot> = None;
                        let mut reconnect_shuffle_runs: Option<(Vec<PlannedPlaybackSegment>, u64)> =
                            None;
                        let mut skip_arm_ctx: Option<(
                            u64,
                            u32,
                            String,
                            Option<u64>,
                            Option<String>,
                            String,
                            f64,
                            bool,
                            String,
                            String,
                        )> = None;

                        let mut res = if let Some(sess) = session.as_mut() {
                            match effective_action {
                                "play" => {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::PlayPause,
                                    );
                                    clear_optimistic_pause_atomic();
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.optimistic_pause_until = None;
                                    }
                                    if just_connected {
                                        sent_cmd_name = if sess.last_queue.is_empty()
                                            && shared_queue_backup.is_empty()
                                        {
                                            sent_cmd_id = sess.cmds.play;
                                            "Play"
                                        } else {
                                            sent_cmd_id = sess.cmds.start_or_queue_playback;
                                            "StartOrQueuePlayback"
                                        };
                                        sess.resume_queue_on_fresh_session(
                                            prev_aid.as_deref(),
                                            prev_req_id.as_deref(),
                                            prev_pos,
                                        )
                                    } else {
                                        sent_cmd_name = "Play";
                                        sent_cmd_id = sess.cmds.play;
                                        sess.exec_playback_cmd(sent_cmd_id, None)
                                    }
                                }
                                "pause" => {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::PlayPause,
                                    );
                                    let mut froze_now = false;
                                    if let Ok(mut snap) = SHARED.write() {
                                        if snap.active
                                            && (snap.status == "Playing"
                                                || !is_optimistic_pause_active_atomic())
                                        {
                                            let frozen = snap.current_position_sec();
                                            snap.anchor_pos_sec = frozen;
                                            snap.anchor_instant = None;
                                            snap.status = "Paused".to_string();
                                            snap.desired_playing = false;
                                            snap.play_btn_shows_pause = false;
                                            snap.post_resume_resync_until = None;
                                            arm_optimistic_pause_ms(OPTIMISTIC_PAUSE_WINDOW_MS);
                                            snap.optimistic_pause_until = Some(
                                                Instant::now()
                                                    + Duration::from_millis(
                                                        OPTIMISTIC_PAUSE_WINDOW_MS,
                                                    ),
                                            );
                                            froze_now = true;
                                        }
                                    }
                                    if froze_now {
                                        bump_state_seq();
                                    }
                                    sent_cmd_name = "Pause";
                                    sent_cmd_id = sess.cmds.pause;
                                    sess.exec_playback_cmd(sent_cmd_id, None)
                                }
                                "stop" => {
                                    clear_optimistic_pause_atomic();
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.optimistic_pause_until = None;
                                        snap.post_resume_resync_until = None;
                                    }
                                    sess.cancel_pending_queue_later();
                                    if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                        last_queue_backup = sess.last_queue.clone();
                                    }
                                    sess.applied_repeat_mode = None;
                                    sent_cmd_name = "Stop";
                                    sent_cmd_id = sess.cmds.stop;
                                    sess.exec_playback_cmd(sent_cmd_id, None)
                                }
                                "prev" => {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::SkipArm,
                                    );
                                    sess.cancel_pending_queue_later();
                                    if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                        last_queue_backup = sess.last_queue.clone();
                                        if let Ok(snap) = SHARED.read() {
                                            shared_queue_backup = snap.queue_tracks.clone();
                                        }
                                    }
                                    let repeat_mode = get_desired_repeat_mode();
                                    if repeat_mode == RepeatMode::One && prev_pos <= 3.0 {
                                        seed_live_queue_for_repeat_one_if_empty(
                                            sess,
                                            &mut last_queue_backup,
                                            &mut shared_queue_backup,
                                        );
                                    }
                                    let cmd_ep =
                                        PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
                                    let onset_ep =
                                        crate::audio_viz::reset_amp_agent_audio_onset();
                                    if let Some(live_pos) = resolve_current_pos_in_queue(
                                        &sess.last_queue,
                                        Some(sess.last_queue_pos),
                                        prev_aid.as_deref(),
                                        prev_cloud_id.as_deref(),
                                        prev_req_id.as_deref(),
                                        prev_lib_id.as_deref(),
                                        &prev_title,
                                        &prev_artist,
                                        &sess.cloud_lib_id_cache,
                                    ) {
                                        sess.last_queue_pos = live_pos;
                                    }
                                    match resolve_manual_prev_route(
                                        repeat_mode,
                                        prev_pos,
                                        sess.started_via_library_params,
                                        sess.loaded_queue_prefix_offset,
                                        sess.loaded_queue_initial_end_offset,
                                        &sess.last_queue,
                                        sess.last_queue_pos,
                                        &shared_queue_backup,
                                        prev_aid.as_deref(),
                                        prev_cloud_id.as_deref(),
                                        prev_req_id.as_deref(),
                                        prev_lib_id.as_deref(),
                                        &prev_title,
                                        &prev_artist,
                                        &sess.cloud_lib_id_cache,
                                    ) {
                                        ManualSkipRoute::ExplicitStart {
                                            window,
                                            rel_selected,
                                            reason,
                                            ..
                                        } => {
                                            used_start_or_queue_play = true;
                                            let target = &window[rel_selected];
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = sess.cmds.start_or_queue_playback;
                                            sent_params_summary = format!(
                                                "action={reason}, selectedTrackIndex=0, rel_selected={rel_selected}, req_id={}, adam_id={}, title='{}'",
                                                target.id,
                                                target.effective_adam_id(),
                                                target.name
                                            );
                                            execute_explicit_skip_start(
                                                sess,
                                                &window,
                                                rel_selected,
                                                cmd_ep,
                                                onset_ep,
                                                sent_cmd_id,
                                                &sent_params_summary,
                                                &mut prev_snap_backup,
                                            )
                                        }
                                        ManualSkipRoute::NativeSkip => {
                                            sent_cmd_name = "SkipPrevious";
                                            sent_cmd_id = sess.cmds.skip_previous;
                                            let is_prev_restart = prev_pos > 3.0;
                                            let active_q = if !sess.last_queue.is_empty() {
                                                &sess.last_queue
                                            } else {
                                                &shared_queue_backup
                                            };
                                            let adj = find_adjacent_queue_track(
                                                active_q,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                "prev",
                                            );
                                            let (has_adj, exp_next_title, exp_next_aid) = match adj
                                            {
                                                Some((t, a)) => (true, t, a),
                                                None => (false, String::new(), String::new()),
                                            };
                                            sent_params_summary = format!(
                                                "action=prev, from_pos={prev_pos:.1}s, has_adjacent={has_adj}"
                                            );
                                            skip_arm_ctx = Some((
                                                cmd_ep,
                                                sent_cmd_id,
                                                "prev".to_string(),
                                                prev_pqi,
                                                prev_aid.clone(),
                                                prev_title.clone(),
                                                prev_pos,
                                                has_adj,
                                                exp_next_title,
                                                exp_next_aid,
                                            ));
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                // When restarting the current track (`prev_pos > 3.0s`),
                                                // `pqi_id` stays the SAME — never arm `transition_from_pqi`
                                                // or callbacks for the restarted track get dropped for 2.2s!
                                                snap.transition_from_pqi = if is_prev_restart {
                                                    None
                                                } else {
                                                    snap.pqi_id
                                                };
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = false;
                                                snap.pending_expectation = None;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = if is_prev_restart {
                                                    Some((
                                                        0.0,
                                                        Instant::now()
                                                            + Duration::from_millis(1200),
                                                    ))
                                                } else {
                                                    None
                                                };
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.status = "Paused".to_string();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.grace_until =
                                                Instant::now() + Duration::from_secs(5);
                                            sess.exec_playback_cmd(sent_cmd_id, None)
                                        }
                                    }
                                }
                                "next" => {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::SkipArm,
                                    );
                                    let repeat_mode = get_desired_repeat_mode();
                                    if repeat_mode == RepeatMode::One {
                                        seed_live_queue_for_repeat_one_if_empty(
                                            sess,
                                            &mut last_queue_backup,
                                            &mut shared_queue_backup,
                                        );
                                    }
                                    let route = if repeat_mode == RepeatMode::One {
                                        let has_pending_user_qn =
                                            sess.has_pending_user_queue_next();
                                        let pre_rollback_shared_queue =
                                            shared_queue_backup.clone();
                                        let planned = resolve_manual_next_route(
                                            RepeatMode::One,
                                            sess.pending_queue_later.as_ref(),
                                            has_pending_user_qn,
                                            &sess.last_queue,
                                            sess.last_queue_pos,
                                            &shared_queue_backup,
                                            prev_aid.as_deref(),
                                            prev_cloud_id.as_deref(),
                                            prev_req_id.as_deref(),
                                            prev_lib_id.as_deref(),
                                            &prev_title,
                                            &prev_artist,
                                            &sess.cloud_lib_id_cache,
                                        );
                                        let rolled_back_qn =
                                            sess.cancel_pending_user_queue_next_with_rollback();
                                        if rolled_back_qn > 0 {
                                            last_queue_backup = sess.last_queue.clone();
                                            if let Ok(snap) = SHARED.read() {
                                                shared_queue_backup = snap.queue_tracks.clone();
                                            }
                                            if matches!(
                                                planned,
                                                ManualSkipRoute::ExplicitStart {
                                                    adopt_pending_user_queue_next: true,
                                                    ..
                                                }
                                            ) {
                                                adopted_shared_queue_on_success =
                                                    Some(pre_rollback_shared_queue);
                                            }
                                        }
                                        planned
                                    } else {
                                        if sess.cancel_pending_user_queue_next_with_rollback() > 0 {
                                            last_queue_backup = sess.last_queue.clone();
                                            if let Ok(snap) = SHARED.read() {
                                                shared_queue_backup = snap.queue_tracks.clone();
                                            }
                                        }
                                        let synthetic_pending_replace = if sess
                                            .pending_queue_later
                                            .is_none()
                                        {
                                            sess.pending_upcoming_queue_replace
                                                .as_ref()
                                                .and_then(|p| {
                                                    PendingQueueLater::new_for_live_replace(
                                                        p.cmd_epoch,
                                                        p.runs.clone(),
                                                        false,
                                                        p.armed_at,
                                                    )
                                                })
                                        } else {
                                            None
                                        };
                                        resolve_manual_next_route(
                                            repeat_mode,
                                            sess.pending_queue_later
                                                .as_ref()
                                                .or(synthetic_pending_replace.as_ref()),
                                            false,
                                            &sess.last_queue,
                                            sess.last_queue_pos,
                                            &shared_queue_backup,
                                            prev_aid.as_deref(),
                                            prev_cloud_id.as_deref(),
                                            prev_req_id.as_deref(),
                                            prev_lib_id.as_deref(),
                                            &prev_title,
                                            &prev_artist,
                                            &sess.cloud_lib_id_cache,
                                        )
                                    };
                                    let cmd_ep =
                                        PLAY_CMD_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
                                    let onset_ep =
                                        crate::audio_viz::reset_amp_agent_audio_onset();
                                    match route {
                                        ManualSkipRoute::ExplicitStart {
                                            window,
                                            rel_selected,
                                            reason,
                                            ..
                                        } => {
                                            used_start_or_queue_play = true;
                                            let target = &window[rel_selected];
                                            sent_cmd_name = "StartOrQueuePlayback";
                                            sent_cmd_id = sess.cmds.start_or_queue_playback;
                                            sent_params_summary = format!(
                                                "action={reason}, selectedTrackIndex=0, rel_selected={rel_selected}, req_id={}, adam_id={}, title='{}'",
                                                target.id,
                                                target.effective_adam_id(),
                                                target.name
                                            );
                                            execute_explicit_skip_start(
                                                sess,
                                                &window,
                                                rel_selected,
                                                cmd_ep,
                                                onset_ep,
                                                sent_cmd_id,
                                                &sent_params_summary,
                                                &mut prev_snap_backup,
                                            )
                                        }
                                        ManualSkipRoute::NativeSkip => {
                                            sess.cancel_pending_queue_later();
                                            sent_cmd_name = "SkipNext";
                                            sent_cmd_id = sess.cmds.skip_next;
                                            let active_q = if !sess.last_queue.is_empty() {
                                                &sess.last_queue
                                            } else {
                                                &shared_queue_backup
                                            };
                                            let adj = find_adjacent_queue_track(
                                                active_q,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                "next",
                                            );
                                            let (has_adj, exp_next_title, exp_next_aid) = match adj
                                            {
                                                Some((t, a)) => (true, t, a),
                                                None => (false, String::new(), String::new()),
                                            };
                                            sent_params_summary = format!(
                                                "action=next, from_pos={prev_pos:.1}s, has_adjacent={has_adj}"
                                            );
                                            skip_arm_ctx = Some((
                                                cmd_ep,
                                                sent_cmd_id,
                                                "next".to_string(),
                                                prev_pqi,
                                                prev_aid.clone(),
                                                prev_title.clone(),
                                                prev_pos,
                                                has_adj,
                                                exp_next_title,
                                                exp_next_aid,
                                            ));
                                            clear_optimistic_pause_atomic();
                                            if let Ok(mut snap) = SHARED.write() {
                                                snap.transition_from_pqi = snap.pqi_id;
                                                snap.cmd_in_flight = true;
                                                snap.pending_play_tracks = false;
                                                snap.pending_expectation = None;
                                                snap.cmd_epoch = cmd_ep;
                                                snap.resolved_epoch = 0;
                                                snap.settled_play_epoch = 0;
                                                snap.desired_playing = true;
                                                snap.audio_onset_watch_epoch = onset_ep;
                                                snap.play_btn_shows_pause = false;
                                                snap.seeking_in_flight = 0;
                                                snap.optimistic_seek_target = None;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = None;
                                                snap.anchor_pos_sec = 0.0;
                                                snap.anchor_instant = None;
                                                snap.track_started_at = Some(Instant::now());
                                                snap.awaiting_audio_onset = true;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = true;
                                                snap.can_be_positioned = false;
                                                snap.status = "Paused".to_string();
                                            }
                                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                            sess.grace_until =
                                                Instant::now() + Duration::from_secs(5);
                                            sess.exec_playback_cmd(sent_cmd_id, None)
                                        }
                                    }
                                }
                                "seek" => {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::SeekBegin,
                                    );
                                    let sec = value.unwrap_or(0.0).max(0.0);
                                    sent_params_summary = format!("currentTime={sec:.2}");
                                    clear_optimistic_pause_atomic();
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.seeking_in_flight =
                                            snap.seeking_in_flight.saturating_add(1);
                                        snap.anchor_pos_sec = sec;
                                        snap.anchor_instant = None;
                                        snap.optimistic_pause_until = None;
                                        snap.post_resume_resync_until = None;
                                        snap.optimistic_seek_target = Some((
                                            sec,
                                            Instant::now() + Duration::from_millis(2400),
                                        ));
                                    }
                                    let needs_wait = !SHARED
                                        .read()
                                        .map(|s| s.can_be_positioned)
                                        .unwrap_or(true)
                                        && Instant::now() < sess.grace_until;
                                    if needs_wait {
                                        sess.wait_until_player_seekable(2_400);
                                    }
                                    let seek_params = PlistValue::dict([(
                                        "currentTime",
                                        PlistValue::Real(sec),
                                    )]);
                                    let confirm_id = sess.cmds.set_position_with_confirmation;
                                    let r_confirm = sess.exec_playback_cmd(
                                        confirm_id,
                                        Some(seek_params.clone()),
                                    );
                                    match r_confirm {
                                        Ok(ref p)
                                            if p.get("err")
                                                .and_then(PlistValue::as_i64)
                                                .unwrap_or(0)
                                                == 0 =>
                                        {
                                            sent_cmd_name = "SetPositionWithConfirmation";
                                            sent_cmd_id = confirm_id;
                                            r_confirm
                                        }
                                        _ => {
                                            sent_cmd_name = "SetPosition";
                                            sent_cmd_id = sess.cmds.set_position;
                                            sess.exec_playback_cmd(sent_cmd_id, Some(seek_params))
                                        }
                                    }
                                }
                                "volume" => {
                                    let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                    sent_cmd_name = "SetVolume";
                                    sent_cmd_id = sess.cmds.set_volume;
                                    sent_params_summary = format!("volume={vol:.3}");
                                    sess.exec_playback_cmd(
                                        sent_cmd_id,
                                        Some(PlistValue::dict([(
                                            "volume",
                                            PlistValue::Real(vol),
                                        )])),
                                    )
                                }
                                "shuffle" => {
                                    let on = value.unwrap_or(0.0) >= 0.5;
                                    DESIRED_SHUFFLE.store(on, Ordering::Release);
                                    sent_cmd_name = "HotSwitchShuffle";
                                    sent_cmd_id = sess.cmds.clear_play_queue_section;
                                    sent_params_summary =
                                        format!("shuffle={}", if on { "on" } else { "off" });

                                    let mut full_queue = if !shared_queue_backup.is_empty() {
                                        shared_queue_backup.clone()
                                    } else if !sess.last_queue.is_empty() {
                                        sess.last_queue.clone()
                                    } else if let Ok(Some(live)) =
                                        sess.sync_queue_state_inner(true)
                                    {
                                        let mut seeded = Vec::with_capacity(live.up_next.len() + 1);
                                        if let Some(c) = live.current {
                                            seeded.push(c);
                                        }
                                        seeded.extend(live.up_next);
                                        seeded
                                    } else {
                                        Vec::new()
                                    };
                                    let cur_pos = resolve_current_pos_in_queue(
                                        &full_queue,
                                        (full_queue.len() == sess.last_queue.len())
                                            .then_some(sess.last_queue_pos),
                                        prev_aid.as_deref(),
                                        prev_cloud_id.as_deref(),
                                        prev_req_id.as_deref(),
                                        prev_lib_id.as_deref(),
                                        &prev_title,
                                        &prev_artist,
                                        &sess.cloud_lib_id_cache,
                                    )
                                    .unwrap_or(0);
                                    let seed = (std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_nanos()
                                        as u64)
                                        ^ (PLAY_CMD_EPOCH
                                            .load(Ordering::Acquire)
                                            .wrapping_mul(0x9E37_79B9_7F4A_7C15));
                                    let transition = apply_live_shuffle_toggle(
                                        on,
                                        &mut sess.shuffle_active,
                                        &mut full_queue,
                                        &mut sess.original_queue,
                                        cur_pos,
                                        seed,
                                        get_desired_repeat_mode(),
                                    );
                                    if transition.changed {
                                        sess.cancel_pending_queue_later();
                                        sess.cancel_pending_user_queue_next();
                                        sess.last_queue = transition.window;
                                        sess.last_queue_pos = transition.rel_pos;
                                        sess.loaded_queue_prefix_offset =
                                            transition.loaded_prefix_offset;
                                        sess.loaded_queue_initial_end_offset =
                                            transition.loaded_initial_end_offset;
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.queue_tracks = full_queue;
                                        }
                                        let (cur_epoch, is_settled, is_active) = SHARED
                                            .read()
                                            .map(|s| {
                                                (
                                                    s.cmd_epoch,
                                                    s.is_playback_settled_for_queue_next(),
                                                    s.active && s.status != "Stopped",
                                                )
                                            })
                                            .unwrap_or((0, false, false));
                                        if !is_active {
                                            Ok(PlistValue::Null)
                                        } else if !is_settled {
                                            sess.pending_upcoming_queue_replace =
                                                Some(PendingUpcomingQueueReplace {
                                                    cmd_epoch: cur_epoch,
                                                    runs: transition.upcoming_runs,
                                                    armed_at: Instant::now(),
                                                });
                                            Ok(PlistValue::Null)
                                        } else {
                                            reconnect_shuffle_runs = Some((
                                                transition.upcoming_runs.clone(),
                                                cur_epoch,
                                            ));
                                            sess.replace_upcoming_queue_in_agent(
                                                transition.upcoming_runs,
                                                cur_epoch,
                                            )
                                            .map(|()| PlistValue::Null)
                                        }
                                    } else {
                                        Ok(PlistValue::Null)
                                    }
                                }
                                "repeat" => {
                                    let mode = RepeatMode::from_u8(
                                        value.unwrap_or(0.0).round().clamp(0.0, 2.0) as u8,
                                    );
                                    DESIRED_REPEAT_MODE.store(mode.to_u8(), Ordering::Release);
                                    sent_cmd_name = "SetRepeatMode";
                                    sent_cmd_id = sess.cmds.set_repeat_mode;
                                    sent_params_summary = format!("repeat={}", mode.amp_str());
                                    sess.exec_playback_cmd(
                                        sent_cmd_id,
                                        Some(PlistValue::dict([(
                                            "repeat",
                                            PlistValue::String(mode.amp_str().to_string()),
                                        )])),
                                    )
                                }
                                other => Err(format!("未知播放控制动作: {other}")),
                            }
                        } else {
                            Err("播放服务尚未启动".to_string())
                        };

                        // Seamless auto-reconnect once if AMPLibraryAgent died/restarted externally
                        let mut reconnected_fresh = just_connected;
                        if res.is_err()
                            && !res.as_ref().is_err_and(|e| e == CLOUD_TRACK_UNSYNCED_ERROR)
                            && !just_connected
                            && matches!(
                                effective_action,
                                "play"
                                    | "pause"
                                    | "stop"
                                    | "prev"
                                    | "next"
                                    | "seek"
                                    | "volume"
                                    | "shuffle"
                                    | "repeat"
                            )
                        {
                            // Preserve any in-memory shuffle/queue state already updated on the
                            // outgoing session before dropping its stale COM proxy cleanly.
                            let reconnect_state = session.as_ref().map(|s| {
                                (
                                    s.last_queue.clone(),
                                    s.original_queue.clone(),
                                    s.shuffle_active,
                                    s.last_queue_pos,
                                    s.loaded_queue_prefix_offset,
                                    s.loaded_queue_initial_end_offset,
                                )
                            });
                            // Drop old `AgentSession` cleanly via `Drop` (unregisters delegates,
                            // clears `ACTIVE_LIB_LOCK`, and releases COM proxy).
                            session = None;
                            if let Ok(mut fresh) = AgentSession::connect() {
                                if let Some((
                                    lq,
                                    oq,
                                    shuf_act,
                                    lq_pos,
                                    prefix_off,
                                    end_off,
                                )) = reconnect_state
                                {
                                    fresh.last_queue = lq;
                                    fresh.original_queue = oq;
                                    fresh.shuffle_active = shuf_act;
                                    fresh.last_queue_pos = lq_pos;
                                    fresh.loaded_queue_prefix_offset = prefix_off;
                                    fresh.loaded_queue_initial_end_offset = end_off;
                                } else {
                                    fresh.last_queue = last_queue_backup;
                                    fresh.original_queue = original_queue_backup;
                                    fresh.shuffle_active = shuffle_active_backup;
                                }
                                reconnected_fresh = true;
                                if action == "toggle" {
                                    effective_action = "play";
                                }
                                res = match effective_action {
                                    "play" | "next" | "prev" => {
                                        sent_cmd_name = "StartOrQueuePlayback";
                                        sent_cmd_id = fresh.cmds.start_or_queue_playback;
                                        let reconnect_q = if !fresh.last_queue.is_empty() {
                                            &fresh.last_queue
                                        } else {
                                            &shared_queue_backup
                                        };
                                        let (target_aid, target_req_id, target_pos) =
                                            resolve_reconnect_target_for_action(
                                                reconnect_q,
                                                effective_action,
                                                prev_aid.as_deref(),
                                                prev_req_id.as_deref(),
                                                prev_lib_id.as_deref(),
                                                prev_pos,
                                                &fresh.cloud_lib_id_cache,
                                            );
                                        fresh.resume_queue_on_fresh_session(
                                            target_aid.as_deref(),
                                            target_req_id.as_deref(),
                                            target_pos,
                                        )
                                    }
                                    "pause" | "stop" => Ok(PlistValue::Null),
                                    "seek" => {
                                        sent_cmd_name = "StartOrQueuePlayback";
                                        sent_cmd_id = fresh.cmds.start_or_queue_playback;
                                        fresh.resume_queue_on_fresh_session(
                                            prev_aid.as_deref(),
                                            prev_req_id.as_deref(),
                                            value.unwrap_or(0.0).max(0.0),
                                        )
                                    }
                                    "volume" => {
                                        let vol = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                        sent_cmd_name = "SetVolume";
                                        sent_cmd_id = fresh.cmds.set_volume;
                                        fresh.exec_playback_cmd(
                                            sent_cmd_id,
                                            Some(PlistValue::dict([(
                                                "volume",
                                                PlistValue::Real(vol),
                                            )])),
                                        )
                                    }
                                    "shuffle" => {
                                        if let Some((runs, ep)) = reconnect_shuffle_runs.take() {
                                            sent_cmd_name = "HotSwitchShuffle";
                                            sent_cmd_id = fresh.cmds.clear_play_queue_section;
                                            fresh
                                                .replace_upcoming_queue_in_agent(runs, ep)
                                                .map(|()| PlistValue::Null)
                                        } else {
                                            sent_cmd_name = "SetShuffleMode";
                                            sent_cmd_id = fresh.cmds.set_shuffle_mode;
                                            fresh.exec_playback_cmd(
                                                sent_cmd_id,
                                                Some(PlistValue::dict([(
                                                    "shuffle",
                                                    PlistValue::String("off".to_string()),
                                                )])),
                                            )
                                        }
                                    }
                                    "repeat" => {
                                        let mode = RepeatMode::from_u8(
                                            value.unwrap_or(0.0).round().clamp(0.0, 2.0) as u8,
                                        );
                                        sent_cmd_name = "SetRepeatMode";
                                        sent_cmd_id = fresh.cmds.set_repeat_mode;
                                        fresh.exec_playback_cmd(
                                            sent_cmd_id,
                                            Some(PlistValue::dict([(
                                                "repeat",
                                                PlistValue::String(mode.amp_str().to_string()),
                                            )])),
                                        )
                                    }
                                    _ => Err("未知播放控制动作".to_string()),
                                };
                                session = Some(fresh);
                            }
                        }

                        if effective_action == "seek" {
                            crate::am_exclusive::notify_transport(
                                crate::am_exclusive::ExclusiveTransportEvent::SeekCommit,
                            );
                        }
                        if matches!(effective_action, "next" | "prev") {
                            if let Ok(mut snap) = SHARED.write() {
                                snap.cmd_in_flight = false;
                            }
                        }

                        match res {
                            Ok(resp) => {
                                let err_code =
                                    resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                                if err_code != 0 {
                                    if effective_action == "repeat" {
                                        if let Some(sess) = session.as_mut() {
                                            sess.applied_repeat_mode = None;
                                        }
                                    }
                                    let (exp_title, exp_aid) = skip_arm_ctx
                                        .as_ref()
                                        .map(|c| (c.8.clone(), c.9.clone()))
                                        .unwrap_or_else(|| {
                                            (
                                                prev_title.clone(),
                                                prev_aid.clone().unwrap_or_default(),
                                            )
                                        });
                                    let err_rec = if let Ok(mut snap) = SHARED.write() {
                                        if effective_action == "seek" {
                                            snap.seeking_in_flight =
                                                snap.seeking_in_flight.saturating_sub(1);
                                        }
                                        if effective_action == "pause" {
                                            clear_optimistic_pause_atomic();
                                            snap.optimistic_pause_until = None;
                                        }
                                        if matches!(effective_action, "next" | "prev") {
                                            if let Some(saved) = prev_snap_backup.take() {
                                                snap.restore_from_prev_backup(saved);
                                            } else {
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = false;
                                                snap.cmd_in_flight = false;
                                                snap.pending_play_tracks = false;
                                                snap.transition_from_pqi = None;
                                                snap.pending_expectation = None;
                                            }
                                        }
                                        Some(snap.record_command_error_mismatch(
                                            sent_cmd_name,
                                            sent_cmd_id,
                                            err_code,
                                            exp_title,
                                            exp_aid,
                                            sent_params_summary,
                                        ))
                                    } else {
                                        None
                                    };
                                    if let Some(rec) = err_rec {
                                        log_playback_mismatch(&rec);
                                    }
                                    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                    crate::audio_viz::wake_registered_ui_window();
                                    let _ = reply.send(Err(format!(
                                        "AMPLibraryAgent 执行 {sent_cmd_name} ({sent_cmd_id}) 失败 (err={err_code})"
                                    )));
                                    continue;
                                }

                                if let Ok(mut snap) = SHARED.write() {
                                    match effective_action {
                                        "play" => {
                                            let has_playable_context = prev_active
                                                || has_any_queue
                                                || snap.active
                                                || !snap.title.trim().is_empty()
                                                || snap.pqi_id.is_some();
                                            if has_playable_context {
                                                let already_advancing = snap.status == "Playing"
                                                    && snap.anchor_instant.is_some();
                                                clear_optimistic_pause_atomic();
                                                snap.desired_playing = true;
                                                snap.play_btn_shows_pause = true;
                                                snap.status = "Playing".to_string();
                                                snap.active = true;
                                                snap.optimistic_pause_until = None;
                                                snap.post_resume_resync_until = Some(
                                                    Instant::now() + POST_RESUME_RESYNC_WINDOW,
                                                );
                                                if reconnected_fresh
                                                    || snap.anchor_pos_sec
                                                        > AUDIO_ONSET_MIN_ADVANCE_SEC
                                                    || (!snap.awaiting_audio_onset
                                                        && snap.can_be_positioned)
                                                {
                                                    snap.awaiting_audio_onset = false;
                                                    snap.onset_playing_confirmed_at = None;
                                                    snap.scrubber_indeterminate = false;
                                                    if snap.resolved_epoch == 0 {
                                                        snap.resolved_epoch = snap
                                                            .cmd_epoch
                                                            .max(PLAY_CMD_EPOCH.load(Ordering::Acquire))
                                                            .max(1);
                                                    }
                                                }
                                                // Do NOT start wall-clock `anchor_instant` prematurely
                                                // on Resume before `AMPLibraryAgent` confirms `Playing`:
                                                // keep `anchor_instant` frozen (`None`) unless already
                                                // confirmed advancing or fresh-reconnected, and snap
                                                // with zero deadband on the first `Playing` callback!
                                                if !already_advancing
                                                    && reconnected_fresh
                                                    && snap.anchor_instant.is_none()
                                                    && !snap.awaiting_audio_onset
                                                    && !snap.scrubber_indeterminate
                                                    && snap.seeking_in_flight == 0
                                                {
                                                    snap.anchor_instant = Some(Instant::now());
                                                }
                                            }
                                        }
                                        "pause" => {
                                            let cur = snap.current_position_sec();
                                            snap.desired_playing = false;
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.audio_onset_watch_epoch = 0;
                                            snap.anchor_pos_sec = cur;
                                            snap.anchor_instant = None;
                                            snap.play_btn_shows_pause = false;
                                            snap.status = "Paused".to_string();
                                            snap.post_resume_resync_until = None;
                                            if is_optimistic_pause_active_atomic()
                                                || snap.optimistic_pause_until.is_some()
                                            {
                                                arm_optimistic_pause_ms(
                                                    OPTIMISTIC_PAUSE_WINDOW_MS,
                                                );
                                                snap.optimistic_pause_until = Some(
                                                    Instant::now()
                                                        + Duration::from_millis(
                                                            OPTIMISTIC_PAUSE_WINDOW_MS,
                                                        ),
                                                );
                                            }
                                            crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                        }
                                        "stop" => {
                                            clear_optimistic_pause_atomic();
                                            snap.active = false;
                                            snap.desired_playing = false;
                                            snap.status = "Stopped".to_string();
                                            snap.anchor_pos_sec = 0.0;
                                            snap.anchor_instant = None;
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.audio_onset_watch_epoch = 0;
                                            snap.scrubber_indeterminate = false;
                                            snap.play_btn_shows_pause = false;
                                            snap.seeking_in_flight = 0;
                                            snap.optimistic_pause_until = None;
                                            snap.post_resume_resync_until = None;
                                            snap.settled_play_epoch = 0;
                                            snap.stream_specs = None;
                                            snap.pending_expectation = None;
                                            crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                        }
                                        "seek" => {
                                            let sec = value.unwrap_or(0.0).max(0.0);
                                            clear_optimistic_pause_atomic();
                                            snap.seeking_in_flight =
                                                snap.seeking_in_flight.saturating_sub(1);
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.scrubber_indeterminate = false;
                                            snap.optimistic_pause_until = None;
                                            snap.post_resume_resync_until = None;
                                            if snap.seeking_in_flight == 0 {
                                                snap.optimistic_seek_target = None;
                                                if snap.anchor_instant.is_none()
                                                    || (snap.current_position_sec() - sec).abs()
                                                        > 0.30
                                                {
                                                    snap.anchor_pos_sec = sec;
                                                    snap.anchor_instant =
                                                        (snap.status == "Playing")
                                                            .then(Instant::now);
                                                }
                                            }
                                        }
                                        "volume" => {
                                            snap.volume = value.unwrap_or(0.75).clamp(0.0, 1.0);
                                        }
                                        "next" | "prev" => {
                                            if reconnected_fresh {
                                                snap.desired_playing = true;
                                                snap.play_btn_shows_pause = true;
                                                snap.awaiting_audio_onset = false;
                                                snap.onset_playing_confirmed_at = None;
                                                snap.scrubber_indeterminate = false;
                                                snap.status = "Playing".to_string();
                                                snap.anchor_instant = Some(Instant::now());
                                                snap.pending_expectation = None;
                                            } else {
                                                if let Some(adopted_q) =
                                                    adopted_shared_queue_on_success.take()
                                                {
                                                    snap.queue_tracks = adopted_q;
                                                }
                                                if let Some((
                                                    cmd_ep,
                                                    cmd_id,
                                                    skip_act,
                                                    from_pqi,
                                                    from_aid,
                                                    from_t,
                                                    from_p,
                                                    has_adj,
                                                    exp_next_t,
                                                    exp_next_a,
                                                )) = skip_arm_ctx.take()
                                                {
                                                    let still_same_track = (from_pqi.is_none()
                                                        || snap.pqi_id == from_pqi)
                                                        && (from_aid.is_none()
                                                            || snap.adam_id == from_aid);
                                                    if still_same_track
                                                        && snap.cmd_epoch == cmd_ep
                                                    {
                                                        snap.pending_expectation = Some(
                                                            PendingPlaybackExpectation::SkipTrack {
                                                                cmd_epoch: cmd_ep,
                                                                action: skip_act,
                                                                command_id: cmd_id,
                                                                from_pqi,
                                                                from_adam_id: from_aid,
                                                                from_title: from_t,
                                                                from_pos_sec: from_p,
                                                                has_adjacent_track: has_adj,
                                                                expected_next_title: exp_next_t,
                                                                expected_next_adam_id: exp_next_a,
                                                                saw_backend_restart_pos: false,
                                                                sent_at: Instant::now(),
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                if matches!(effective_action, "next" | "prev") {
                                    crate::am_exclusive::notify_transport(
                                        crate::am_exclusive::ExclusiveTransportEvent::Skip,
                                    );
                                }
                                if effective_action == "repeat" {
                                    if let Some(sess) = session.as_mut() {
                                        sess.applied_repeat_mode = Some(RepeatMode::from_u8(
                                            value.unwrap_or(0.0).round().clamp(0.0, 2.0) as u8,
                                        ));
                                    }
                                } else if effective_action == "shuffle" {
                                    last_queue_sync = Instant::now();
                                } else if matches!(effective_action, "next" | "prev")
                                    || (reconnected_fresh
                                        && matches!(effective_action, "play" | "seek"))
                                {
                                    if let Some(sess) = session.as_mut() {
                                        if used_start_or_queue_play {
                                            sess.apply_desired_repeat_mode_if_needed();
                                        }
                                        std::thread::sleep(Duration::from_millis(140));
                                        let _ = sess.sync_queue_state();
                                        if matches!(effective_action, "next" | "prev") {
                                            let (
                                                settled_active,
                                                settled_status,
                                                settled_play_btn,
                                                settled_awaiting,
                                            ) = SHARED
                                                .read()
                                                .map(|s| {
                                                    (
                                                        s.active,
                                                        s.status.clone(),
                                                        s.play_btn_shows_pause,
                                                        s.awaiting_audio_onset,
                                                    )
                                                })
                                                .unwrap_or((false, String::new(), false, false));
                                            if should_send_play_after_skip(
                                                was_paused_before_skip,
                                                used_start_or_queue_play,
                                                reconnected_fresh,
                                                is_optimistic_pause_active_atomic(),
                                                settled_active,
                                                &settled_status,
                                                settled_play_btn,
                                                settled_awaiting,
                                            ) {
                                                let _ = sess.exec_playback_cmd(
                                                    sess.cmds.play,
                                                    None,
                                                );
                                                if let Ok(mut snap) = SHARED.write() {
                                                    snap.desired_playing = true;
                                                    snap.post_resume_resync_until = Some(
                                                        Instant::now()
                                                            + POST_RESUME_RESYNC_WINDOW,
                                                    );
                                                }
                                            }
                                        }
                                        sess.try_flush_all_pending_queues();
                                        last_queue_sync = Instant::now();
                                    }
                                    if reconnected_fresh
                                        && matches!(effective_action, "play" | "next" | "prev")
                                    {
                                        if let Ok(mut snap) = SHARED.write() {
                                            snap.desired_playing = true;
                                            snap.play_btn_shows_pause = true;
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.scrubber_indeterminate = false;
                                            snap.status = "Playing".to_string();
                                            if snap.anchor_instant.is_none() {
                                                snap.anchor_instant = Some(Instant::now());
                                            }
                                        }
                                    }
                                }
                                let _ = try_complete_audio_onset_from_meter();
                                AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                if matches!(effective_action, "shuffle" | "repeat") {
                                    crate::audio_viz::wake_registered_ui_window();
                                }
                                let _ = reply.send(Ok(get_playback_state()));
                            }
                            Err(e) => {
                                if effective_action == "repeat" {
                                    if let Some(sess) = session.as_mut() {
                                        sess.applied_repeat_mode = None;
                                    }
                                } else if effective_action == "seek" {
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.seeking_in_flight =
                                            snap.seeking_in_flight.saturating_sub(1);
                                        if snap.seeking_in_flight == 0
                                            && snap.status == "Playing"
                                            && !snap.awaiting_audio_onset
                                            && !snap.scrubber_indeterminate
                                            && snap.anchor_instant.is_none()
                                        {
                                            snap.anchor_instant = Some(Instant::now());
                                        }
                                    }
                                } else if effective_action == "pause" {
                                    clear_optimistic_pause_atomic();
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.optimistic_pause_until = None;
                                    }
                                } else if matches!(effective_action, "next" | "prev") {
                                    let was_seamless_prev = prev_snap_backup.is_some();
                                    if let Ok(mut snap) = SHARED.write() {
                                        if let Some(saved) = prev_snap_backup.take() {
                                            snap.restore_from_prev_backup(saved);
                                        } else {
                                            snap.awaiting_audio_onset = false;
                                            snap.onset_playing_confirmed_at = None;
                                            snap.scrubber_indeterminate = false;
                                            snap.cmd_in_flight = false;
                                            snap.pending_play_tracks = false;
                                            snap.transition_from_pqi = None;
                                            snap.pending_expectation = None;
                                        }
                                    }
                                    if was_seamless_prev && e == CLOUD_TRACK_UNSYNCED_ERROR {
                                        if let Some(sess) = session.as_mut() {
                                            let _ = sess.sync_queue_state();
                                        }
                                    }
                                    AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                                    crate::audio_viz::wake_registered_ui_window();
                                }
                                let _ = reply.send(Err(e));
                            }
                        }
                    }
                    Ok(WorkerCmd::SaveAgentLog {
                        folder,
                        filename,
                        reply,
                    }) => {
                        let Some(sess) = session.as_mut() else {
                            let _ = reply.send(Err("播放服务未连接".to_string()));
                            continue;
                        };
                        let res = (|| -> Result<String, String> {
                            let h_dir = rust_to_hstring(&folder)?;
                            let h_name = rust_to_hstring(&filename)?;
                            let mut op: *mut c_void = null_mut();
                            let hr = ((*(*sess.lib).lp_vtbl).save_agent_log_to_file_async)(
                                sess.lib,
                                h_dir,
                                h_name,
                                &mut op,
                            );
                            let _ = WindowsDeleteString(h_dir);
                            let _ = WindowsDeleteString(h_name);
                            if hr < 0 {
                                return Err(format!(
                                    "SaveAgentLogToFileAsync 失败: 0x{:08X}",
                                    hr as u32
                                ));
                            }
                            await_async_hstring(op, 10_000)
                        })();
                        let _ = reply.send(res);
                    }
                    Ok(WorkerCmd::GetLyrics {
                        adam_id,
                        connect_if_needed,
                        reply,
                    }) => {
                        let cached_hit = SHARED.read().ok().and_then(|s| {
                            s.agent_lyrics_cache.get(&adam_id).cloned().or_else(|| {
                                if s.requested_track_id.as_deref() == Some(adam_id.as_str()) {
                                    s.adam_id
                                        .as_ref()
                                        .and_then(|aid| s.agent_lyrics_cache.get(aid).cloned())
                                } else {
                                    None
                                }
                            })
                        });
                        if let Some(hit) = cached_hit {
                            let _ = reply.send(Ok(Some(hit)));
                            continue;
                        }
                        if session.is_none() {
                            if !connect_if_needed {
                                let _ = reply.send(Ok(None));
                                continue;
                            }
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        let Some(sess) = session.as_mut() else {
                            let _ = reply.send(Ok(None));
                            continue;
                        };

                        // Build exact `descriptor` for Command 5023 (`DoGetLyricsAsync@AMPPlaybackAgentShim`):
                        // Prefer the active queue item's descriptor when `storeAdamID` or `requested_track_id`
                        // (`i.xxxx`) matches `adam_id` (or when `adam_id` is non-numeric on an active item);
                        // otherwise construct a store song descriptor from `adam_id` (or resolved `s.adam_id`).
                        let is_numeric_req = adam_id.trim().bytes().all(|b| b.is_ascii_digit());
                        let maybe_desc = SHARED
                            .read()
                            .ok()
                            .and_then(|s| {
                                let matches_active =
                                    s.adam_id.as_deref() == Some(adam_id.as_str())
                                        || s.requested_track_id.as_deref()
                                            == Some(adam_id.as_str())
                                        || (!is_numeric_req
                                            && s.active
                                            && s.current_descriptor.is_some());
                                if matches_active {
                                    if let Some(d) = s.current_descriptor.clone() {
                                        return Some(d);
                                    }
                                    if let Some(resolved_i64) =
                                        s.adam_id.as_deref().and_then(|a| a.parse::<i64>().ok())
                                    {
                                        return Some(PlistValue::dict([
                                            (
                                                "kind",
                                                PlistValue::String("song".to_string()),
                                            ),
                                            (
                                                "identifiers",
                                                PlistValue::dict([(
                                                    "storeAdamID",
                                                    PlistValue::Int(resolved_i64),
                                                )]),
                                            ),
                                        ]));
                                    }
                                }
                                None
                            })
                            .or_else(|| {
                                let aid_i64 = adam_id.trim().parse::<i64>().ok()?;
                                Some(PlistValue::dict([
                                    ("kind", PlistValue::String("song".to_string())),
                                    (
                                        "identifiers",
                                        PlistValue::dict([(
                                            "storeAdamID",
                                            PlistValue::Int(aid_i64),
                                        )]),
                                    ),
                                ]))
                            });

                        let Some(desc) = maybe_desc else {
                            let _ = reply.send(Ok(None));
                            continue;
                        };

                        let app_ver = sess
                            .compat_report
                            .package_version
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| {
                                crate::amp_compat::RECOMMENDED_AM_PACKAGE_VERSION.to_string()
                            });
                        let ua_ver = sess
                            .compat_report
                            .agent_file_version
                            .map(|v| format!("{}.{}.{}", v.0, v.1, v.2))
                            .unwrap_or_else(|| "1.7.0".to_string());
                        let req_params = PlistValue::dict([
                            ("descriptor", desc),
                            ("lyricsSource", PlistValue::String("store".to_string())),
                            (
                                "metrics",
                                PlistValue::dict([
                                    ("AppVersion", PlistValue::String(app_ver)),
                                    (
                                        "AppUserAgentString",
                                        PlistValue::String(format!(
                                            "AMPWin/{ua_ver} (Windows; 10.0)"
                                        )),
                                    ),
                                ]),
                            ),
                        ]);

                        match sess.exec_playback_cmd(sess.cmds.get_lyrics, Some(req_params)) {
                            Ok(resp) => {
                                let err_code =
                                    resp.get("err").and_then(PlistValue::as_i64).unwrap_or(0);
                                if err_code != 0 {
                                    let _ = reply.send(Ok(None));
                                    continue;
                                }
                                let rdict = resp.get("responseDict").unwrap_or(&resp);
                                let ldict = rdict.get("lyricsInfo").unwrap_or(rdict);
                                let st_str = ldict
                                    .get("lyricsState")
                                    .or_else(|| rdict.get("lyricsState"))
                                    .and_then(PlistValue::as_str)
                                    .unwrap_or("");
                                let body_opt = ldict
                                    .get("lyrics")
                                    .or_else(|| rdict.get("lyrics"))
                                    .and_then(PlistValue::as_str)
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty());

                                if let Some(body) = body_opt {
                                    let is_ttml = st_str.eq_ignore_ascii_case("ttml")
                                        || body.contains("<tt");
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.cache_lyrics_bounded(
                                            adam_id.clone(),
                                            body.clone(),
                                            is_ttml,
                                        );
                                        if snap.requested_track_id.as_deref()
                                            == Some(adam_id.as_str())
                                        {
                                            if let Some(resolved_aid) = snap.adam_id.clone() {
                                                if resolved_aid != adam_id {
                                                    snap.cache_lyrics_bounded(
                                                        resolved_aid,
                                                        body.clone(),
                                                        is_ttml,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    let _ = reply.send(Ok(Some((body, is_ttml))));
                                } else {
                                    let _ = reply.send(Ok(None));
                                }
                            }
                            Err(_) => {
                                let _ = reply.send(Ok(None));
                            }
                        }
                    }
                    Ok(WorkerCmd::InspectCommandTable {
                        connect_if_needed,
                        reply,
                    }) => {
                        if session.is_none() && connect_if_needed {
                            match AgentSession::connect() {
                                Ok(s) => session = Some(s),
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                    continue;
                                }
                            }
                        }
                        if let Some(sess) = session.as_mut() {
                            let (mut report, full_cmds) =
                                crate::amp_compat::resolve_compat_report_for_pid(sess.agent_pid);
                            sess.run_live_compat_probes(&mut report);
                            sess.cmds = report.cmd_table;
                            sess.compat_report = report.clone();
                            if let Ok(mut snap) = SHARED.write() {
                                snap.compat_report = Some(report.clone());
                            }
                            crate::amp_compat::dump_command_table_to_log(
                                &report,
                                full_cmds.as_ref(),
                            );
                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                            let _ = reply.send(Ok(report));
                        } else {
                            let (report, full_cmds) =
                                crate::amp_compat::resolve_compat_report_for_pid(None);
                            if let Ok(mut snap) = SHARED.write() {
                                snap.compat_report = Some(report.clone());
                            }
                            crate::amp_compat::dump_command_table_to_log(
                                &report,
                                full_cmds.as_ref(),
                            );
                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                            let _ = reply.send(Ok(report));
                        }
                    }
                    Ok(WorkerCmd::Disconnect { reply }) => {
                        if let Some(sess) = session.take() {
                            sess.shutdown();
                        }
                        let _ = reply.send(Ok(()));
                    }
                    #[cfg(test)]
                    Ok(WorkerCmd::QueryLiveQueueSections { reply }) => {
                        let res = if let Some(sess) = session.as_mut() {
                            query_live_queue_sections(sess)
                        } else {
                            Err("播放服务未连接".to_string())
                        };
                        let _ = reply.send(res);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let _ = try_complete_audio_onset_from_meter();
                        let has_pending_queue_work = session
                            .as_ref()
                            .is_some_and(AgentSession::has_any_pending_queue_work);
                        let (is_active, need_fast_sync, skip_watch_due) = SHARED
                            .read()
                            .map(|s| {
                                let due = matches!(
                                    s.pending_expectation,
                                    Some(PendingPlaybackExpectation::SkipTrack { sent_at, .. })
                                        if sent_at.elapsed() >= SKIP_NOOP_DETECT_DELAY
                                );
                                (
                                    s.active,
                                    s.active
                                        && (s.pending_play_tracks
                                            || s.pqi_id.is_none()
                                            || has_pending_queue_work
                                            || matches!(
                                                s.pending_expectation,
                                                Some(PendingPlaybackExpectation::PlayTrack { .. })
                                            )),
                                    due,
                                )
                            })
                            .unwrap_or((false, false, false));
                        let fast_sync_interval = if has_pending_queue_work {
                            Duration::from_millis(160)
                        } else {
                            Duration::from_millis(320)
                        };
                        if is_active
                            && (skip_watch_due
                                || last_queue_sync.elapsed() >= Duration::from_millis(900)
                                || (need_fast_sync
                                    && last_queue_sync.elapsed() >= fast_sync_interval))
                        {
                            last_queue_sync = Instant::now();
                            if let Some(sess) = session.as_mut() {
                                if sess.sync_queue_state().is_err() {
                                    session = None;
                                    LAST_KNOWN_CONNECTED.store(false, Ordering::Release);
                                    LAST_KNOWN_ACTIVE.store(false, Ordering::Release);
                                    if let Ok(mut snap) = SHARED.write() {
                                        snap.connected = false;
                                        snap.active = false;
                                        snap.desired_playing = false;
                                        snap.awaiting_audio_onset = false;
                                        snap.onset_playing_confirmed_at = None;
                                        snap.audio_onset_watch_epoch = 0;
                                        snap.status = "Stopped".to_string();
                                        snap.settled_play_epoch = 0;
                                        snap.pending_expectation = None;
                                    }
                                    crate::audio_viz::clear_amp_agent_audio_onset_watch();
                                }
                            }
                        }
                        if let Some(sess) = session.as_mut() {
                            sess.try_flush_all_pending_queues();
                        }
                        let skip_mismatch = SHARED
                            .write()
                            .ok()
                            .and_then(|mut snap| snap.evaluate_skip_noop(Instant::now()));
                        if let Some(rec) = skip_mismatch {
                            log_playback_mismatch(&rec);
                            AGENT_STATE_SEQ.fetch_add(1, Ordering::Release);
                            crate::audio_viz::wake_registered_ui_window();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if let Some(sess) = session.take() {
                            sess.shutdown();
                        }
                        break;
                    }
                }
            }
        })
        .map_err(|e| format!("启动播放服务工作线程失败: {e}"))?;

    *guard = Some((worker_gen, tx.clone()));
    Ok((worker_gen, tx))
}
