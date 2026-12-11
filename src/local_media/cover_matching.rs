use super::*;

// ============================================================================
// Album-Sibling Inheritance & Automatic Online Cover Matching + Disk Cache
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct LocalCoverCacheEntry {
    /// `Some(https_url)` on confident match; `None` on negative hit (suppressed until TTL).
    pub(super) url: Option<String>,
    /// Matched provider tag (`"itunes"`, `"netease"`, `"qq"`), empty for negative hit.
    #[serde(default)]
    pub(super) source: String,
    /// Unix seconds when this entry was recorded.
    pub(super) updated_at: u64,
    /// Unix seconds when this entry was last read/written (for bounded eviction).
    #[serde(default)]
    pub(super) last_used_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct LocalCoverCacheFile {
    pub(super) version: u32,
    pub(super) entries: HashMap<String, LocalCoverCacheEntry>,
}

#[derive(Default)]
pub(super) struct LocalCoverCacheState {
    pub(super) loaded: bool,
    pub(super) loaded_path: Option<PathBuf>,
    pub(super) file: LocalCoverCacheFile,
    /// Monotonic mutation counter (never reset, even across path switches) so the disk writer can
    /// reject any older snapshot that loses a race against a newer one.
    pub(super) generation: u64,
    /// In-memory entries differ from the last snapshot handed to the disk writer.
    pub(super) dirty: bool,
    /// A debounced background flush is already scheduled.
    pub(super) flush_pending: bool,
}

pub(super) static LOCAL_COVER_CACHE: Lazy<Mutex<LocalCoverCacheState>> =
    Lazy::new(|| Mutex::new(LocalCoverCacheState::default()));

/// Serializes `local_cover_cache.json` writes and records the newest generation persisted to disk,
/// so an older snapshot can NEVER overwrite a newer one (fixes the concurrent tmp+rename race).
pub(super) static LOCAL_COVER_CACHE_DISK_WRITE: Mutex<u64> = Mutex::new(0);

/// Number of actual `local_cover_cache.json` writes (observability + write-amplification tests).
pub(super) static LOCAL_COVER_CACHE_DISK_WRITES: AtomicU64 = AtomicU64::new(0);

/// Debounce window coalescing bursts of cover matches / negative misses into one disk write.
pub(super) const LOCAL_COVER_CACHE_FLUSH_DEBOUNCE: Duration = Duration::from_secs(2);

pub(super) static LOCAL_COVER_INFLIGHT: Lazy<Mutex<HashSet<String>>> =
    Lazy::new(|| Mutex::new(HashSet::new()));

/// In-memory cooldown (`lookup_key -> unix_secs`) for transient network timeouts/rate-limits so
/// flaky networks NEVER lock tracks into the persisted negative disk cache!
pub(super) static LOCAL_COVER_TRANSIENT_COOLDOWN: Lazy<Mutex<HashMap<String, u64>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub(super) static LOCAL_COVER_CACHE_LOADED_FAST: AtomicBool = AtomicBool::new(false);
pub(super) static LOCAL_COVER_CACHE_HAS_POSITIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn lookup_track_album_from_tag(track_id: &str) -> Option<bool> {
    let tid = track_id.trim();
    if tid.is_empty() {
        return None;
    }
    TRACK_RECORDS_BY_ID
        .read()
        .ok()
        .and_then(|g| g.get(tid).map(|r| r.album_from_tag))
}

#[cfg(test)]
pub(super) static TEST_COVER_CACHE_PATH_OVERRIDE: Lazy<Mutex<Option<PathBuf>>> =
    Lazy::new(|| Mutex::new(None));

/// Test-only: when `true`, puts against a test override path use the production debounced flush
/// instead of the synchronous write-through that legacy tests rely on.
#[cfg(test)]
pub(super) static TEST_COVER_CACHE_FORCE_DEBOUNCE: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn set_test_cover_cache_path_override(path: Option<PathBuf>) {
    if let Ok(mut g) = TEST_COVER_CACHE_PATH_OVERRIDE.lock() {
        *g = path;
    }
    LOCAL_COVER_CACHE_LOADED_FAST.store(false, Ordering::Release);
    LOCAL_COVER_CACHE_HAS_POSITIVE.store(false, Ordering::Release);
    if let Ok(mut st) = LOCAL_COVER_CACHE.lock() {
        st.loaded = false;
        st.loaded_path = None;
        st.file = LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
        st.dirty = false;
        st.flush_pending = false;
    }
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        cd.clear();
    }
}

pub(super) fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn local_cover_cache_path() -> Option<PathBuf> {
    #[cfg(test)]
    if let Ok(g) = TEST_COVER_CACHE_PATH_OVERRIDE.lock() {
        if let Some(ref custom) = *g {
            return Some(custom.clone());
        }
    }
    if is_test_sandbox() {
        return None;
    }
    crate::paths::local_cover_cache_path()
}

pub(super) fn load_cover_cache_file_from_path(path: &Path) -> LocalCoverCacheFile {
    let Ok(text) = fs::read_to_string(path) else {
        return LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        };
    };
    match serde_json::from_str::<LocalCoverCacheFile>(&text) {
        Ok(cf) if cf.version == LOCAL_COVER_CACHE_VERSION => cf,
        _ => LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        },
    }
}

pub(super) fn save_cover_cache_file_to_path(path: &Path, cache: &LocalCoverCacheFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(cache)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        "local_cover_cache.{}.{seq}.tmp",
        std::process::id()
    ));
    fs::write(&tmp, json.as_bytes())?;
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = fs::remove_file(path);
            let res = fs::rename(&tmp, path);
            if res.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            res
        }
    }
}

pub(super) fn prune_cover_cache_entries(cache: &mut LocalCoverCacheFile, now_secs: u64, max_entries: usize) {
    // 1. Evict expired negative hits and expired positive hits first
    cache.entries.retain(|_, e| {
        let ttl = if e.url.is_some() {
            LOCAL_COVER_POSITIVE_TTL_SECS
        } else {
            LOCAL_COVER_NEGATIVE_TTL_SECS
        };
        now_secs.saturating_sub(e.updated_at) <= ttl
    });

    // 2. Enforce bounded capacity by dropping negative hits first, then oldest `last_used_at`
    if cache.entries.len() <= max_entries {
        return;
    }
    let mut order: Vec<(String, bool, u64)> = cache
        .entries
        .iter()
        .map(|(k, v)| (k.clone(), v.url.is_some(), v.last_used_at.max(v.updated_at)))
        .collect();
    // Sort evictable entries first: negative hits before positive hits, oldest before newest
    order.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
    let to_drop = cache.entries.len().saturating_sub(max_entries);
    for (k, _, _) in order.into_iter().take(to_drop) {
        cache.entries.remove(&k);
    }
}

pub(super) fn ensure_cover_cache_loaded(state: &mut LocalCoverCacheState) {
    let target = local_cover_cache_path();
    if state.loaded && state.loaded_path == target {
        return;
    }
    // The backing path only changes in tests (override switches); unflushed state of the previous
    // path is intentionally discarded with it, exactly like the in-memory entries.
    state.dirty = false;
    state.file = target
        .as_deref()
        .map(load_cover_cache_file_from_path)
        .unwrap_or_else(|| LocalCoverCacheFile {
            version: LOCAL_COVER_CACHE_VERSION,
            entries: HashMap::new(),
        });
    let has_pos = state.file.entries.values().any(|e| e.url.is_some());
    LOCAL_COVER_CACHE_HAS_POSITIVE.store(has_pos, Ordering::Release);
    LOCAL_COVER_CACHE_LOADED_FAST.store(true, Ordering::Release);
    state.loaded = true;
    state.loaded_path = target;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CoverCacheLookup {
    Hit(String),
    NegativeFresh,
    Miss,
}

pub(super) fn cover_cache_get_at(key: &str, now_secs: u64) -> CoverCacheLookup {
    let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
        return CoverCacheLookup::Miss;
    };
    ensure_cover_cache_loaded(&mut state);
    let Some(entry) = state.file.entries.get_mut(key) else {
        return CoverCacheLookup::Miss;
    };
    let age = now_secs.saturating_sub(entry.updated_at);
    match &entry.url {
        Some(url) if age <= LOCAL_COVER_POSITIVE_TTL_SECS && is_valid_online_cover_url(url) => {
            entry.last_used_at = now_secs;
            CoverCacheLookup::Hit(url.clone())
        }
        None if age <= LOCAL_COVER_NEGATIVE_TTL_SECS => {
            entry.last_used_at = now_secs;
            CoverCacheLookup::NegativeFresh
        }
        _ => {
            state.file.entries.remove(key);
            CoverCacheLookup::Miss
        }
    }
}

pub(super) fn cover_cache_put_at(key: String, url: Option<String>, source: &str, now_secs: u64) {
    {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return;
        };
        ensure_cover_cache_loaded(&mut state);
        state.file.version = LOCAL_COVER_CACHE_VERSION;
        if url.is_some() {
            LOCAL_COVER_CACHE_HAS_POSITIVE.store(true, Ordering::Release);
        }
        state.file.entries.insert(
            key,
            LocalCoverCacheEntry {
                url,
                source: source.to_string(),
                updated_at: now_secs,
                last_used_at: now_secs,
            },
        );
        prune_cover_cache_entries(&mut state.file, now_secs, LOCAL_COVER_CACHE_MAX_ENTRIES);
        mark_cover_cache_dirty(&mut state);
    }
    schedule_or_flush_cover_cache();
}

/// Bumps the monotonic generation and marks the in-memory cache as needing a disk flush.
pub(super) fn mark_cover_cache_dirty(state: &mut LocalCoverCacheState) {
    state.generation = state.generation.wrapping_add(1);
    state.dirty = true;
}

/// Writes `cache` to `path` under the disk write lock, skipping the write entirely when a snapshot
/// with an equal or newer `generation` has already been persisted. Returns `Ok(true)` if written.
#[cfg(test)]
pub(super) fn write_cover_cache_snapshot(
    path: &Path,
    cache: &LocalCoverCacheFile,
    generation: u64,
) -> std::io::Result<bool> {
    let mut last_written = LOCAL_COVER_CACHE_DISK_WRITE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_cover_cache_snapshot_locked(&mut last_written, path, cache, generation)
}

fn write_cover_cache_snapshot_locked(
    last_written: &mut u64,
    path: &Path,
    cache: &LocalCoverCacheFile,
    generation: u64,
) -> std::io::Result<bool> {
    if generation <= *last_written {
        return Ok(false);
    }
    save_cover_cache_file_to_path(path, cache)?;
    *last_written = generation;
    LOCAL_COVER_CACHE_DISK_WRITES.fetch_add(1, Ordering::Relaxed);
    Ok(true)
}

/// Synchronously persists the in-memory cover cache if (and only if) it is dirty. Safe to call from
/// any thread (never from a Tokio async worker in hot paths; use `spawn_blocking`). Returns
/// `Ok(true)` when a snapshot was written.
///
/// Lock order is ALWAYS disk-write lock -> state lock (state is held only to clone the snapshot), so
/// when this returns, any snapshot taken by a concurrent flusher has also hit the disk.
pub(super) fn flush_cover_cache_inner(
    expected_path: Option<&Path>,
    from_timer: bool,
) -> std::io::Result<bool> {
    let mut last_written = LOCAL_COVER_CACHE_DISK_WRITE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (path, snapshot, gen) = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return Ok(false);
        };
        let Some(path) = state.loaded_path.clone() else {
            state.dirty = false;
            if from_timer {
                state.flush_pending = false;
            }
            return Ok(false);
        };
        if expected_path.is_some_and(|p| p != path.as_path()) {
            // Belongs to another cache path (e.g. a previous test override): leave active state intact.
            return Ok(false);
        }
        if from_timer {
            state.flush_pending = false;
        }
        if !state.dirty {
            return Ok(false);
        }
        state.dirty = false;
        (path, state.file.clone(), state.generation)
    };
    match write_cover_cache_snapshot_locked(&mut last_written, &path, &snapshot, gen) {
        Ok(written) => Ok(written),
        Err(e) => {
            // Re-arm so the next put / explicit flush retries instead of losing these entries.
            if let Ok(mut state) = LOCAL_COVER_CACHE.lock() {
                if state.loaded_path.as_deref() == Some(path.as_path()) {
                    state.dirty = true;
                }
            }
            Err(e)
        }
    }
}

/// Synchronously flushes pending cover-cache updates for the active cache path (call at the end of
/// batch cover matching and on shutdown so zero matches are lost).
pub fn flush_cover_cache_now() -> bool {
    flush_cover_cache_inner(None, false).unwrap_or(false)
}

/// Synchronously flushes pending cover-cache updates only if `path` is the active cache file.
pub fn flush_cover_cache_at(path: &Path) -> bool {
    flush_cover_cache_inner(Some(path), false).unwrap_or(false)
}

/// Returns `true` when in-memory cover-cache changes have not been handed to the disk writer yet.
pub(super) fn cover_cache_is_dirty() -> bool {
    LOCAL_COVER_CACHE.lock().map(|s| s.dirty).unwrap_or(false)
}

/// Test override paths keep the legacy synchronous write-through (existing tests assert the file
/// exists right after a put); the production path always debounces.
fn cover_cache_write_through() -> bool {
    #[cfg(test)]
    {
        !TEST_COVER_CACHE_FORCE_DEBOUNCE.load(Ordering::Acquire)
            && TEST_COVER_CACHE_PATH_OVERRIDE
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false)
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Schedules ONE debounced background flush (dedicated thread, never a Tokio async worker) for a
/// burst of puts, or writes through synchronously for test override paths.
pub(super) fn schedule_or_flush_cover_cache() {
    if cover_cache_write_through() {
        let _ = flush_cover_cache_inner(None, false);
        return;
    }
    let timer_path = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return;
        };
        if !state.dirty || state.flush_pending {
            return;
        }
        let Some(path) = state.loaded_path.clone() else {
            return;
        };
        state.flush_pending = true;
        path
    };
    let spawned = std::thread::Builder::new()
        .name("am-cover-cache-flush".to_string())
        .spawn(move || {
            std::thread::sleep(LOCAL_COVER_CACHE_FLUSH_DEBOUNCE);
            let _ = flush_cover_cache_inner(Some(&timer_path), true);
        });
    if spawned.is_err() {
        // Could not spawn a timer thread: leave it dirty for the next explicit flush.
        if let Ok(mut state) = LOCAL_COVER_CACHE.lock() {
            state.flush_pending = false;
        }
    }
}

/// Removes any persisted negative (or positive) cache entry and transient cooldown for a track so
/// the user can manually force a fresh online cover match.
pub fn clear_cover_cache_for_track(
    title: &str,
    artist: &str,
    album: &str,
    track_id: Option<&str>,
) {
    let album_from_tag = track_id
        .and_then(lookup_track_album_from_tag)
        .unwrap_or(true);
    let mut keys = Vec::new();
    if let Some(k) = make_online_cover_lookup_key_ex(title, artist, album, album_from_tag) {
        keys.push(k);
    }
    if let Some(k) = make_online_cover_lookup_key_ex(title, artist, "", false) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    if keys.is_empty() {
        return;
    }
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        for k in &keys {
            cd.remove(k);
        }
    }
    {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return;
        };
        ensure_cover_cache_loaded(&mut state);
        let mut changed = false;
        for k in &keys {
            if state.file.entries.remove(k).is_some() {
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let has_pos = state.file.entries.values().any(|e| e.url.is_some());
        LOCAL_COVER_CACHE_HAS_POSITIVE.store(has_pos, Ordering::Release);
        mark_cover_cache_dirty(&mut state);
    }
    // Explicit user action: persist immediately (generation-guarded, never races newer snapshots).
    let _ = flush_cover_cache_inner(None, false);
}

/// Clears all negative cover cache entries and transient cooldowns so coverless tracks can be
/// re-queried immediately (e.g. when the user clicks "重新匹配封面" in Local Music).
pub fn clear_negative_cover_cache() -> usize {
    if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
        cd.clear();
    }
    let removed = {
        let Ok(mut state) = LOCAL_COVER_CACHE.lock() else {
            return 0;
        };
        ensure_cover_cache_loaded(&mut state);
        let before = state.file.entries.len();
        state.file.entries.retain(|_, e| e.url.is_some());
        let removed = before.saturating_sub(state.file.entries.len());
        if removed > 0 {
            mark_cover_cache_dirty(&mut state);
        }
        removed
    };
    if removed > 0 {
        // Explicit user action: persist immediately (generation-guarded).
        let _ = flush_cover_cache_inner(None, false);
    }
    removed
}

pub(crate) fn is_generic_album_name(album: &str) -> bool {
    let norm = album.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    matches!(
        norm.as_str(),
        "未知专辑"
            | "未知專輯"
            | "unknown album"
            | "unknown"
            | "music"
            | "my music"
            | "songs"
            | "song"
            | "downloads"
            | "download"
            | "desktop"
            | "audio"
            | "tracks"
            | "singles"
            | "single"
            | "misc"
            | "other"
            | "default"
            | "playlists"
            | "playlist"
            | "favorites"
            | "favorite"
            | "favourites"
            | "liked"
            | "flac"
            | "mp3"
            | "wav"
            | "lossless"
            | "hires"
            | "hi-res"
            | "cloudmusic"
            | "qqmusic"
            | "qqmusicdownload"
            | "kwdownload"
            | "kgmusic"
            | "new folder"
            | "新建文件夹"
            | "本地音乐"
            | "本地音樂"
            | "我的音乐"
            | "我的音樂"
            | "我喜欢的音乐"
            | "我喜歡的音樂"
            | "本地下载"
            | "桌面"
            | "音乐"
            | "音樂"
            | "歌曲"
            | "下载"
            | "下載"
            | "无损"
            | "無損"
            | "无损音乐"
            | "精选"
            | "合集"
            | "歌单"
            | "默认"
            | "根目录"
    )
}

pub(crate) fn is_unknown_artist_name(artist: &str) -> bool {
    let norm = artist.trim().to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    matches!(
        norm.as_str(),
        "未知艺人"
            | "未知藝人"
            | "未知歌手"
            | "unknown artist"
            | "unknown"
            | "various artists"
            | "various"
            | "va"
            | "v.a."
            | "群星"
            | "合辑"
            | "合輯"
    )
}

pub(super) fn normalize_cover_match_token(raw: &str) -> String {
    let simp = crate::lyrics::trad_to_simp(raw);
    let mut out = String::with_capacity(simp.len());
    for ch in simp.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32((ch as u32) - 0xFEE0).unwrap_or(ch),
            '【' => '[',
            '】' => ']',
            '’' | '‘' => '\'',
            '“' | '”' => '"',
            '–' | '—' => '-',
            other => other,
        };
        if mapped.is_alphanumeric() {
            for lc in mapped.to_lowercase() {
                out.push(lc);
            }
        }
    }
    out
}

/// Propagates covers from tracks that have artwork to coverless sibling tracks in the same album.
/// Safely avoids cross-contaminating unrelated loose singles in generic folders (`Music`/`Downloads`).
pub(super) fn inherit_album_sibling_artwork(records: &mut [TrackRecord]) -> usize {
    let mut by_album_artist: HashMap<(String, String), String> = HashMap::new();
    let mut by_tagged_album: HashMap<String, String> = HashMap::new();
    let mut by_folder_album: HashMap<(String, String), String> = HashMap::new();

    for rec in records.iter() {
        let Some(ref art) = rec.track.artwork_url else {
            continue;
        };
        let alb_raw = rec.track.album_name.trim();
        if is_generic_album_name(alb_raw) {
            continue;
        }
        let alb_norm = normalize_cover_match_token(alb_raw);
        if alb_norm.is_empty() {
            continue;
        }
        let art_raw = rec.track.artist_name.trim();
        if !is_unknown_artist_name(art_raw) {
            let art_norm = normalize_cover_match_token(art_raw);
            if !art_norm.is_empty() {
                by_album_artist
                    .entry((alb_norm.clone(), art_norm))
                    .or_insert_with(|| art.clone());
            }
        }
        if rec.album_from_tag {
            by_tagged_album
                .entry(alb_norm.clone())
                .or_insert_with(|| art.clone());
        }
        if !rec.folder_id.is_empty() && (rec.album_from_tag || !is_unknown_artist_name(art_raw)) {
            by_folder_album
                .entry((rec.folder_id.clone(), alb_norm))
                .or_insert_with(|| art.clone());
        }
    }

    let mut inherited = 0usize;
    for rec in records.iter_mut() {
        if rec.track.artwork_url.is_some() {
            continue;
        }
        let alb_raw = rec.track.album_name.trim();
        if is_generic_album_name(alb_raw) {
            continue;
        }
        let alb_norm = normalize_cover_match_token(alb_raw);
        if alb_norm.is_empty() {
            continue;
        }
        let art_raw = rec.track.artist_name.trim();
        let art_norm = if is_unknown_artist_name(art_raw) {
            String::new()
        } else {
            normalize_cover_match_token(art_raw)
        };

        let found = (!art_norm.is_empty())
            .then(|| by_album_artist.get(&(alb_norm.clone(), art_norm)).cloned())
            .flatten()
            .or_else(|| {
                rec.album_from_tag
                    .then(|| by_tagged_album.get(&alb_norm).cloned())
                    .flatten()
            })
            .or_else(|| {
                (rec.album_from_tag && !rec.folder_id.is_empty())
                    .then(|| by_folder_album.get(&(rec.folder_id.clone(), alb_norm)).cloned())
                    .flatten()
            });

        if let Some(url) = found {
            rec.track.artwork_url = Some(url);
            store_track_record(rec);
            inherited += 1;
        }
    }
    inherited
}

/// Cleans audio format/quality noise (`[FLAC]`, `(Hi-Res)`, `320kbps`, trailing `.flac`, leading track
/// numbers) from local track metadata while preserving musical edition tags (`Live`, `Remix`, `Acoustic`, etc.).
pub(super) fn clean_cover_query_text(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return s;
    }
    // Strip trailing audio extension if leaked into title
    let lower = s.to_ascii_lowercase();
    for ext in LOCAL_AUDIO_EXTENSIONS {
        let dot_ext = format!(".{ext}");
        if lower.ends_with(&dot_ext) && s.len() > dot_ext.len() + 1 {
            s.truncate(s.len() - dot_ext.len());
            break;
        }
    }
    // Strip ONLY explicit leading track-number prefixes (`01. `, `01 - `, `01_`, `01、`, `[01] `)
    // without eating legitimate numeric titles (`"21 Guns"`, `"1989"`) or discarding `"Artist - "`.
    let (track_no, stripped_title) = strip_leading_track_number(&s);
    if track_no.is_some() && !stripped_title.is_empty() && stripped_title != "未知曲目" {
        s = stripped_title.to_string();
    }

    // Strip quality-only bracketed tags without stripping Live/Remix/Acoustic/OST markers
    const QUALITY_NOISE: &[&str] = &[
        "flac",
        "alac",
        "wav",
        "mp3",
        "aac",
        "mqa",
        "dsd",
        "hi-res",
        "hires",
        "lossless",
        "320k",
        "320kbps",
        "128k",
        "24bit",
        "16bit",
        "96khz",
        "48khz",
        "44.1khz",
        "sq",
        "hq",
        "hr",
        "无损",
        "高解析度",
        "母带",
    ];
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let open = chars[i];
        let close = match open {
            '[' => Some(']'),
            '(' => Some(')'),
            '【' => Some('】'),
            '（' => Some('）'),
            _ => None,
        };
        if let Some(cl) = close {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == cl) {
                let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let inner_low = inner.trim().to_ascii_lowercase();
                let is_noise = !inner_low.is_empty()
                    && inner_low
                        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '.')
                        .filter(|t| !t.is_empty())
                        .all(|tok| QUALITY_NOISE.iter().any(|&q| tok == q || tok.ends_with("kbps") || tok.ends_with("khz")));
                if is_noise {
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        out.push(open);
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn clean_local_query_text(raw: &str) -> String {
    clean_cover_query_text(raw)
}

pub(super) fn primary_artist_token(artist: &str) -> String {
    let cleaned = artist.trim();
    if is_unknown_artist_name(cleaned) {
        return String::new();
    }
    cleaned
        .split(&['/', ',', '&', '、', '，', ';'][..])
        .next()
        .unwrap_or(cleaned)
        .trim()
        .to_string()
}

/// Computes the deduplication cache key for online cover lookups:
/// - Tracks with a real (non-generic, tag-derived) album and known artist share key `alb:{album}|{artist}`
///   so an entire coverless album only makes 1 online lookup instead of N.
/// - Loose singles / folder-derived album fallbacks (`album_from_tag == false`) use `trk:{title}|{artist}`
///   so unrelated songs in a custom folder like `华语金曲` NEVER collide onto one album cover!
/// - Returns `None` for unsearchable/placeholder or non-music (ASMR/white-noise) items.
pub(super) fn make_online_cover_lookup_key_ex(
    title: &str,
    artist: &str,
    album: &str,
    album_from_tag: bool,
) -> Option<String> {
    let clean_title = clean_cover_query_text(title);
    let clean_album = if album_from_tag {
        clean_cover_query_text(album)
    } else {
        String::new()
    };
    let clean_artist = primary_artist_token(artist);

    if crate::lyrics::is_non_music_bili_audio(&clean_title, &clean_album) {
        return None;
    }

    let norm_title = normalize_cover_match_token(&clean_title);
    let norm_album = if is_generic_album_name(&clean_album) {
        String::new()
    } else {
        normalize_cover_match_token(&clean_album)
    };
    let norm_artist = normalize_cover_match_token(&clean_artist);

    // Reject placeholder-only titles like "track01", "audio1", "未知曲目"
    if norm_title.is_empty() && norm_album.is_empty() {
        return None;
    }
    if norm_title == "未知曲目" && norm_album.is_empty() {
        return None;
    }
    if norm_album.is_empty() && norm_artist.is_empty() && norm_title.chars().count() < 2 {
        return None;
    }

    if !norm_album.is_empty() && !norm_artist.is_empty() {
        Some(format!("alb:{norm_album}|{norm_artist}"))
    } else if !norm_title.is_empty() {
        Some(format!("trk:{norm_title}|{norm_artist}"))
    } else {
        Some(format!("alb:{norm_album}|"))
    }
}

#[cfg(test)]
pub(super) fn make_online_cover_lookup_key(title: &str, artist: &str, album: &str) -> Option<String> {
    make_online_cover_lookup_key_ex(title, artist, album, true)
}

/// Upscales iTunes / Apple Music artwork thumbnail URLs (`100x100bb.jpg`, `60x60bb-85.jpg`, etc.)
/// to crisp `600x600bb.jpg` HTTPS URLs.
pub fn upscale_itunes_artwork_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let https = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    let Some(last_slash) = https.rfind('/') else {
        return https;
    };
    let filename = &https[last_slash + 1..];
    let fname_low = filename.to_ascii_lowercase();
    if let Some(bb_pos) = fname_low.find("bb") {
        let dims = &fname_low[..bb_pos];
        if let Some((w, h)) = dims.split_once('x') {
            if !w.is_empty()
                && !h.is_empty()
                && w.bytes().all(|b| b.is_ascii_digit())
                && h.bytes().all(|b| b.is_ascii_digit())
            {
                let ext_ok = fname_low.ends_with(".jpg")
                    || fname_low.ends_with(".jpeg")
                    || fname_low.ends_with(".png")
                    || fname_low.ends_with(".webp");
                if ext_ok {
                    return format!("{}/600x600bb.jpg", &https[..last_slash]);
                }
            }
        }
    }
    https
}

pub(super) fn normalize_online_cover_url(raw: &str, provider: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut url = if provider == "itunes" {
        upscale_itunes_artwork_url(trimmed)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    if provider == "netease" && url.contains("music.126.net") && !url.contains('?') {
        url.push_str("?param=600y600");
    }
    if is_valid_online_cover_url(&url) {
        Some(url)
    } else {
        None
    }
}

pub(super) fn is_valid_online_cover_url(raw: &str) -> bool {
    let t = raw.trim();
    if !(t.starts_with("https://") || t.starts_with("http://")) {
        return false;
    }
    let low = t.to_ascii_lowercase();
    // Reject known QQ Music / NetEase placeholder artwork URLs
    if low.contains("000mkmni19clkg")
        || low.contains("109951165439977613")
        || low.contains("default_album")
        || low.contains("no_cover")
    {
        return false;
    }
    true
}

pub(super) fn split_artist_parts(artist: &str) -> Vec<String> {
    artist
        .split(&['/', ',', '&', '、', '，', ';'][..])
        .flat_map(|seg| seg.split(" feat. "))
        .flat_map(|seg| seg.split(" ft. "))
        .flat_map(|seg| seg.split(" Feat. "))
        .flat_map(|seg| seg.split(" FT. "))
        .map(normalize_cover_match_token)
        .filter(|s| !s.is_empty())
        .collect()
}

pub(super) fn artists_strictly_match(query_artist: &str, cand_artist: &str) -> bool {
    let qa = normalize_cover_match_token(query_artist);
    let ca = normalize_cover_match_token(cand_artist);
    if qa.is_empty() || ca.is_empty() {
        return false;
    }
    if qa == ca || (qa.chars().count() >= 2 && (ca.contains(&qa) || qa.contains(&ca))) {
        return true;
    }
    let q_parts = split_artist_parts(query_artist);
    let c_parts = split_artist_parts(cand_artist);
    q_parts.iter().any(|qp| {
        c_parts.iter().any(|cp| {
            cp == qp || (qp.chars().count() >= 2 && cp.chars().count() >= 2 && (cp.contains(qp) || qp.contains(cp)))
        })
    })
}

pub(super) fn albums_closely_match(query_album: &str, cand_album: &str) -> bool {
    if is_generic_album_name(query_album) || is_generic_album_name(cand_album) {
        return false;
    }
    let qa = normalize_cover_match_token(query_album);
    let ca = normalize_cover_match_token(cand_album);
    if qa.is_empty() || ca.is_empty() {
        return false;
    }
    if qa == ca {
        return true;
    }
    let min_l = qa.chars().count().min(ca.chars().count());
    let max_l = qa.chars().count().max(ca.chars().count()).max(1);
    min_l >= 2 && (ca.contains(&qa) || qa.contains(&ca)) && (min_l as f32 / max_l as f32) >= 0.55
}

/// Strictly scores an online song candidate for local artwork matching.
/// Returns `0.0` when artist/title/URL validation fails so wrong covers are never attached.
pub(super) fn score_online_cover_candidate(
    query_title: &str,
    query_artist: &str,
    query_album: &str,
    query_dur: f64,
    cand_title: &str,
    cand_artist: &str,
    cand_album: &str,
    cand_dur: f64,
    cand_artwork_url: &str,
) -> f32 {
    if !is_valid_online_cover_url(cand_artwork_url) {
        return 0.0;
    }
    let clean_qt = clean_cover_query_text(query_title);
    let clean_qa = if is_unknown_artist_name(query_artist) {
        String::new()
    } else {
        query_artist.trim().to_string()
    };
    let clean_qalb = if is_generic_album_name(query_album) {
        String::new()
    } else {
        clean_cover_query_text(query_album)
    };

    let qt_norm = normalize_cover_match_token(&clean_qt);
    let ct_norm = normalize_cover_match_token(cand_title);
    if qt_norm.is_empty() || ct_norm.is_empty() {
        return 0.0;
    }

    let has_query_artist = !clean_qa.is_empty();
    if has_query_artist && !artists_strictly_match(&clean_qa, cand_artist) {
        // Hard reject wrong artist even if the song title is identical
        return 0.0;
    }

    let base = crate::backends::match_track_score(
        &clean_qt,
        &clean_qa,
        query_dur,
        cand_title,
        cand_artist,
        cand_dur,
    );

    let album_match = albums_closely_match(&clean_qalb, cand_album);
    let title_exact = qt_norm == ct_norm;
    let title_close = title_exact || ct_norm.contains(&qt_norm) || qt_norm.contains(&ct_norm);

    // Reject weak/unrelated title hits unless same artist + same exact album
    if !title_close && !(has_query_artist && album_match) {
        return 0.0;
    }

    let mut final_score = base + if album_match { 0.14 } else { 0.0 };

    // Without a known artist, require exact title PLUS either album match or close duration (<= 5s)
    if !has_query_artist {
        let dur_close = query_dur > 10.0 && cand_dur > 10.0 && (query_dur - cand_dur).abs() <= 5.0;
        if !(title_exact && (album_match || dur_close)) {
            return 0.0;
        }
        if final_score < ONLINE_COVER_MATCH_NO_ARTIST_THRESHOLD {
            return 0.0;
        }
        return final_score.clamp(0.0, 1.25);
    }

    if final_score < ONLINE_COVER_MATCH_THRESHOLD {
        final_score = 0.0;
    }
    final_score.clamp(0.0, 1.25)
}

/// Strictly scores an online album-level candidate (used for iTunes `entity=album` fallback).
pub(super) fn score_online_album_cover_candidate(
    query_album: &str,
    query_artist: &str,
    cand_album: &str,
    cand_artist: &str,
    cand_artwork_url: &str,
) -> f32 {
    if !is_valid_online_cover_url(cand_artwork_url)
        || is_generic_album_name(query_album)
        || is_unknown_artist_name(query_artist)
    {
        return 0.0;
    }
    if !artists_strictly_match(query_artist, cand_artist) {
        return 0.0;
    }
    let qa = normalize_cover_match_token(&clean_cover_query_text(query_album));
    let ca = normalize_cover_match_token(cand_album);
    if qa.is_empty() || ca.is_empty() {
        return 0.0;
    }
    let score = if qa == ca {
        0.95
    } else if albums_closely_match(query_album, cand_album) {
        0.84
    } else {
        0.0
    };
    if score >= ONLINE_COVER_ALBUM_MATCH_THRESHOLD {
        score
    } else {
        0.0
    }
}

pub(super) fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || ('\u{3040}'..='\u{30FF}').contains(&c))
}

#[derive(Clone, Debug)]
pub(super) enum CoverProviderOutcome {
    Found {
        url: String,
        score: f32,
        source: &'static str,
    },
    ConfirmedMiss,
    TransientError,
}

pub(super) fn pick_best_cover_outcome(
    a: CoverProviderOutcome,
    b: CoverProviderOutcome,
) -> (Option<(String, &'static str)>, usize) {
    let mut confirmed_misses = 0usize;
    let mut best: Option<(f32, String, &'static str)> = None;
    for out in [a, b] {
        match out {
            CoverProviderOutcome::Found { url, score, source } => {
                if best.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
                    best = Some((score, url, source));
                }
            }
            CoverProviderOutcome::ConfirmedMiss => {
                confirmed_misses += 1;
            }
            CoverProviderOutcome::TransientError => {}
        }
    }
    (best.map(|(_, u, s)| (u, s)), confirmed_misses)
}

pub(super) async fn search_itunes_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    let clean_alb = if is_generic_album_name(album) {
        String::new()
    } else {
        clean_cover_query_text(album)
    };
    let primary_art = primary_artist_token(artist);
    let country = if contains_cjk(&clean_t) || contains_cjk(&primary_art) || contains_cjk(&clean_alb)
    {
        "CN"
    } else {
        "US"
    };
    let mut had_ok_response = false;

    // 1. Song search (`entity=song&limit=8`, crisp 3.5s timeout so slow CN routes never stall!)
    if !clean_t.is_empty() {
        let term = if primary_art.is_empty() {
            clean_t.clone()
        } else {
            format!("{clean_t} {primary_art}")
        };
        let enc: String = utf8_percent_encode(&term, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://itunes.apple.com/search?term={enc}&entity=song&limit=8&country={country}"
        );
        if let Ok(resp) = LOCAL_HTTP
            .get(&url)
            .timeout(Duration::from_millis(3500))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    had_ok_response = true;
                    if let Some(arr) = json.get("results").and_then(Value::as_array) {
                        let mut best: Option<(f32, String)> = None;
                        for item in arr {
                            let c_title = item
                                .get("trackName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_artist = item
                                .get("artistName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_album = item
                                .get("collectionName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_dur = item
                                .get("trackTimeMillis")
                                .and_then(Value::as_f64)
                                .map(|ms| ms / 1000.0)
                                .unwrap_or(0.0);
                            let raw_art = item
                                .get("artworkUrl100")
                                .or_else(|| item.get("artworkUrl60"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let Some(up_art) = normalize_online_cover_url(raw_art, "itunes") else {
                                continue;
                            };
                            let sc = score_online_cover_candidate(
                                &clean_t,
                                artist,
                                &clean_alb,
                                duration_sec,
                                c_title,
                                c_artist,
                                c_album,
                                c_dur,
                                &up_art,
                            );
                            if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
                                best = Some((sc, up_art));
                            }
                        }
                        if let Some((score, best_url)) = best {
                            return CoverProviderOutcome::Found {
                                url: best_url,
                                score,
                                source: "itunes",
                            };
                        }
                    }
                }
            }
        }
    }

    // 2. Album search fallback (`entity=album&limit=5`) when real album + artist are known
    if !clean_alb.is_empty() && !primary_art.is_empty() {
        let term = format!("{clean_alb} {primary_art}");
        let enc: String = utf8_percent_encode(&term, NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://itunes.apple.com/search?term={enc}&entity=album&limit=5&country={country}"
        );
        if let Ok(resp) = LOCAL_HTTP
            .get(&url)
            .timeout(Duration::from_millis(3500))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    had_ok_response = true;
                    if let Some(arr) = json.get("results").and_then(Value::as_array) {
                        let mut best: Option<(f32, String)> = None;
                        for item in arr {
                            let c_album = item
                                .get("collectionName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let c_artist = item
                                .get("artistName")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let raw_art = item
                                .get("artworkUrl100")
                                .or_else(|| item.get("artworkUrl60"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let Some(up_art) = normalize_online_cover_url(raw_art, "itunes") else {
                                continue;
                            };
                            let sc = score_online_album_cover_candidate(
                                &clean_alb,
                                artist,
                                c_album,
                                c_artist,
                                &up_art,
                            );
                            if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
                                best = Some((sc, up_art));
                            }
                        }
                        if let Some((score, best_url)) = best {
                            return CoverProviderOutcome::Found {
                                url: best_url,
                                score,
                                source: "itunes",
                            };
                        }
                    }
                }
            }
        }
    }

    if had_ok_response {
        CoverProviderOutcome::ConfirmedMiss
    } else {
        CoverProviderOutcome::TransientError
    }
}

pub(super) async fn search_netease_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    if clean_t.is_empty() {
        return CoverProviderOutcome::ConfirmedMiss;
    }
    let primary_art = primary_artist_token(artist);
    let q = if primary_art.is_empty() {
        clean_t.clone()
    } else {
        format!("{clean_t} {primary_art}")
    };
    let ne_ck = crate::app_ui::active_netease_cookie();
    let Ok(songs) = crate::netease_api::search_songs_only(&q, 10, ne_ck.as_deref()).await else {
        return CoverProviderOutcome::TransientError;
    };
    let mut best: Option<(f32, String)> = None;
    for tr in songs {
        let Some(raw_art) = tr.artwork_url.as_deref() else {
            continue;
        };
        let Some(norm_art) = normalize_online_cover_url(raw_art, "netease") else {
            continue;
        };
        let sc = score_online_cover_candidate(
            &clean_t,
            artist,
            album,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            &tr.album_name,
            tr.duration_sec,
            &norm_art,
        );
        if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, norm_art));
        }
    }
    match best {
        Some((score, url)) => CoverProviderOutcome::Found {
            url,
            score,
            source: "netease",
        },
        None => CoverProviderOutcome::ConfirmedMiss,
    }
}

pub(super) async fn search_qq_online_cover(
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> CoverProviderOutcome {
    let clean_t = clean_cover_query_text(title);
    if clean_t.is_empty() {
        return CoverProviderOutcome::ConfirmedMiss;
    }
    let primary_art = primary_artist_token(artist);
    let q = if primary_art.is_empty() {
        clean_t.clone()
    } else {
        format!("{clean_t} {primary_art}")
    };
    let qq_ck = crate::app_ui::active_qq_cookie();
    let Ok(candidates) =
        crate::qq_api::search_song_candidates_for_match(&q, 8, qq_ck.as_deref()).await
    else {
        return CoverProviderOutcome::TransientError;
    };
    let mut best: Option<(f32, String)> = None;
    for tr in candidates {
        let Some(raw_art) = tr.artwork_url.as_deref() else {
            continue;
        };
        let Some(norm_art) = normalize_online_cover_url(raw_art, "qq") else {
            continue;
        };
        let sc = score_online_cover_candidate(
            &clean_t,
            artist,
            album,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            &tr.album_name,
            tr.duration_sec,
            &norm_art,
        );
        if sc > 0.0 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, norm_art));
        }
    }
    match best {
        Some((score, url)) => CoverProviderOutcome::Found {
            url,
            score,
            source: "qq",
        },
        None => CoverProviderOutcome::ConfirmedMiss,
    }
}

/// Synchronously looks up an already-matched online cover URL in the persistent local cover cache
/// (`%APPDATA%/AM-Light/local_cover_cache.json`). Performs zero network I/O and O(1) fast-path
/// short-circuits when the cache holds no positive entries.
pub fn lookup_cached_online_cover_ex(
    title: &str,
    artist: &str,
    album: &str,
    album_from_tag: bool,
) -> Option<String> {
    if !LOCAL_COVER_CACHE_LOADED_FAST.load(Ordering::Acquire) {
        if let Ok(mut state) = LOCAL_COVER_CACHE.lock() {
            ensure_cover_cache_loaded(&mut state);
        }
    }
    if !LOCAL_COVER_CACHE_HAS_POSITIVE.load(Ordering::Acquire) {
        return None;
    }
    let key = make_online_cover_lookup_key_ex(title, artist, album, album_from_tag)?;
    match cover_cache_get_at(&key, unix_now_secs()) {
        CoverCacheLookup::Hit(url) => Some(url),
        CoverCacheLookup::NegativeFresh | CoverCacheLookup::Miss => None,
    }
}

pub fn lookup_cached_online_cover(title: &str, artist: &str, album: &str) -> Option<String> {
    lookup_cached_online_cover_ex(title, artist, album, true)
}

/// Applies matched `(track_id -> artwork_url)` entries onto a [`LocalHomeBundle`] in place
/// (patching `songs`, `albums`, `artists`, `folders`, `playlists`, `shelves`, and `browse_shelves`)
/// and returns the number of items updated.
pub fn apply_matched_covers_to_bundle(
    bundle: &mut LocalHomeBundle,
    matched: &HashMap<String, String>,
) -> usize {
    if matched.is_empty() {
        return 0;
    }
    let mut updated = 0usize;
    let mut by_album_key: HashMap<String, String> = HashMap::new();
    let mut by_artist_key: HashMap<String, String> = HashMap::new();

    for song in &mut bundle.songs {
        if let Some(url) = matched.get(&song.id) {
            if song.artwork_url.is_none() {
                song.artwork_url = Some(url.clone());
                updated += 1;
            }
            if !is_generic_album_name(&song.album_name) {
                let ak = song.album_name.trim().to_ascii_lowercase();
                by_album_key.entry(ak).or_insert_with(|| url.clone());
            }
            if !is_unknown_artist_name(&song.artist_name) {
                let ark = song.artist_name.trim().to_ascii_lowercase();
                by_artist_key.entry(ark).or_insert_with(|| url.clone());
            }
        }
    }

    let mut card_art_by_id: HashMap<String, String> = HashMap::new();
    for card in &mut bundle.albums {
        if let Some(ref mut ti) = card.track_input {
            if ti.artwork_url.is_none() {
                if let Some(url) = matched.get(&ti.id) {
                    ti.artwork_url = Some(url.clone());
                }
            }
        }
        if card.artwork_url.is_none() {
            let found = card
                .track_input
                .as_ref()
                .and_then(|ti| matched.get(&ti.id).cloned())
                .or_else(|| by_album_key.get(&card.title.trim().to_ascii_lowercase()).cloned());
            if let Some(url) = found {
                card.artwork_url = Some(url.clone());
                card_art_by_id.insert(card.id.clone(), url);
                updated += 1;
            }
        }
    }

    for card in &mut bundle.artists {
        if let Some(ref mut ti) = card.track_input {
            if ti.artwork_url.is_none() {
                if let Some(url) = matched.get(&ti.id) {
                    ti.artwork_url = Some(url.clone());
                }
            }
        }
        if card.artwork_url.is_none() {
            let found = card
                .track_input
                .as_ref()
                .and_then(|ti| matched.get(&ti.id).cloned())
                .or_else(|| by_artist_key.get(&card.title.trim().to_ascii_lowercase()).cloned());
            if let Some(url) = found {
                card.artwork_url = Some(url.clone());
                card_art_by_id.insert(card.id.clone(), url);
                updated += 1;
            }
        }
    }

    for list in [&mut bundle.folders, &mut bundle.playlists] {
        for card in list.iter_mut() {
            if let Some(ref mut ti) = card.track_input {
                if ti.artwork_url.is_none() {
                    if let Some(url) = matched.get(&ti.id) {
                        ti.artwork_url = Some(url.clone());
                    }
                }
            }
            if card.artwork_url.is_none() {
                if let Some(url) = card
                    .track_input
                    .as_ref()
                    .and_then(|ti| matched.get(&ti.id).cloned())
                {
                    card.artwork_url = Some(url.clone());
                    card_art_by_id.insert(card.id.clone(), url);
                    updated += 1;
                }
            }
        }
    }

    for shelves in [&mut bundle.shelves, &mut bundle.browse_shelves] {
        for shelf in shelves.iter_mut() {
            for item in &mut shelf.items {
                if item.artwork_url.is_empty() {
                    if let Some(url) = matched
                        .get(&item.id)
                        .or_else(|| card_art_by_id.get(&item.id))
                    {
                        item.artwork_url = url.clone();
                        updated += 1;
                    }
                }
            }
        }
    }

    updated
}

pub(super) fn update_runtime_caches_with_matched_covers(
    matched_by_track_id: &HashMap<String, String>,
    matched_by_lookup_key: &HashMap<String, String>,
) {
    if matched_by_track_id.is_empty() && matched_by_lookup_key.is_empty() {
        return;
    }

    let mut expanded: HashMap<String, String> = matched_by_track_id.clone();
    let has_album_sibling_keys = matched_by_lookup_key
        .keys()
        .any(|k| k.starts_with("alb:"));

    if let Ok(mut records_guard) = TRACK_RECORDS_BY_ID.write() {
        // Fast O(K) direct update for explicit track IDs first
        for (id, url) in matched_by_track_id {
            if let Some(rec) = records_guard.get_mut(id) {
                if rec.track.artwork_url.is_none() {
                    rec.track.artwork_url = Some(url.clone());
                }
            }
        }
        // Only scan `TRACK_RECORDS_BY_ID` when an album-level sibling key (`alb:...`) can propagate
        // to other coverless tracks from the same tagged album — skipping untagged/loose tracks
        // with zero string allocations!
        if has_album_sibling_keys {
            for (id, rec) in records_guard.iter_mut() {
                if rec.track.artwork_url.is_some()
                    || !rec.album_from_tag
                    || rec.track.album_name.trim().is_empty()
                {
                    continue;
                }
                if let Some(url) = make_online_cover_lookup_key_ex(
                    &rec.track.name,
                    &rec.track.artist_name,
                    &rec.track.album_name,
                    true,
                )
                .and_then(|k| matched_by_lookup_key.get(&k).cloned())
                {
                    rec.track.artwork_url = Some(url.clone());
                    expanded.insert(id.clone(), url);
                }
            }
        }
    }

    if let Ok(mut snap_guard) = LAST_SNAPSHOT.write() {
        if let Some(ref mut snap_arc) = *snap_guard {
            let any_needs_update = snap_arc
                .records
                .iter()
                .any(|r| r.track.artwork_url.is_none() && expanded.contains_key(&r.track.id))
                || snap_arc.local_playlists.values().any(|pl| {
                    pl.tracks
                        .iter()
                        .any(|t| t.artwork_url.is_none() && expanded.contains_key(&t.id))
                });
            if !any_needs_update {
                return;
            }
            let snap = Arc::make_mut(snap_arc);
            for rec in &mut snap.records {
                if rec.track.artwork_url.is_none() {
                    if let Some(url) = expanded.get(&rec.track.id) {
                        rec.track.artwork_url = Some(url.clone());
                    }
                }
            }
            let records_ref = &snap.records;
            for (_, (card, indices)) in snap.album_tracks.iter_mut() {
                if card.artwork_url.is_none() {
                    card.artwork_url = indices
                        .iter()
                        .find_map(|&i| records_ref.get(i).and_then(|r| r.track.artwork_url.clone()));
                }
                if let Some(ref mut ti) = card.track_input {
                    if ti.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&ti.id) {
                            ti.artwork_url = Some(url.clone());
                        }
                    }
                }
            }
            for (_, (card, indices, rel_albums)) in snap.artist_tracks.iter_mut() {
                if card.artwork_url.is_none() {
                    card.artwork_url = indices
                        .iter()
                        .find_map(|&i| records_ref.get(i).and_then(|r| r.track.artwork_url.clone()));
                }
                if let Some(ref mut ti) = card.track_input {
                    if ti.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&ti.id) {
                            ti.artwork_url = Some(url.clone());
                        }
                    }
                }
                for alb in rel_albums.iter_mut() {
                    if alb.artwork_url.is_none() {
                        if let Some((ac, _)) = snap.album_tracks.get(&alb.id) {
                            alb.artwork_url = ac.artwork_url.clone();
                        }
                    }
                }
            }
            for (_, (card, indices)) in snap.folder_tracks.iter_mut() {
                if card.artwork_url.is_none() {
                    card.artwork_url = indices
                        .iter()
                        .find_map(|&i| records_ref.get(i).and_then(|r| r.track.artwork_url.clone()));
                }
                if let Some(ref mut ti) = card.track_input {
                    if ti.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&ti.id) {
                            ti.artwork_url = Some(url.clone());
                        }
                    }
                }
            }
            for pl in snap.local_playlists.values_mut() {
                for tr in &mut pl.tracks {
                    if tr.artwork_url.is_none() {
                        if let Some(url) = expanded.get(&tr.id) {
                            tr.artwork_url = Some(url.clone());
                        }
                    }
                }
                if pl.card.artwork_url.is_none() {
                    pl.card.artwork_url = pl.tracks.iter().find_map(|t| t.artwork_url.clone());
                }
            }
            apply_matched_covers_to_bundle(&mut snap.bundle, &expanded);
        }
    }
}

pub(super) async fn resolve_online_cover_for_key(
    lookup_key: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
    force_refresh: bool,
) -> Option<String> {
    let now = unix_now_secs();
    if !force_refresh {
        match cover_cache_get_at(lookup_key, now) {
            CoverCacheLookup::Hit(url) => return Some(url),
            CoverCacheLookup::NegativeFresh => return None,
            CoverCacheLookup::Miss => {}
        }
        if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
            if let Some(&ts) = cd.get(lookup_key) {
                if now.saturating_sub(ts) < LOCAL_COVER_TRANSIENT_COOLDOWN_SECS {
                    return None;
                }
                cd.remove(lookup_key);
            }
        }
    }

    // In-flight dedup guard so concurrent callers don't double-query the same album/track
    {
        let Ok(mut inflight) = LOCAL_COVER_INFLIGHT.lock() else {
            return None;
        };
        if !inflight.insert(lookup_key.to_string()) {
            return None;
        }
    }

    struct InflightGuard(String);
    impl Drop for InflightGuard {
        fn drop(&mut self) {
            if let Ok(mut inflight) = LOCAL_COVER_INFLIGHT.lock() {
                inflight.remove(&self.0);
            }
        }
    }
    let _guard = InflightGuard(lookup_key.to_string());

    // Language-aware concurrent multi-source search:
    // - CJK tracks: concurrent NetEase(10) + QQ(8) first -> iTunes(3.5s) fallback (avoids 12s CN iTunes stalls!)
    // - Non-CJK tracks: concurrent iTunes(3.5s) + NetEase(10) first -> QQ(8) fallback
    let is_cjk = contains_cjk(title) || contains_cjk(artist) || contains_cjk(album);
    let mut confirmed_misses = 0usize;
    let matched: Option<(String, &'static str)> = if is_cjk {
        let (ne_out, qq_out) = tokio::join!(
            search_netease_online_cover(title, artist, album, duration_sec),
            search_qq_online_cover(title, artist, album, duration_sec),
        );
        let (best, misses) = pick_best_cover_outcome(ne_out, qq_out);
        confirmed_misses += misses;
        if best.is_some() {
            best
        } else {
            match search_itunes_online_cover(title, artist, album, duration_sec).await {
                CoverProviderOutcome::Found { url, source, .. } => Some((url, source)),
                CoverProviderOutcome::ConfirmedMiss => {
                    confirmed_misses += 1;
                    None
                }
                CoverProviderOutcome::TransientError => None,
            }
        }
    } else {
        let (it_out, ne_out) = tokio::join!(
            search_itunes_online_cover(title, artist, album, duration_sec),
            search_netease_online_cover(title, artist, album, duration_sec),
        );
        let (best, misses) = pick_best_cover_outcome(it_out, ne_out);
        confirmed_misses += misses;
        if best.is_some() {
            best
        } else {
            match search_qq_online_cover(title, artist, album, duration_sec).await {
                CoverProviderOutcome::Found { url, source, .. } => Some((url, source)),
                CoverProviderOutcome::ConfirmedMiss => {
                    confirmed_misses += 1;
                    None
                }
                CoverProviderOutcome::TransientError => None,
            }
        }
    };

    let finish_ts = unix_now_secs();
    match matched {
        Some((url, source)) => {
            if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
                cd.remove(lookup_key);
            }
            cover_cache_put_at(lookup_key.to_string(), Some(url.clone()), source, finish_ts);
            Some(url)
        }
        None => {
            if confirmed_misses >= 2 {
                // At least 2 providers returned clean 200 OK responses with zero qualifying matches
                cover_cache_put_at(lookup_key.to_string(), None, "", finish_ts);
            } else if let Ok(mut cd) = LOCAL_COVER_TRANSIENT_COOLDOWN.lock() {
                // Transient network/timeout/rate-limit: short in-memory cooldown ONLY (never 24h disk lock!)
                if cd.len() >= 2048 {
                    cd.clear();
                }
                cd.insert(lookup_key.to_string(), finish_ts);
            }
            None
        }
    }
}

/// Automatically matches an online cover URL for a single coverless local track using strict
/// title/artist/album scoring (language-aware concurrent NetEase / QQ / iTunes), persists positive
/// and confirmed-miss entries to `%APPDATA%/AM-Light/local_cover_cache.json`, and updates the
/// in-memory snapshot & sibling tracks so UI views see the cover immediately.
pub async fn match_online_cover_for_local_track(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<String> {
    match_online_cover_for_local_track_ex(track_id, title, artist, album, duration_sec, false).await
}

pub async fn force_rematch_online_cover_for_local_track(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
) -> Option<String> {
    clear_cover_cache_for_track(title, artist, album, Some(track_id));
    match_online_cover_for_local_track_ex(track_id, title, artist, album, duration_sec, true).await
}

pub(super) async fn match_online_cover_for_local_track_ex(
    track_id: &str,
    title: &str,
    artist: &str,
    album: &str,
    duration_sec: f64,
    force_refresh: bool,
) -> Option<String> {
    let album_from_tag = lookup_track_album_from_tag(track_id).unwrap_or(true);
    let eff_album = if album_from_tag { album } else { "" };
    let lookup_key = make_online_cover_lookup_key_ex(title, artist, eff_album, album_from_tag)?;
    let url = resolve_online_cover_for_key(
        &lookup_key,
        title,
        artist,
        eff_album,
        duration_sec,
        force_refresh,
    )
    .await?;

    let mut by_id = HashMap::new();
    if !track_id.trim().is_empty() {
        by_id.insert(track_id.trim().to_string(), url.clone());
    }
    let mut by_key = HashMap::new();
    by_key.insert(lookup_key, url.clone());
    update_runtime_caches_with_matched_covers(&by_id, &by_key);
    Some(url)
}

/// Progressive batch online cover matcher for coverless local tracks.
/// Deduplicates by `(album, artist)` ONLY when `album_from_tag` is true (never collapses loose folder
/// tracks onto one key), invokes `on_batch` immediately for cached hits and after every chunk of 6
/// concurrent lookups so UI cards populate smoothly in real time.
pub async fn match_online_covers_for_tracks_streaming<F>(
    tracks: &[AgentTrackInput],
    max_lookups: usize,
    mut on_batch: F,
) -> HashMap<String, String>
where
    F: FnMut(HashMap<String, String>) + Send,
{
    let mut matched_by_track_id: HashMap<String, String> = HashMap::new();
    let mut matched_by_lookup_key: HashMap<String, String> = HashMap::new();

    // Group coverless tracks by deduplicated lookup key preserving encounter order
    let mut grouped_ids: HashMap<String, Vec<String>> = HashMap::new();
    let mut pending_jobs: Vec<(String, String, String, String, f64)> = Vec::new();
    let now = unix_now_secs();

    for tr in tracks {
        if tr.artwork_url.is_some() {
            continue;
        }
        let album_from_tag = lookup_track_album_from_tag(&tr.id).unwrap_or(true);
        let eff_album = if album_from_tag {
            tr.album_name.as_str()
        } else {
            ""
        };
        let Some(key) =
            make_online_cover_lookup_key_ex(&tr.name, &tr.artist_name, eff_album, album_from_tag)
        else {
            continue;
        };
        let is_first = !grouped_ids.contains_key(&key);
        grouped_ids.entry(key.clone()).or_default().push(tr.id.clone());
        if !is_first {
            continue;
        }
        match cover_cache_get_at(&key, now) {
            CoverCacheLookup::Hit(url) => {
                matched_by_lookup_key.insert(key, url);
            }
            CoverCacheLookup::NegativeFresh => {
                // Skip confirmed-miss keys without burning network budget
            }
            CoverCacheLookup::Miss => {
                let in_cooldown = LOCAL_COVER_TRANSIENT_COOLDOWN
                    .lock()
                    .ok()
                    .and_then(|cd| cd.get(&key).copied())
                    .is_some_and(|ts| now.saturating_sub(ts) < LOCAL_COVER_TRANSIENT_COOLDOWN_SECS);
                if !in_cooldown && pending_jobs.len() < max_lookups {
                    pending_jobs.push((
                        key,
                        tr.name.clone(),
                        tr.artist_name.clone(),
                        eff_album.to_string(),
                        tr.duration_sec,
                    ));
                }
            }
        }
    }

    // Apply already-cached positive hits to all matching track IDs immediately
    if !matched_by_lookup_key.is_empty() {
        let mut cached_batch = HashMap::new();
        for (key, url) in &matched_by_lookup_key {
            if let Some(ids) = grouped_ids.get(key) {
                for id in ids {
                    matched_by_track_id.insert(id.clone(), url.clone());
                    cached_batch.insert(id.clone(), url.clone());
                }
            }
        }
        if !cached_batch.is_empty() {
            update_runtime_caches_with_matched_covers(&cached_batch, &matched_by_lookup_key);
            on_batch(cached_batch);
        }
    }

    // Execute live lookups in bounded batches of 4, streaming each completed batch straight to UI!
    for chunk in pending_jobs.chunks(4) {
        let mut handles = Vec::with_capacity(chunk.len());
        for (key, title, artist, album, dur) in chunk {
            let k = key.clone();
            let t = title.clone();
            let a = artist.clone();
            let alb = album.clone();
            let d = *dur;
            handles.push(async move {
                let res = resolve_online_cover_for_key(&k, &t, &a, &alb, d, false).await;
                (k, res)
            });
        }
        let results: Vec<(String, Option<String>)> = match handles.len() {
            1 => {
                let mut it = handles.into_iter();
                vec![it.next().unwrap().await]
            }
            2 => {
                let mut it = handles.into_iter();
                let (r0, r1) = tokio::join!(it.next().unwrap(), it.next().unwrap());
                vec![r0, r1]
            }
            3 => {
                let mut it = handles.into_iter();
                let (r0, r1, r2) =
                    tokio::join!(it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
                vec![r0, r1, r2]
            }
            4 => {
                let mut it = handles.into_iter();
                let (r0, r1, r2, r3) = tokio::join!(
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap(),
                    it.next().unwrap()
                );
                vec![r0, r1, r2, r3]
            }
            _ => Vec::new(),
        };
        let mut batch_by_id = HashMap::new();
        let mut batch_by_key = HashMap::new();
        for (key, url_opt) in results {
            if let Some(url) = url_opt {
                if let Some(ids) = grouped_ids.get(&key) {
                    for id in ids {
                        matched_by_track_id.insert(id.clone(), url.clone());
                        batch_by_id.insert(id.clone(), url.clone());
                    }
                }
                matched_by_lookup_key.insert(key.clone(), url.clone());
                batch_by_key.insert(key, url);
            }
        }
        if !batch_by_id.is_empty() {
            update_runtime_caches_with_matched_covers(&batch_by_id, &batch_by_key);
            on_batch(batch_by_id);
        }
    }

    // Batch finished: persist every match / confirmed miss now (off the async worker) instead of
    // waiting for the debounce timer, so nothing is lost if the app exits right after.
    if cover_cache_is_dirty() {
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                let _ = handle.spawn_blocking(flush_cover_cache_now).await;
            }
            Err(_) => {
                flush_cover_cache_now();
            }
        }
    }

    matched_by_track_id
}

pub async fn match_online_covers_for_tracks(
    tracks: &[AgentTrackInput],
    max_lookups: usize,
) -> HashMap<String, String> {
    match_online_covers_for_tracks_streaming(tracks, max_lookups, |_| {}).await
}

#[cfg(test)]
pub(super) fn parse_mp3_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_mp3_reader(&mut cur, bytes.len() as u64)
}

#[cfg(test)]
pub(super) fn parse_mp4_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_mp4_reader(&mut cur, bytes.len() as u64)
}


#[cfg(test)]
mod cover_cache_flush_tests {
    use super::*;

    fn unique_cache_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "amlight_cover_flush_{tag}_{}_{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(5)
            ))
            .join("local_cover_cache.json")
    }

    fn current_generation() -> u64 {
        LOCAL_COVER_CACHE.lock().map(|s| s.generation).unwrap_or(0)
    }

    #[test]
    fn test_debounced_cover_cache_coalesces_concurrent_puts_into_one_latest_flush() {
        let path = unique_cache_path("debounce");
        set_test_cover_cache_path_override(Some(path.clone()));
        TEST_COVER_CACHE_FORCE_DEBOUNCE.store(true, Ordering::Release);

        let gen_before = current_generation();
        let writes_before = LOCAL_COVER_CACHE_DISK_WRITES.load(Ordering::Relaxed);
        let now = unix_now_secs();
        let threads: Vec<_> = (0..8)
            .map(|t| {
                std::thread::spawn(move || {
                    for i in 0..50 {
                        cover_cache_put_at(
                            format!("trk:t{t}|i{i}"),
                            if i % 2 == 0 {
                                Some(format!("https://is1-ssl.mzstatic.com/image/{t}/{i}/600x600bb.jpg"))
                            } else {
                                None
                            },
                            "itunes",
                            now,
                        );
                    }
                })
            })
            .collect();
        for th in threads {
            th.join().expect("put thread");
        }

        // 400 puts -> 400 monotonic generations, but ZERO per-put synchronous disk rewrites
        assert!(current_generation() >= gen_before + 400);
        assert_eq!(
            LOCAL_COVER_CACHE_DISK_WRITES.load(Ordering::Relaxed),
            writes_before,
            "debounced puts must not trigger per-put disk writes"
        );
        assert!(cover_cache_is_dirty());
        assert!(!path.exists(), "debounced puts must not rewrite the cache file per put");
        assert!(LOCAL_COVER_CACHE.lock().map(|s| s.flush_pending).unwrap_or(false));

        // Batch-end flush writes the exact latest snapshot ONCE
        assert!(flush_cover_cache_at(&path));
        assert_eq!(
            LOCAL_COVER_CACHE_DISK_WRITES.load(Ordering::Relaxed),
            writes_before + 1,
            "400 coalesced puts must flush in exactly ONE disk write"
        );
        assert!(!cover_cache_is_dirty());
        let on_disk = load_cover_cache_file_from_path(&path);
        assert_eq!(on_disk.entries.len(), 400);
        assert_eq!(
            on_disk.entries.get("trk:t7|i48").and_then(|e| e.url.clone()).as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/7/48/600x600bb.jpg")
        );
        assert!(on_disk.entries.get("trk:t3|i49").is_some_and(|e| e.url.is_none()));
        // Nothing dirty -> no redundant rewrite; foreign path -> no write
        assert!(!flush_cover_cache_now());
        cover_cache_put_at("trk:late|x".to_string(), None, "", now);
        assert!(!flush_cover_cache_at(&path.with_file_name("other.json")));
        assert!(flush_cover_cache_now());
        assert!(load_cover_cache_file_from_path(&path).entries.contains_key("trk:late|x"));

        TEST_COVER_CACHE_FORCE_DEBOUNCE.store(false, Ordering::Release);
        set_test_cover_cache_path_override(None);
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn test_cover_cache_generation_guard_rejects_older_snapshot_and_races_never_lose_entries() {
        let path = unique_cache_path("generation");
        set_test_cover_cache_path_override(Some(path.clone()));
        TEST_COVER_CACHE_FORCE_DEBOUNCE.store(true, Ordering::Release);

        // Reserve 10 generations so manual snapshots never collide with real puts
        let base = {
            let mut st = LOCAL_COVER_CACHE.lock().expect("state");
            st.generation += 10;
            st.generation - 10
        };
        let mk = |key: &str| {
            let mut f = LocalCoverCacheFile {
                version: LOCAL_COVER_CACHE_VERSION,
                entries: HashMap::new(),
            };
            f.entries.insert(
                key.to_string(),
                LocalCoverCacheEntry {
                    url: None,
                    source: String::new(),
                    updated_at: 1,
                    last_used_at: 1,
                },
            );
            f
        };
        assert!(write_cover_cache_snapshot(&path, &mk("newer"), base + 5).expect("write newer"));
        // A stale writer that lost the race must NOT clobber the newer snapshot on disk
        assert!(!write_cover_cache_snapshot(&path, &mk("older"), base + 3).expect("skip older"));
        assert!(!write_cover_cache_snapshot(&path, &mk("same"), base + 5).expect("skip equal"));
        let on_disk = load_cover_cache_file_from_path(&path);
        assert!(on_disk.entries.contains_key("newer"));
        assert!(!on_disk.entries.contains_key("older"));

        // Concurrent puts racing concurrent flushers: final flush holds every entry
        let now = unix_now_secs();
        let stop = Arc::new(AtomicBool::new(false));
        let flusher = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let _ = flush_cover_cache_now();
                    std::thread::yield_now();
                }
            })
        };
        let writers: Vec<_> = (0..4)
            .map(|t| {
                std::thread::spawn(move || {
                    for i in 0..60 {
                        cover_cache_put_at(format!("alb:w{t}|{i}"), None, "", now);
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().expect("writer");
        }
        stop.store(true, Ordering::Release);
        flusher.join().expect("flusher");
        let _ = flush_cover_cache_now();

        let last_written = *LOCAL_COVER_CACHE_DISK_WRITE.lock().expect("disk lock");
        assert_eq!(last_written, current_generation(), "disk holds the newest generation");
        let final_disk = load_cover_cache_file_from_path(&path);
        for t in 0..4 {
            for i in 0..60 {
                assert!(
                    final_disk.entries.contains_key(&format!("alb:w{t}|{i}")),
                    "lost alb:w{t}|{i}"
                );
            }
        }

        TEST_COVER_CACHE_FORCE_DEBOUNCE.store(false, Ordering::Release);
        set_test_cover_cache_path_override(None);
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}
