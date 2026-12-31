//! What plays next: queued songs across sources, moving on after a failed song, and editing the
//! list of upcoming songs.
use super::*;
use crate::native_player::QueueEdit;

/// Songs that may fail one after another before playback stops trying.
pub(in crate::app_ui) const MAX_CONSECUTIVE_PLAY_FAILURES: u32 = 5;

/// Identifies the start request a failure belongs to, so a late answer is not applied to a song
/// chosen in the meantime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRequest {
    /// Started from the UI: value of `play_start_seq`.
    Ui(u64),
    /// Started by the native player's own queue: its session generation.
    Native(u64),
}

#[derive(Default)]
pub(in crate::app_ui) struct NewestStart {
    seq: u64,
    /// Pause was pressed before the song could be heard.
    pub(in crate::app_ui) paused: bool,
}

/// Goes along with a start in the background, which takes seconds. Once the user has chosen
/// something else, its player must not be told to play and its answer must not be shown.
#[derive(Clone)]
pub(in crate::app_ui) struct StartTicket {
    seq: u64,
    newest: tokio::sync::watch::Receiver<NewestStart>,
}

impl StartTicket {
    pub(in crate::app_ui) fn is_newest(&self) -> bool {
        self.newest.borrow().seq == self.seq
    }

    /// The song has to come up paused. The web player, Spotify and the Apple Music client play
    /// every song they are given.
    pub(in crate::app_ui) fn is_paused(&self) -> bool {
        let newest = self.newest.borrow();
        newest.seq == self.seq && newest.paused
    }

    /// Completes `work`, or gives it up with `None` as soon as there is a newer start.
    pub(in crate::app_ui) async fn unless_outdated<T>(
        &self,
        work: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let mut newest = self.newest.clone();
        tokio::select! {
            _ = newest.wait_for(|n| n.seq != self.seq) => None,
            res = work => Some(res),
        }
    }

    pub(in crate::app_ui) fn failed(&self, error: impl Into<String>, auto: bool) -> AsyncMsg {
        AsyncMsg::TrackStartFailed {
            request: StartRequest::Ui(self.seq),
            error: error.into(),
            auto,
        }
    }
}

/// Commands that replace each other (Play and Pause, volume) and are sent faster than a player
/// answers. They reach it one at a time and only the newest of those still waiting does, so the
/// state chosen last is the one that stays.
#[derive(Clone, Default)]
pub(in crate::app_ui) struct CommandLane {
    newest: std::sync::Arc<std::sync::atomic::AtomicU64>,
    busy: std::sync::Arc<tokio::sync::Mutex<()>>,
}

pub(in crate::app_ui) struct CommandTurn {
    seq: u64,
    lane: CommandLane,
}

impl CommandLane {
    pub(in crate::app_ui) fn enter(&self) -> CommandTurn {
        CommandTurn {
            seq: self.newest.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1,
            lane: self.clone(),
        }
    }
}

impl CommandTurn {
    pub(in crate::app_ui) fn is_newest(&self) -> bool {
        self.lane.newest.load(std::sync::atomic::Ordering::Acquire) == self.seq
    }

    /// `None` when a newer command has taken over.
    pub(in crate::app_ui) async fn wait(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        let turn = self.lane.busy.lock().await;
        self.is_newest().then_some(turn)
    }
}

/// A press on a queue row, which becomes a reorder once the pointer moves.
#[derive(Clone, Copy, Debug)]
pub struct QueueRowDrag {
    pub from: usize,
    pub press_y: f32,
    pub moved: bool,
}

pub(in crate::app_ui) fn same_queue_song(a: &AgentTrackInput, b: &AgentTrackInput) -> bool {
    (!a.id.is_empty() && a.id == b.id) || (a.name == b.name && a.artist_name == b.artist_name)
}

/// Whether NetEase refuses to play `tr`. A VIP account may play what only lacks a subscription.
pub(in crate::app_ui) fn ne_track_blocked(tr: &AgentTrackInput, is_vip: bool) -> bool {
    let acc = netease_api::inspect_ne_track_access(tr);
    acc.play == netease_api::NePlayAccess::Unavailable
        && (acc.no_copyright || !acc.requires_vip || !is_vip)
}

/// Where a list whose Play button was pressed starts: at `idx`, or at the next song after it that
/// can be played. `idx` when there is none.
pub(in crate::app_ui) fn first_playable(
    list: &[AgentTrackInput],
    idx: usize,
    is_vip: bool,
) -> usize {
    (idx..list.len())
        .chain(0..idx)
        .find(|&i| !ne_track_blocked(&list[i], is_vip))
        .unwrap_or(idx)
}

impl AppUi {
    /// Call after every change to `play_next_queue`: refreshes the lists and tells the native
    /// player whether the UI picks the next song.
    pub(in crate::app_ui) fn play_next_changed(&mut self) {
        self.play_next_queue_ver = self.play_next_queue_ver.wrapping_add(1);
        if self.wake_hwnd != 0 {
            let pending = !self.play_next_queue.is_empty();
            native_player::set_external_next_pending(pending);
            spotify_player::set_external_next_pending(pending);
        }
    }

    pub(in crate::app_ui) fn set_all_engines_repeat(&self, mode: RepeatMode) {
        native_player::set_repeat_mode(mode);
        spotify_player::set_repeat_mode(mode);
        am_agent::set_desired_repeat_mode(mode);
    }

    /// Runs `f` with its playback starts marked as automatic: when one fails, the next song is
    /// tried instead of stopping.
    pub(in crate::app_ui) fn auto_start<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let outer = std::mem::replace(&mut self.auto_starting, true);
        let res = f(self);
        self.auto_starting = outer;
        res
    }

    /// Engine for a song of a mixed or queued list. Apple Music ids carry no prefix, so they must
    /// not fall back to whichever source is playing or being browsed.
    pub(in crate::app_ui) fn queued_track_backend(
        &self,
        tr: &AgentTrackInput,
        fallback: PlaybackBackend,
    ) -> PlaybackBackend {
        let be = track_playback_backend(tr, fallback);
        let id = tr.id.trim();
        let is_apple_id = (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            || id.starts_with("i.")
            || id.starts_with("l.");
        if be != fallback || !is_apple_id || fallback.is_apple_music() {
            return be;
        }
        let browsed = self.settings.playback_backend;
        if fallback == PlaybackBackend::ExternalSmtc {
            fallback
        } else if browsed.is_apple_music() {
            browsed
        } else {
            PlaybackBackend::AppleMusicNative
        }
    }

    /// Whether AM Light can start this song itself. One that another player is playing has no source
    /// here; queued all the same, it would keep Next and Previous from reaching that player.
    pub(in crate::app_ui) fn can_queue(&self, tr: &AgentTrackInput) -> bool {
        let external = PlaybackBackend::ExternalSmtc;
        track_playback_backend(tr, self.settings.playback_backend) != external
            && (self.effective_playing_backend() != external || !tr.effective_adam_id().is_empty())
    }

    /// Index of the current song in `base` (see [`Self::base_queue_tracks`]).
    pub(in crate::app_ui) fn current_base_index(&self, base: &[AgentTrackInput]) -> Option<usize> {
        if self.hybrid_queue_active && !self.hybrid_queue.is_empty() {
            return Some(self.hybrid_queue_index.min(self.hybrid_queue.len() - 1));
        }
        let matches = |t: &AgentTrackInput| {
            queue_position(
                std::slice::from_ref(t),
                self.smtc.adam_id.as_deref(),
                &self.smtc.title,
                &self.smtc.artist,
            )
            .is_some()
        };
        // The same song can be in the list twice; the engine knows which one is playing.
        if self.effective_playing_backend().uses_native_stream_player() {
            let idx = native_player::get_queue_index();
            if base.get(idx).is_some_and(matches) {
                return Some(idx);
            }
        }
        queue_position(
            base,
            self.smtc.adam_id.as_deref(),
            &self.smtc.title,
            &self.smtc.artist,
        )
    }

    /// Takes the playing engine's list over as the mixed queue, so it can go on after a song that
    /// is not part of it. Returns where the next song goes.
    fn adopt_engine_queue(&mut self) -> usize {
        let base = self.base_queue_tracks();
        let current = self.current_base_index(&base);
        self.hybrid_original_queue = if self.effective_playing_backend().uses_native_stream_player()
        {
            native_player::queue_state()
                .filter(|st| st.queue.len() == base.len())
                .map(|st| st.original_queue)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.hybrid_queue = base;
        self.hybrid_queue_index = current.unwrap_or(0);
        self.hybrid_queue_active = true;
        self.set_all_engines_repeat(RepeatMode::Off);
        current.map_or(0, |i| i + 1)
    }

    /// Puts `tracks` right after the current song and plays the last of them; the list goes on
    /// behind it.
    fn play_inserted_tracks(&mut self, tracks: Vec<AgentTrackInput>) {
        let at = if self.hybrid_queue_active && !self.hybrid_queue.is_empty() {
            (self.hybrid_queue_index + 1).min(self.hybrid_queue.len())
        } else {
            self.adopt_engine_queue()
        };
        let skipped = tracks.len().saturating_sub(1);
        if !self.hybrid_original_queue.is_empty() {
            let original_at = at
                .checked_sub(1)
                .and_then(|i| self.hybrid_queue.get(i))
                .and_then(|cur| {
                    self.hybrid_original_queue
                        .iter()
                        .position(|t| same_queue_song(t, cur))
                })
                .map_or(self.hybrid_original_queue.len(), |p| p + 1);
            self.hybrid_original_queue
                .splice(original_at..original_at, tracks.iter().cloned());
        }
        self.hybrid_queue.splice(at..at, tracks);
        self.play_single_hybrid_track_at(at + skipped, None);
    }

    /// Starts the first "play next" song, if there is one.
    pub(in crate::app_ui) fn play_queued_next(&mut self) -> bool {
        self.play_waiting_song(0)
    }

    /// Starts the "play next" song at `idx`. Those in front of it are skipped, not kept waiting.
    pub(in crate::app_ui) fn play_waiting_song(&mut self, idx: usize) -> bool {
        if idx >= self.play_next_queue.len() {
            return false;
        }
        let tracks: Vec<AgentTrackInput> = self.play_next_queue.drain(..=idx).collect();
        self.play_next_changed();
        self.play_inserted_tracks(tracks);
        true
    }

    /// Makes every start still under way an outdated one.
    pub(in crate::app_ui) fn new_start_request(&mut self) {
        self.play_start_seq = self.play_start_seq.wrapping_add(1);
        self.newest_start.send_replace(NewestStart {
            seq: self.play_start_seq,
            paused: false,
        });
    }

    pub(in crate::app_ui) fn start_ticket(&self) -> StartTicket {
        StartTicket {
            seq: self.play_start_seq,
            newest: self.newest_start.subscribe(),
        }
    }

    pub(in crate::app_ui) fn clear_playback_loading(&mut self) {
        self.playback_loading = false;
        self.playback_loading_started = None;
        self.playback_loading_track_id = None;
        self.playback_loading_container_id = None;
    }

    /// The user asked for something to play or to move on.
    pub(in crate::app_ui) fn note_user_navigation(&mut self) {
        self.last_user_nav = Some(Instant::now());
        self.consecutive_play_failures = 0;
        self.resume_seek_sec = None;
        self.restored_list_start = None;
        self.paused_by_user = false;
    }

    /// An album, station or playlist is about to be fetched and played by its source.
    pub(in crate::app_ui) fn note_container_start(&mut self) {
        self.note_user_navigation();
        self.pending_hybrid_start = None;
        self.new_start_request();
    }

    /// Transport commands while the mixed queue's song still has to be started (restored from the
    /// previous run, or its start failed), which its engine knows nothing about.
    pub(in crate::app_ui) fn control_pending_hybrid_song(
        &mut self,
        action: &str,
        seek_sec: Option<f64>,
    ) -> bool {
        let Some(at) = self.pending_hybrid_start else {
            return false;
        };
        if self.playback_loading || !self.hybrid_queue_active || self.hybrid_queue.is_empty() {
            return false;
        }
        match action.to_ascii_lowercase().as_str() {
            "play" => self.start_pending_hybrid_song(at),
            "prev" if self.smtc.position_sec > native_player::PREVIOUS_RESTARTS_AFTER_SEC => self.start_pending_hybrid_song(0.0),
            "seek" => {
                let to = seek_sec.unwrap_or(0.0).max(0.0);
                self.pending_hybrid_start = Some(to);
                self.smtc.position_sec = to;
                self.playhead_anchor_sec = to;
                self.playhead_anchor_inst = Instant::now();
            }
            "pause" | "stop" => {}
            _ => return false,
        }
        true
    }

    fn start_pending_hybrid_song(&mut self, at_sec: f64) {
        let idx = self.hybrid_queue_index.min(self.hybrid_queue.len() - 1);
        let fallback = self.effective_playing_backend();
        let be = self.queued_track_backend(&self.hybrid_queue[idx], fallback);
        // A list of a single player goes back to it whole, so it can prepare the next song itself.
        let whole_list = !be.uses_native_stream_player()
            && !self.shuffle_on
            && self
                .hybrid_queue
                .iter()
                .all(|t| self.queued_track_backend(t, fallback) == be);
        if whole_list {
            let list = self.hybrid_queue.clone();
            self.play_tracks_async_for_backend(list.clone(), idx, None, Some(be));
            self.restored_list_start = Some((self.play_start_seq, list, idx));
        } else {
            self.play_single_hybrid_track_at(idx, None);
        }
        if at_sec > 1.0 {
            self.resume_seek_sec = Some(at_sec);
        }
    }

    pub(in crate::app_ui) fn on_track_start_failed(
        &mut self,
        request: StartRequest,
        error: String,
        auto: bool,
    ) {
        let stale = match request {
            StartRequest::Ui(seq) => seq != self.play_start_seq,
            StartRequest::Native(gen) => native_player::current_session_gen() != gen,
        };
        if stale {
            return;
        }
        let resume_at = self.resume_seek_sec.take();
        if let (StartRequest::Ui(seq), Some((for_seq, list, idx))) =
            (&request, self.restored_list_start.take())
        {
            // The player may never have received the list, so keep it here for another try.
            if *seq == for_seq {
                self.hybrid_queue = list;
                self.hybrid_queue_index = idx;
                self.hybrid_queue_active = true;
                self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
            }
        }
        if !self.effective_playing_backend().uses_native_stream_player() && self.hybrid_queue_active
        {
            // The engine still holds its previous song; Play has to start this one again.
            self.pending_hybrid_start = Some(resume_at.unwrap_or(0.0));
        }
        self.on_song_failed(error, auto);
    }

    /// The native player gave up on a song it had already opened.
    pub(in crate::app_ui) fn on_native_playback_fault(
        &mut self,
        fault: native_player::PlaybackFault,
    ) {
        use native_player::PlaybackFaultKind;
        if !self.effective_playing_backend().uses_native_stream_player() {
            self.set_banner(fault.text, true);
            return;
        }
        let current = native_player::current_session_gen() == fault.gen;
        if !current {
            self.set_banner(fault.text, true);
            return;
        }
        let quality_label = native_player::get_playback_state()
            .audio_quality
            .or_else(|| self.smtc.audio_quality.clone())
            .unwrap_or_default();
        let lower_quality = quality_label.to_ascii_lowercase();
        let current_is_dolby = quality_label.contains("杜比")
            || lower_quality.contains("dolby")
            || lower_quality.contains("atmos");
        let current_is_aac = !current_is_dolby
            && (lower_quality.contains("aac") || quality_label.contains("高效"));
        if fault.kind != PlaybackFaultKind::Device
            && self.effective_playing_backend() == PlaybackBackend::AppleMusicWeb
            && !current_is_aac
            && (runtime_ctx::native_am_quality_level_is_lossless()
                || runtime_ctx::dolby_binaural_enabled())
            && !runtime_ctx::is_web_am_aac_fallback_retry_gen(fault.gen)
        {
            if let Some(track) = native_player::get_queue_tracks()
                .get(native_player::get_queue_index())
                .cloned()
            {
                let retry_auto = native_player::is_auto_start(fault.gen);
                let stereo_retry = current_is_dolby
                    && runtime_ctx::native_am_quality_level_is_lossless();
                let armed = if stereo_retry {
                    runtime_ctx::arm_web_am_stereo_fallback(&track.id)
                } else {
                    runtime_ctx::arm_web_am_aac_fallback(&track.id)
                };
                if armed {
                    match native_player::jump_to_queue_index_with_auto(
                        native_player::get_queue_index(),
                        retry_auto,
                    ) {
                        Ok(_) => {
                            runtime_ctx::mark_web_am_aac_fallback_retry_gen(
                                native_player::current_session_gen(),
                            );
                            self.clear_playback_loading();
                            self.set_banner(
                                if stereo_retry {
                                    "杜比音轨播放失败，正在降级为立体声重试"
                                } else {
                                    "无损/高解析度音轨播放失败，正在降级为 AAC 重试"
                                }.to_string(),
                                false,
                            );
                            return;
                        }
                        Err(_) => {
                            runtime_ctx::disarm_web_am_aac_fallback(&track.id);
                        }
                    }
                }
            }
        }
        let skip = match fault.kind {
            PlaybackFaultKind::FormatUnsupported => true,
            PlaybackFaultKind::Track => {
                !fault.was_heard && native_player::is_auto_start(fault.gen)
            }
            PlaybackFaultKind::Device => false,
        };
        self.on_song_failed(fault.text, skip);
    }

    /// Whether nothing in the list can be played without a network.
    pub(in crate::app_ui) fn list_needs_the_network(&self) -> bool {
        let on_disk = |t: &AgentTrackInput| t.id.starts_with("local:");
        self.effective_playing_backend() != PlaybackBackend::Local
            && !self.play_next_queue.iter().any(on_disk)
            && !(self.hybrid_queue_active && self.hybrid_queue.iter().any(on_disk))
    }

    /// Shows why a song did not play and, with `skip`, moves on to the next one.
    pub(in crate::app_ui) fn on_song_failed(&mut self, error: String, skip: bool) {
        self.clear_playback_loading();
        let is_rate_limited = error.contains("请求过于频繁");
        self.set_banner(error, true);
        if is_rate_limited || !skip || self.paused_by_user {
            return;
        }
        if self.wake_hwnd != 0
            && self.list_needs_the_network()
            && crate::win_compat::is_offline()
        {
            // The songs behind it would fail as well. Play tries this one again.
            return;
        }
        self.consecutive_play_failures += 1;
        if self.consecutive_play_failures >= MAX_CONSECUTIVE_PLAY_FAILURES {
            self.consecutive_play_failures = 0;
            self.set_banner("连续多首歌曲无法播放，已停止".to_string(), true);
            return;
        }
        self.auto_start(|ui| {
            if ui.play_queued_next() {
                return;
            }
            if ui.hybrid_queue_active {
                if !ui.repeat_mode.is_one() {
                    ui.advance_hybrid_queue(1);
                }
                return;
            }
            if !ui.effective_playing_backend().uses_native_stream_player() {
                return;
            }
            let gen = native_player::current_session_gen();
            if ui.wake_hwnd == 0 {
                let _ = native_player::skip_failed_track(gen);
                return;
            }
            let tx = ui.tx.clone();
            let hwnd = ui.wake_hwnd;
            ui.rt.spawn(async move {
                if let Ok(Err(e)) =
                    tokio::task::spawn_blocking(move || native_player::skip_failed_track(gen)).await
                {
                    let _ = tx.send(AsyncMsg::BannerError(e));
                    Self::post_ui_wake(hwnd);
                }
            });
        });
    }

    /// Whether songs of the current list (not the "play next" ones) can be removed or moved. The
    /// lists of the Apple Music client, the web player and Spotify live in those players.
    pub(in crate::app_ui) fn base_queue_editable(&self) -> bool {
        self.hybrid_queue_active || self.effective_playing_backend().uses_native_stream_player()
    }

    /// Whether the row `idx` of the combined list can be removed or moved: upcoming songs only.
    pub(in crate::app_ui) fn queue_row_editable(&self, idx: usize, insert_at: usize) -> bool {
        idx >= insert_at
            && (idx < insert_at + self.play_next_queue.len() || self.base_queue_editable())
    }

    fn edit_base_queue(&mut self, edit: QueueEdit, expected: Option<&AgentTrackInput>) -> bool {
        if !self.hybrid_queue_active {
            return self.effective_playing_backend().uses_native_stream_player()
                && native_player::edit_queue(edit, expected);
        }
        let changed = native_player::apply_queue_edit(
            &mut self.hybrid_queue,
            &mut self.hybrid_original_queue,
            &mut self.hybrid_queue_index,
            edit,
        );
        if changed {
            self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
        }
        changed
    }

    pub(in crate::app_ui) fn remove_queue_row(&mut self, idx: usize) {
        let (_, insert_at, base) = self.active_queue_tracks_with_offset();
        if !self.queue_row_editable(idx, insert_at) {
            return;
        }
        let pn_len = self.play_next_queue.len();
        match resolve_queue_jump_target(idx, insert_at, pn_len, base.len()) {
            Some(QueueJumpTarget::PlayNext(i)) => {
                self.play_next_queue.remove(i);
                self.play_next_changed();
            }
            Some(QueueJumpTarget::Base(i)) => {
                self.edit_base_queue(QueueEdit::Remove(i), base.get(i));
            }
            None => {}
        }
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
        self.queue_row_was_removed(idx);
    }

    /// Moves row `from` so that it ends up at row `to`. "Play next" songs sit in front of the rest
    /// of the list: to place one behind other songs, those become "play next" songs as well.
    pub(in crate::app_ui) fn move_queue_row(&mut self, from: usize, to: usize) {
        let (combined, insert_at, base) = self.active_queue_tracks_with_offset();
        let pn_len = self.play_next_queue.len();
        if from >= combined.len() || !self.queue_row_editable(from, insert_at) {
            return;
        }
        let last = if self.base_queue_editable() {
            combined.len() - 1
        } else {
            insert_at + pn_len.saturating_sub(1)
        };
        let to = to.clamp(insert_at, last);
        if from == to {
            return;
        }
        let pn_end = insert_at + pn_len;
        if from >= pn_end && to >= pn_end {
            let edit = QueueEdit::Move {
                from: from - pn_len,
                to: to - pn_len,
            };
            self.edit_base_queue(edit, base.get(from - pn_len));
        } else {
            let mut rows: Vec<AgentTrackInput> = combined[insert_at..pn_end].to_vec();
            if from >= pn_end {
                let i = from - pn_len;
                if !self.edit_base_queue(QueueEdit::Remove(i), base.get(i)) {
                    return;
                }
                rows.insert(to - insert_at, combined[from].clone());
            } else {
                for row in pn_end..=to {
                    if !self.edit_base_queue(QueueEdit::Remove(insert_at), base.get(row - pn_len)) {
                        break;
                    }
                    rows.push(combined[row].clone());
                }
                let tr = rows.remove(from - insert_at);
                rows.insert((to - insert_at).min(rows.len()), tr);
            }
            self.play_next_queue = rows.into();
            self.play_next_changed();
        }
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
    }

    /// Picks up row `idx` of the queue popover. The current and past songs cannot be moved, so a
    /// press on them stays an ordinary click.
    pub(in crate::app_ui) fn begin_queue_row_drag(&mut self, idx: usize, y: f32) -> bool {
        if !self.show_queue_popover || !self.queue_row_editable(idx, self.cached_queue_upcoming_at)
        {
            return false;
        }
        self.queue_drag_track = self.cached_queue_tracks.get(idx).cloned();
        self.active_drag = Some(ActiveDrag::QueueRow(QueueRowDrag {
            from: idx,
            press_y: y,
            moved: false,
        }));
        true
    }

    pub(in crate::app_ui) fn apply_queue_row_drag(
        &mut self,
        drag: QueueRowDrag,
        x: f32,
        y: f32,
        commit: bool,
    ) {
        let moved = drag.moved || (y - drag.press_y).abs() > 5.0;
        if !commit {
            self.active_drag = Some(ActiveDrag::QueueRow(QueueRowDrag { moved, ..drag }));
            return;
        }
        let picked = self.queue_drag_track.take();
        // The list may have moved on under the pointer.
        if self.active_queue_tracks_cached().get(drag.from) != picked.as_ref() {
            return;
        }
        if !moved {
            self.execute_action(UiAction::JumpQueueIndex(drag.from));
        } else if self.queue_popover_rect.inset(-40.0, -40.0).contains(x, y) {
            let to = self.queue_drop_row(y);
            self.move_queue_row(drag.from, to);
            self.queue_fx.row_moved(drag.from, to);
        }
    }

    pub(in crate::app_ui) fn clear_upcoming_queue(&mut self) {
        if !self.base_queue_editable() {
            return;
        }
        self.play_next_queue.clear();
        self.play_next_changed();
        self.edit_base_queue(QueueEdit::ClearUpcoming, None);
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
    }
}

/// Leaves the native player paused on the song of transition `gen`, ready for another try.
pub(in crate::app_ui) async fn fail_native_start(gen: u64) {
    let _ = tokio::task::spawn_blocking(move || native_player::mark_transition_failed(gen)).await;
}
