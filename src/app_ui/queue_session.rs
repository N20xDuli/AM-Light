//! The playback queue saved between runs: songs, position, shuffle and repeat. Stream addresses
//! and credentials are never part of it; songs are resolved again when they are played.
use super::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SAVED_QUEUE_VERSION: u32 = 1;
const SAVE_INTERVAL: Duration = Duration::from_secs(5);
/// How long a save waits for a busy player: in the background, and when the window closes.
const PLAYER_WAIT: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 4000 });
const PLAYER_WAIT_ON_EXIT: Duration = Duration::from_millis(500);
const MAX_SAVED_QUEUE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedQueue {
    version: u32,
    /// `PlaybackBackend::mode_tag` or native player tag of the engine that was playing.
    backend: String,
    tracks: Vec<AgentTrackInput>,
    /// Order before shuffling; empty while shuffle is off.
    original: Vec<AgentTrackInput>,
    index: usize,
    position_sec: f64,
    shuffle: bool,
    repeat: u8,
    /// The list was played by the UI song by song (songs of several sources).
    mixed: bool,
    play_next: Vec<AgentTrackInput>,
    /// Files of the songs that no scan of the music folders finds.
    paths: HashMap<String, PathBuf>,
}

/// What a save depends on, cheap enough to compare on every wake.
type SaveKey = (u64, u64, usize, u64, u64, bool, u8, i64);

#[derive(Default)]
pub(in crate::app_ui) struct QueueSaver {
    last_at: Option<Instant>,
    last_key: Option<SaveKey>,
    /// Newest save requested; older ones still waiting for the disk are dropped.
    seq: Arc<AtomicU64>,
    /// Newest save on disk.
    disk: Arc<Mutex<u64>>,
    /// The last save did not reach the disk, so it is due again although nothing changed.
    failed: Arc<AtomicBool>,
}

/// The part of a snapshot that has to be fetched from the engine, away from the UI thread.
enum EngineQueue {
    Included,
    Native,
    AppleMusicClient,
    Web,
    Spotify,
}

impl SavedQueue {
    /// `None` when the player stayed busy, so its queue is not known.
    fn finish(
        mut self,
        engine: EngineQueue,
        current: Option<(String, String)>,
        wait: Duration,
    ) -> Option<Self> {
        let tracks = match engine {
            EngineQueue::Included => None,
            EngineQueue::Native => {
                if let Some(st) = native_player::queue_state_within(wait).ok()? {
                    self.backend = st.backend_tag;
                    self.tracks = st.queue;
                    self.original = st.original_queue;
                    self.index = st.index;
                    self.position_sec = st.position_sec;
                }
                None
            }
            EngineQueue::AppleMusicClient => Some(am_agent::get_queue_tracks()),
            EngineQueue::Web => Some(web_am_player::get_queue_tracks()),
            EngineQueue::Spotify => Some(spotify_player::get_queue_tracks()),
        };
        if let Some(tracks) = tracks {
            let (id, title) = current.unwrap_or_default();
            // Without the current song there is no place to resume from.
            if let Some(i) = queue_position(&tracks, Some(&id), &title, "") {
                self.index = i;
                self.tracks = tracks;
            }
        }
        for list in [&mut self.tracks, &mut self.original, &mut self.play_next] {
            for tr in list.iter_mut() {
                if let Some(path) = local_media::unscanned_local_path(&tr.id) {
                    self.paths.insert(tr.id.clone(), path);
                }
                *tr = local_media::without_account_cover(tr);
            }
        }
        Some(self)
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::plugins::secret_store::atomic_write_bytes(path, &json)
    }

    /// `None` when there is nothing usable: no file, a damaged one, or an empty queue.
    pub(in crate::app_ui) fn read(path: &Path) -> Option<Self> {
        if fs::metadata(path).ok()?.len() > MAX_SAVED_QUEUE_BYTES {
            return None;
        }
        let saved: Self = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (saved.version == SAVED_QUEUE_VERSION && saved.index < saved.tracks.len()).then_some(saved)
    }
}

impl AppUi {
    pub(in crate::app_ui) fn live_position(&self) -> f64 {
        if self.smtc.status == "Playing" {
            self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64()
        } else {
            self.smtc.position_sec
        }
        .max(0.0)
    }

    fn queue_save_key(&self) -> SaveKey {
        (
            self.play_next_queue_ver,
            self.hybrid_queue_ver,
            self.hybrid_queue_index,
            self.lyrics_queue_version,
            native_player::queue_rev(),
            self.shuffle_on,
            self.repeat_mode.to_u8(),
            // A long queue is a large file, so a running position alone does not cause a save.
            if self.smtc.status == "Playing" { -1 } else { self.live_position() as i64 },
        )
    }

    /// Everything to save that the UI knows, and where the rest comes from. `None` while there is
    /// nothing to resume.
    fn queue_snapshot(&self) -> Option<(SavedQueue, EngineQueue, Option<(String, String)>)> {
        let be = self.effective_playing_backend();
        if be == PlaybackBackend::ExternalSmtc || self.smtc.title.trim().is_empty() {
            return None;
        }
        let mut saved = SavedQueue {
            version: SAVED_QUEUE_VERSION,
            backend: be.mode_tag().to_string(),
            position_sec: self.live_position(),
            shuffle: self.shuffle_on,
            repeat: self.repeat_mode.to_u8(),
            play_next: self.play_next_queue.iter().cloned().collect(),
            ..Default::default()
        };
        let engine = if self.hybrid_queue_active && !self.hybrid_queue.is_empty() {
            saved.mixed = true;
            saved.tracks = self.hybrid_queue.clone();
            saved.original = self.hybrid_original_queue.clone();
            saved.index = self.hybrid_queue_index.min(saved.tracks.len() - 1);
            EngineQueue::Included
        } else {
            match be {
                PlaybackBackend::AppleMusicNative => EngineQueue::AppleMusicClient,
                PlaybackBackend::AppleMusicWeb => EngineQueue::Web,
                PlaybackBackend::Spotify => EngineQueue::Spotify,
                _ => EngineQueue::Native,
            }
        };
        let current = (
            self.smtc.adam_id.clone().unwrap_or_default(),
            self.smtc.title.clone(),
        );
        Some((saved, engine, Some(current)))
    }

    /// Saves the queue in the background when it or the position changed.
    pub(in crate::app_ui) fn save_queue_if_due(&mut self) {
        if self.wake_hwnd == 0 || !self.queue_saver_ready() {
            return;
        }
        self.save_queue_if_changed();
    }

    fn save_queue_if_changed(&mut self) {
        let key = self.queue_save_key();
        if self.queue_saver.last_key == Some(key) && !self.queue_saver.failed.load(Ordering::Acquire) {
            return;
        }
        let Some((saved, engine, current)) = self.queue_snapshot() else {
            return;
        };
        self.queue_saver.last_at = Some(Instant::now());
        self.queue_saver.last_key = Some(key);
        self.queue_saver.failed.store(false, Ordering::Release);
        let failed = Arc::clone(&self.queue_saver.failed);
        let seq = self.queue_saver.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let newest = Arc::clone(&self.queue_saver.seq);
        let disk = Arc::clone(&self.queue_saver.disk);
        self.rt.spawn_blocking(move || {
            let Some(saved) = saved.finish(engine, current, PLAYER_WAIT) else {
                failed.store(true, Ordering::Release);
                return;
            };
            if saved.tracks.is_empty() {
                return;
            }
            let mut on_disk = disk.lock().unwrap_or_else(|e| e.into_inner());
            if newest.load(Ordering::Acquire) != seq || *on_disk >= seq {
                return;
            }
            match saved.write(&crate::paths::playback_queue_path()) {
                Ok(()) => *on_disk = seq,
                Err(e) => {
                    failed.store(true, Ordering::Release);
                    crate::logger::warn("playback", &format!("保存播放队列失败: {e}"));
                }
            }
        });
    }

    fn queue_saver_ready(&self) -> bool {
        self.queue_saver
            .last_at
            .is_none_or(|t| t.elapsed() >= SAVE_INTERVAL)
    }

    /// Last save, when the window is being destroyed.
    pub(in crate::app_ui) fn save_queue_on_exit(&self) {
        let Some((saved, engine, current)) = self.queue_snapshot() else {
            return;
        };
        let Some(saved) = saved.finish(engine, current, PLAYER_WAIT_ON_EXIT) else {
            return;
        };
        if saved.tracks.is_empty() {
            return;
        }
        // Background saves still waiting see a newer one and give up.
        let seq = self.queue_saver.seq.fetch_add(1, Ordering::AcqRel) + 1;
        let mut on_disk = self.queue_saver.disk.lock().unwrap_or_else(|e| e.into_inner());
        if saved.write(&crate::paths::playback_queue_path()).is_ok() {
            *on_disk = seq;
        }
    }

    pub(in crate::app_ui) fn load_saved_queue_async(&self) {
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn_blocking(move || {
            if let Some(saved) = SavedQueue::read(&crate::paths::playback_queue_path()) {
                let _ = tx.send(AsyncMsg::SavedQueueLoaded(Box::new(saved)));
                Self::post_ui_wake(hwnd);
            }
        });
    }

    /// Shows the saved queue, paused. No engine is started and no audio device is opened until
    /// Play. Gives way to anything that is already playing.
    pub(in crate::app_ui) fn restore_saved_queue(&mut self, saved: SavedQueue) {
        if self.has_active_playback()
            || self.playback_loading
            || self.hybrid_queue_active
            || self.settings.playback_backend == PlaybackBackend::ExternalSmtc
            || saved.index >= saved.tracks.len()
        {
            return;
        }
        let saved_be = match saved.backend.as_str() {
            "agent" => PlaybackBackend::AppleMusicNative,
            "web-am" => PlaybackBackend::AppleMusicWeb,
            "spotify" => PlaybackBackend::Spotify,
            tag => native_tag_to_backend(tag),
        };
        for (id, path) in &saved.paths {
            local_media::keep_local_path(id, path);
        }
        let current = saved.tracks[saved.index].clone();
        let be = self.queued_track_backend(&current, saved_be);
        let position = if saved.position_sec.is_finite() {
            saved.position_sec.max(0.0)
        } else {
            0.0
        };
        // Close to the end there is nothing left to resume.
        let position = if current.duration_sec > 0.5 && position > current.duration_sec - 3.0 {
            0.0
        } else {
            position
        };

        self.apply_shuffle_mode(saved.shuffle);
        self.apply_repeat_mode(RepeatMode::from_u8(saved.repeat));
        self.play_next_queue = saved.play_next.into();
        self.play_next_changed();
        self.playing_backend = Some(be);
        set_active_playing_backend(be);
        self.sync_am_exclusive_config();

        let mixed = saved.mixed || !be.uses_native_stream_player();
        if be.uses_native_stream_player() {
            let tag = if current.id.starts_with(am_import::AM_PENDING_ID_PREFIX) {
                "am-pending"
            } else {
                be.mode_tag()
            };
            let (queue, original_queue, index) = if mixed {
                (vec![current.clone()], Vec::new(), 0)
            } else {
                (saved.tracks.clone(), saved.original.clone(), saved.index)
            };
            native_player::restore_queue(native_player::QueueState {
                backend_tag: tag.to_string(),
                queue,
                original_queue,
                index,
                position_sec: position,
            });
        } else {
            self.pending_hybrid_start = Some(position);
        }
        if mixed {
            self.hybrid_queue = saved.tracks;
            self.hybrid_original_queue = saved.original;
            self.hybrid_queue_index = saved.index;
            self.hybrid_queue_active = true;
            self.hybrid_queue_ver = self.hybrid_queue_ver.wrapping_add(1);
            self.set_all_engines_repeat(RepeatMode::Off);
        }

        // Same fields as for a song being started, then at rest where it was left.
        self.begin_optimistic_playback_loading(Some(&current), None);
        self.clear_playback_loading();
        self.smtc.active = true;
        self.smtc.position_sec = position;
        self.playhead_anchor_sec = position;
        self.playhead_anchor_inst = Instant::now();
        self.lyrics_queue_version = self.lyrics_queue_version.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_that_met_a_busy_player_is_tried_again() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("saved_queue_busy");
        let path = crate::paths::playback_queue_path();
        let _ = native_player::stop_and_clear_timed(Duration::from_millis(400));
        let song = |id: &str| AgentTrackInput { id: id.into(), name: id.into(), ..Default::default() };
        assert!(native_player::restore_queue(native_player::QueueState {
            backend_tag: "local".to_string(),
            queue: vec![song("local:a"), song("local:b")],
            original_queue: Vec::new(),
            index: 1,
            position_sec: 61.0,
        }));
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::Local;
        ui.playing_backend = Some(PlaybackBackend::Local);
        ui.smtc.title = "local:b".to_string();
        let wait_for = |what: &dyn Fn() -> bool| {
            let since = Instant::now();
            while !what() && since.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
            what()
        };

        while crate::sync_guard::take_lock_fault_banner().is_some() {}
        let busy = native_player::hold_busy_for_test();
        ui.save_queue_if_changed();
        let failed = Arc::clone(&ui.queue_saver.failed);
        assert!(wait_for(&|| failed.load(Ordering::Acquire)));
        assert!(!path.exists());
        assert_eq!(crate::sync_guard::take_lock_fault_banner(), None, "the save is tried again");

        // Nothing changed since, yet the save is still due.
        drop(busy);
        ui.save_queue_if_changed();
        assert!(wait_for(&|| SavedQueue::read(&path).is_some()));
        let saved = SavedQueue::read(&path).unwrap();
        assert_eq!((saved.tracks.len(), saved.index), (2, 1));
        assert!(!failed.load(Ordering::Acquire));
        let _ = native_player::stop_and_clear_timed(Duration::from_millis(400));
    }
}
