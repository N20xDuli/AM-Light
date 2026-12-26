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
/// The next song starts this long after the expected end at the latest, should the device never
/// report that it has taken all of the last one.
const LONGEST_OVERRUN: Duration = Duration::from_millis(100);

pub type NextSongCb = Arc<dyn Fn(String, AgentTrackInput, u64) + Send + Sync>;

static NEXT_SONG_CB: RwLock<Option<NextSongCb>> = RwLock::new(None);
static LAST_SONG: SongEnd = SongEnd::new();

/// The end of a song that another one follows. The device takes sound in whole periods, about
/// 10 ms, and a stream starts with one of them. So that the next song follows without a gap or an
/// overlap, it starts with the period that holds the last of this one, behind as much silence as
/// that lasts. A clock cannot tell the periods apart reliably; the worker of the old song sees them
/// in its device buffer.
struct SongEnd {
    state: Mutex<EndState>,
    changed: Condvar,
}

struct EndState {
    gen: u64,
    expected: Option<Instant>,
    /// Frames of the song in its last period, once all of it is in the device buffer.
    last_frames: Option<u32>,
    stage: Stage,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Stage {
    Playing,
    /// Only the last period is still to be taken.
    LastPeriod,
    HeardOut,
}

impl SongEnd {
    const fn new() -> Self {
        let state = EndState { gen: 0, expected: None, last_frames: None, stage: Stage::HeardOut };
        Self { state: Mutex::new(state), changed: Condvar::new() }
    }

    fn expect_in(&self, gen: u64, left: Duration) {
        let expected = Some(Instant::now() + left);
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) =
            EndState { gen, expected, last_frames: None, stage: Stage::Playing };
        self.changed.notify_all();
    }

    /// All of the song is in the device buffer, `left` frames of it still to be taken.
    fn note_left(&self, gen: u64, left: u32, period: u32) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.gen != gen || left == 0 || period == 0 {
            return;
        }
        st.last_frames.get_or_insert((left - 1) % period + 1);
        if left <= period && st.stage == Stage::Playing {
            st.stage = Stage::LastPeriod;
            self.changed.notify_all();
        }
    }

    fn reached(&self, gen: u64) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.gen == gen {
            st.stage = Stage::HeardOut;
            self.changed.notify_all();
        }
    }

    /// Waits for `stage`, but only until the time `latest` makes of the expected end.
    fn wait(&self, stage: Stage, latest: fn(Instant) -> Instant, given_up: impl Fn() -> bool) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while st.stage < stage {
            let until = st.expected.map(latest);
            let left = until.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
            if left.is_zero() || given_up() {
                return;
            }
            let step = left.min(Duration::from_millis(10));
            st = self.changed.wait_timeout(st, step).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Waits until the next song may fill its device buffer, and returns the silence to put first.
    /// Without one, the next song has to wait until this one is heard out.
    fn wait_to_fill(&self, given_up: impl Fn() -> bool) -> Option<u32> {
        self.wait(
            Stage::LastPeriod,
            |end| end.checked_sub(PREFILL_AHEAD).unwrap_or_else(Instant::now),
            given_up,
        );
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_frames.filter(|_| st.stage == Stage::Playing)
    }

    fn wait_to_start(&self, behind_silence: bool, given_up: impl Fn() -> bool) {
        let stage = if behind_silence { Stage::LastPeriod } else { Stage::HeardOut };
        self.wait(stage, |end| end + LONGEST_OVERRUN, given_up);
    }
}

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
                && !(g.backend_tag == "bilibili"
                    && super::BILI_VIDEO_STAGE_OPEN.load(Ordering::Acquire))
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

pub(super) fn expect_end_of_song(gen: u64, left: Duration) {
    LAST_SONG.expect_in(gen, left);
}

/// See [`SongEnd::note_left`].
pub(super) fn note_frames_left(gen: u64, left: u32, period: u32) {
    LAST_SONG.note_left(gen, left, period);
}

/// The device has taken the last of the song.
pub(super) fn song_heard_out(gen: u64) {
    LAST_SONG.reached(gen);
}

/// The user acted (skip, stop, pause) while the end of the last song was still playing out; songs
/// that follow on their own do not count.
pub(super) fn user_took_over() -> bool {
    let cur = PLAY_SESSION_GEN.load(Ordering::Acquire);
    !is_auto_start(cur)
        || PAUSED_TRANSITION_GEN.load(Ordering::Acquire) == cur
        || super::NATIVE_PAUSED.load(Ordering::Acquire)
}

/// Holds a song that follows on its own until it may fill its device buffer; returns the frames of
/// silence to put first, see [`SongEnd`].
pub(super) fn wait_to_fill(gen: u64, stop: &AtomicBool) -> Option<u32> {
    is_auto_start(gen).then(|| LAST_SONG.wait_to_fill(|| is_over(gen, stop))).flatten()
}

/// Holds a song that follows on its own until the previous one has been heard out, or with
/// `behind_silence` until only the period is left that its own silence covers.
pub(super) fn wait_for_previous_song(gen: u64, stop: &AtomicBool, behind_silence: bool) {
    if is_auto_start(gen) {
        LAST_SONG.wait_to_start(behind_silence, || is_over(gen, stop));
    }
}

pub(super) fn is_over(gen: u64, stop: &AtomicBool) -> bool {
    stop.load(Ordering::Acquire)
        || PLAY_SESSION_GEN.load(Ordering::Acquire) != gen
        || super::NATIVE_PAUSED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_song_starts_with_the_last_period_of_the_one_before() {
        let ms = Duration::from_millis;
        let end = SongEnd::new();
        let fill = || end.wait_to_fill(|| false);
        let start = |behind_silence| {
            let t = Instant::now();
            end.wait_to_start(behind_silence, || false);
            t.elapsed()
        };
        assert_eq!(fill(), None, "there was no song before");
        assert!(start(false) < ms(50));

        end.expect_in(7, ms(200));
        end.note_left(7, 480 * 9 + 137, 480);
        let t = Instant::now();
        assert_eq!(fill(), Some(137));
        assert!(t.elapsed() >= ms(100), "its buffer is filled shortly before");

        end.expect_in(7, ms(5000));
        let start_when = |behind_silence, signal: &(dyn Fn() + Sync)| {
            thread::scope(|s| {
                s.spawn(|| {
                    end.note_left(7, 480 + 137, 480);
                    end.note_left(6, 137, 480);
                    end.reached(6);
                    thread::sleep(ms(60));
                    signal();
                });
                assert!((ms(55)..ms(2000)).contains(&start(behind_silence)));
            });
        };
        start_when(true, &|| end.note_left(7, 137, 480));
        assert_eq!(fill(), None, "too late to put silence first");
        start_when(false, &|| end.reached(7));
        assert_eq!(fill(), None, "resumed in the middle of the song");
        assert!(start(false) < ms(50));

        end.expect_in(8, ms(200));
        end.note_left(8, 480 * 9, 480);
        assert_eq!(fill(), Some(480), "a full period is the last one too");
        end.expect_in(8, ms(20));
        assert!(start(false) >= ms(110), "the device may be late");
        end.expect_in(9, ms(5000));
        let t = Instant::now();
        end.wait_to_start(false, || true);
        assert!(t.elapsed() < ms(1000), "the user chose another song");
    }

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
