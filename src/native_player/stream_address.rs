//! Where a song is streamed from. The addresses the music services hand out are refused after a
//! while, so a song that was paused for long, or a very large one, needs another in the middle.

use super::*;

/// Finds a new address for a song of the queue: `(backend_tag, track)`.
pub type StreamRenewCb = Arc<
    dyn Fn(String, AgentTrackInput) -> tokio::sync::oneshot::Receiver<ResolvedAudioStream>
        + Send
        + Sync,
>;

static RENEW_CB: RwLock<Option<StreamRenewCb>> = RwLock::new(None);

/// An address refused sooner than this is not refused for its age.
const SHORTEST_LIFE: Duration = Duration::from_secs(60);
const RENEW_TIMEOUT: Duration = Duration::from_secs(12);

pub fn set_stream_renew_callback(cb: StreamRenewCb) {
    *RENEW_CB.write().unwrap_or_else(|e| e.into_inner()) = Some(cb);
}

/// Statuses that a service answers an expired address with.
pub(super) fn is_refused_status(code: u16) -> bool {
    matches!(code, 401 | 403 | 404 | 410)
}

pub(super) struct RangeProxyConfig {
    pub(super) candidate_urls: Vec<String>,
    pub(super) referer: String,
    pub(super) cookie: Option<String>,
    pub(super) extra_headers: Vec<(String, String)>,
    pub(super) default_content_type: &'static str,
}

impl RangeProxyConfig {
    fn new(stream: &ResolvedAudioStream) -> Self {
        Self {
            candidate_urls: build_candidate_urls(stream),
            referer: stream.referer.clone(),
            cookie: stream.cookie.clone(),
            extra_headers: stream.extra_headers.clone(),
            default_content_type: range_proxy_ext_and_mime(stream).1,
        }
    }
}

pub(super) struct StreamAddress {
    current: Mutex<Arc<RangeProxyConfig>>,
    stream: ResolvedAudioStream,
    song: Mutex<Option<(String, AgentTrackInput)>>,
    renewed_at: tokio::sync::Mutex<Option<Instant>>,
}

impl StreamAddress {
    pub(super) fn new(stream: ResolvedAudioStream) -> Self {
        Self {
            current: Mutex::new(Arc::new(RangeProxyConfig::new(&stream))),
            stream,
            song: Mutex::new(None),
            renewed_at: tokio::sync::Mutex::new(None),
        }
    }

    pub(super) fn current(&self) -> Arc<RangeProxyConfig> {
        Arc::clone(&self.current.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Without a song there is nothing to look up again.
    pub(super) fn belongs_to(&self, backend_tag: &str, track: Option<&AgentTrackInput>) {
        *self.song.lock().unwrap_or_else(|e| e.into_inner()) =
            track.map(|t| (backend_tag.to_string(), t.clone()));
    }

    /// Replaces `refused`, once for all requests it was refused to. `false`: there is no other.
    pub(super) async fn renew(&self, refused: &Arc<RangeProxyConfig>) -> bool {
        let mut renewed_at = self.renewed_at.lock().await;
        if !Arc::ptr_eq(&self.current(), refused) {
            return true;
        }
        if renewed_at.is_some_and(|t| t.elapsed() < SHORTEST_LIFE) {
            return false;
        }
        let song = self.song.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let cb = RENEW_CB.read().unwrap_or_else(|e| e.into_inner()).clone();
        let (Some((tag, track)), Some(cb)) = (song, cb) else {
            return false;
        };
        *renewed_at = Some(Instant::now());
        let Ok(Ok(stream)) = tokio::time::timeout(RENEW_TIMEOUT, cb(tag, track)).await else {
            return false;
        };
        if !self.is_same_file(&stream) {
            return false;
        }
        let renewed = RangeProxyConfig::new(&stream);
        if renewed.candidate_urls.is_empty() || renewed.candidate_urls == refused.candidate_urls {
            return false;
        }
        crate::logger::info("playback", "stream address was refused; continuing with a new one");
        *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Arc::new(renewed);
        true
    }

    /// The parts of two files must never be mixed: another quality may be chosen by now, or the
    /// membership may be over.
    fn is_same_file(&self, other: &ResolvedAudioStream) -> bool {
        let s = &self.stream;
        s.file_ext == other.file_ext
            && s.codec == other.codec
            && s.quality_label == other.quality_label
            && s.nominal_bitrate_kbps == other.nominal_bitrate_kbps
            && s.is_trial == other.is_trial
    }
}
