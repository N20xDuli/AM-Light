//! From one song to the next: announces the coming song early enough to be looked up in advance,
//! and lets it open while the last moments of the current one are still being played.

use super::*;

/// How long before the end the next song is announced.
const ANNOUNCE_AHEAD_SEC: f64 = 20.0;
/// How much of a finished song may still be queued when the next one is started: about what a new
/// worker needs to open its file and the device.
pub(super) const START_NEXT_AHEAD_SEC: f64 = 0.25;
/// The new worker may fill its device buffer this long before the old song falls silent; the old
/// worker has long written its last frame by then.
const PREFILL_AHEAD: Duration = Duration::from_millis(60);

pub type NextSongCb = Arc<dyn Fn(String, AgentTrackInput, u64) + Send + Sync>;

static NEXT_SONG_CB: RwLock<Option<NextSongCb>> = RwLock::new(None);
/// When the song that just ended will have been heard to its last frame.
static HEARD_OUT_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// `cb(backend_tag, track, session)` runs once per song on the audio thread, shortly before the
/// song ends, with the song that will follow it.
pub fn set_next_song_callback(cb: NextSongCb) {
    *NEXT_SONG_CB.write().unwrap_or_else(|e| e.into_inner()) = Some(cb);
}

/// The queue entry that follows the current song on its own, if any.
fn next_index(g: &PlayerShared, repeat: RepeatMode, ui_picks_next: bool) -> Option<usize> {
    if g.stop_after_current || ui_picks_next || g.queue.is_empty() {
        return None;
    }
    match repeat {
        RepeatMode::One => Some(g.queue_index),
        _ if g.queue_index + 1 < g.queue.len() => Some(g.queue_index + 1),
        RepeatMode::All => Some(0),
        RepeatMode::Off => None,
    }
}

fn next_index_locked(g: &PlayerShared) -> Option<usize> {
    next_index(g, get_repeat_mode(), EXTERNAL_NEXT_PENDING.load(Ordering::Acquire))
}

/// The song is over soon, nobody paused or moved it, and another one follows.
pub(super) fn has_next(gen: u64) -> bool {
    PLAYER
        .lock_timeout(PLAYER_LOCK_TIMEOUT, "handover::has_next")
        .is_ok_and(|g| {
            PLAY_SESSION_GEN.load(Ordering::Acquire) == gen
                && !g.paused
                && g.pending_seek_sec.is_none()
                && next_index_locked(&g).is_some()
        })
}

/// Tells the app which song comes next once the current one nears its end.
pub(super) fn announce_when_near_end(gen: u64, pos_sec: f64, dur_sec: f64, done: &mut bool) {
    if *done || dur_sec <= 0.5 || pos_sec + ANNOUNCE_AHEAD_SEC < dur_sec {
        return;
    }
    let Ok(Some(g)) = PLAYER.try_lock_tracked("handover::announce_next") else {
        return;
    };
    *done = true;
    if PLAY_SESSION_GEN.load(Ordering::Acquire) != gen {
        return;
    }
    let next = next_index_locked(&g)
        .and_then(|i| g.queue.get(i))
        .map(|tr| (g.backend_tag.clone(), tr.clone()));
    drop(g);
    let cb = NEXT_SONG_CB.read().unwrap_or_else(|e| e.into_inner()).clone();
    if let (Some((tag, track)), Some(cb)) = (next, cb) {
        cb(tag, track, gen);
    }
}

pub(super) fn song_heard_out_in(left: Duration) {
    *HEARD_OUT_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + left);
}

/// The user acted (skip, stop, pause) while the end of the last song was still playing out; songs
/// that follow on their own do not count.
pub(super) fn user_took_over() -> bool {
    let cur = PLAY_SESSION_GEN.load(Ordering::Acquire);
    !is_auto_start(cur) || PAUSED_TRANSITION_GEN.load(Ordering::Acquire) == cur
}

/// Holds a song that follows on its own until the previous one has been heard out.
/// `prefill`: only until its device buffer may be filled.
pub(super) fn wait_for_previous_song(gen: u64, stop: &AtomicBool, prefill: bool) {
    if !is_auto_start(gen) {
        return;
    }
    let Some(mut until) = *HEARD_OUT_AT.lock().unwrap_or_else(|e| e.into_inner()) else {
        return;
    };
    if prefill {
        until -= PREFILL_AHEAD;
    }
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero()
            || stop.load(Ordering::Acquire)
            || PLAY_SESSION_GEN.load(Ordering::Acquire) != gen
        {
            return;
        }
        thread::sleep(left.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_index_follows_the_way_the_queue_ends() {
        let track = |id: &str| AgentTrackInput { id: id.to_string(), ..Default::default() };
        let mut g = PlayerShared {
            queue: vec![track("a"), track("b")],
            ..Default::default()
        };
        assert_eq!(next_index(&g, RepeatMode::Off, false), Some(1));
        assert_eq!(next_index(&g, RepeatMode::One, false), Some(0));
        assert_eq!(next_index(&g, RepeatMode::Off, true), None);
        g.queue_index = 1;
        assert_eq!(next_index(&g, RepeatMode::Off, false), None);
        assert_eq!(next_index(&g, RepeatMode::All, false), Some(0));
        g.stop_after_current = true;
        assert_eq!(next_index(&g, RepeatMode::All, false), None);
    }
}
