use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageRoute {
    Home,
    Browse,
    Radio,
    Visualizer,
    Search,
    LibRecent,
    LibArtists,
    LibAlbums,
    LibSongs,
    LibForYou,
    LibDownloads,
    LocalMusic,
    LibPlaylists,
    BiliDynamic,
    BiliMessages,
    BiliFavorites,
    ContainerDetail {
        kind: String, // "albums", "playlists", "library-albums", "library-playlists"
        id: String,
        title_hint: String,
    },
    Settings,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavHistoryEntry {
    pub route: PageRoute,
    pub scroll_y: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MinimalNavPage {
    /// Root Minimal Mode sidebar: Discover (collapsed), Library (collapsed), Playlists (expanded).
    Root,
    /// Drilled-in sidebar-style list view for any route (`Home`, `Browse`, `Radio`, Library, or `ContainerDetail`).
    List(PageRoute),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MediaCardItem {
    pub id: String,
    pub kind: String, // "albums", "playlists", "songs", "library-albums", "library-playlists"
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
    pub track_input: Option<AgentTrackInput>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ArtistReleaseSection {
    pub key: String,
    pub title: String,
    pub items: Vec<MediaCardItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContainerDetailData {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub motion_video_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub related_albums: Vec<MediaCardItem>,
    #[serde(default)]
    pub release_sections: Vec<ArtistReleaseSection>,
}

#[derive(Clone, Debug)]
pub enum ContextMenuTarget {
    Track(AgentTrackInput),
    Container {
        kind: String,
        id: String,
        title: String,
        subtitle: String,
        artwork_url: Option<String>,
        tracks: std::sync::Arc<[AgentTrackInput]>,
    },
    PlaylistCard {
        backend: PlaybackBackend,
        card: MediaCardItem,
    },
    NowPlaying,
    LyricsTranslate,
    MinimalNowPlaying,
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub anchor: RectF,
    pub target: ContextMenuTarget,
    pub show_playlist_submenu: bool,
    pub show_display_submenu: bool,
    pub show_artist_submenu: bool,
    pub show_sort_submenu: bool,
    pub show_lyrics_submenu: bool,
    pub show_goto_submenu: bool,
    /// `0` = none, `1` = sort, `2` = artist, `3` = display, `4` = playlists, `5` = lyrics, `6` = goto (tracks the last floating submenu for smooth close morphs).
    pub last_floating_submenu: u8,
    pub lyrics_source_expanded: bool,
    pub goto_artists_expanded: bool,
    pub from_lyrics: bool,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub menu_rect: RectF,
    pub sort_row_rect: RectF,
    pub artist_row_rect: RectF,
    pub display_row_rect: RectF,
    pub playlist_row_rect: RectF,
    pub lyrics_row_rect: RectF,
    pub goto_row_rect: RectF,
    pub submenu_anchor_row: RectF,
    pub submenu_rect: RectF,
    pub submenu_scroll_y: f32,
    pub submenu_max_scroll_y: f32,
}

impl ContextMenuState {
    /// Opened by a right-click, so it belongs at the pointer rather than under a button.
    pub fn is_at_pointer(&self) -> bool {
        self.anchor.w <= 1.0 && self.anchor.h <= 1.0
    }

    pub fn new(anchor: RectF, target: ContextMenuTarget, from_lyrics: bool) -> Self {
        Self {
            anchor,
            target,
            show_playlist_submenu: false,
            show_display_submenu: false,
            show_artist_submenu: false,
            show_sort_submenu: false,
            show_lyrics_submenu: false,
            show_goto_submenu: false,
            last_floating_submenu: 0,
            lyrics_source_expanded: false,
            goto_artists_expanded: false,
            from_lyrics,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            menu_rect: RectF::default(),
            sort_row_rect: RectF::default(),
            artist_row_rect: RectF::default(),
            display_row_rect: RectF::default(),
            playlist_row_rect: RectF::default(),
            lyrics_row_rect: RectF::default(),
            goto_row_rect: RectF::default(),
            submenu_anchor_row: RectF::default(),
            submenu_rect: RectF::default(),
            submenu_scroll_y: 0.0,
            submenu_max_scroll_y: 0.0,
        }
    }

    #[inline]
    pub fn has_floating_submenu(&self) -> bool {
        self.floating_submenu() != 0
    }

    /// The open submenu, numbered as in `last_floating_submenu`.
    pub fn floating_submenu(&self) -> u8 {
        if self.show_sort_submenu {
            1
        } else if self.show_artist_submenu {
            2
        } else if self.show_display_submenu {
            3
        } else if self.show_playlist_submenu {
            4
        } else if self.show_lyrics_submenu {
            5
        } else if self.show_goto_submenu {
            6
        } else {
            0
        }
    }

    pub fn set_floating_submenu(&mut self, kind: u8) {
        self.show_sort_submenu = kind == 1;
        self.show_artist_submenu = kind == 2;
        self.show_display_submenu = kind == 3;
        self.show_playlist_submenu = kind == 4;
        self.show_lyrics_submenu = kind == 5;
        self.show_goto_submenu = kind == 6;
        if kind != 0 {
            self.last_floating_submenu = kind;
            self.submenu_scroll_y = 0.0;
        }
    }

    /// The submenu whose row lies at this point.
    pub fn submenu_row_at(&self, x: f32, y: f32) -> u8 {
        [
            self.sort_row_rect,
            self.artist_row_rect,
            self.display_row_rect,
            self.playlist_row_rect,
            self.lyrics_row_rect,
            self.goto_row_rect,
        ]
        .iter()
        .position(|row| row.w > 1.0 && row.contains(x, y))
        .map_or(0, |i| i as u8 + 1)
    }
}

#[derive(Clone, Debug)]
pub struct ArtistPickerModal {
    pub artists: Vec<String>,
    pub source_title: String,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
}

pub const PLAYLIST_TRANSFER_CONCURRENCY: usize = 6;

#[derive(Clone, Debug)]
pub struct PlaylistTransferState {
    pub source_title: String,
    pub source_kind: String,
    pub source_tracks: Vec<AgentTrackInput>,
    pub target_backend: PlaybackBackend,
    pub fallback_download_to_am_library: bool,
    pub fallback_download_to_netease_cloud: bool,
    pub running: bool,
    pub done: bool,
    pub completed: usize,
    pub matched: usize,
    pub fallback_imported: usize,
    pub fallback_failed: usize,
    pub fallback_cloud_uploaded: usize,
    pub used_fallback_sync: bool,
    pub total: usize,
    pub phase_label: String,
    pub current_track_name: String,
    pub result_msg: Option<String>,
    pub error_msg: Option<String>,
    pub created_playlist_id: Option<String>,
    pub matched_tracks: Vec<AgentTrackInput>,
    pub unmatched_tracks: Vec<AgentTrackInput>,
    pub unmatched_scroll_y: f32,
    pub unmatched_max_scroll_y: f32,
}

#[derive(Clone, Debug)]
pub struct UpdateAvailableModalState {
    pub info: ReleaseUpdateInfo,
    pub notes_lines: Vec<String>,
    pub downloading: bool,
    pub download_progress: f32,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub staged_installer_path: Option<PathBuf>,
    pub error_msg: Option<String>,
    pub status_text: Option<String>,
}

#[derive(Clone, Debug)]
pub struct WhatsNewModalState {
    pub version: String,
    pub summary_lines: Vec<String>,
    pub sections: Vec<crate::updater::ChangelogSection>,
    pub show_history: bool,
    pub version_blocks: Vec<crate::updater::ChangelogVersionBlock>,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
}

/// Formats raw GitHub release notes or embedded changelog text into concise display lines
/// suitable for Apple-style Update Available & Post-Update Summary modals.
pub fn format_release_notes_preview(notes: &str, max_lines: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in notes.lines() {
        if out.len() >= max_lines {
            break;
        }
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("---")
            || line.starts_with("```")
            || line.starts_with("| ")
            || line.starts_with("|---")
        {
            continue;
        }
        let low = line.to_ascii_lowercase();
        if low.contains("sha256") || low.contains("sha-256") || low.contains("checksum") {
            continue;
        }
        let cleaned = line
            .trim_start_matches('#')
            .trim()
            .trim_start_matches("- ")
            .trim_start_matches("* ")
            .trim_start_matches("• ")
            .replace("**", "")
            .replace('`', "");
        let cleaned = cleaned.trim();
        if cleaned.is_empty() {
            continue;
        }
        let is_bullet = line.starts_with("- ") || line.starts_with("* ") || line.starts_with("• ");
        let formatted = if is_bullet {
            format!("• {cleaned}")
        } else {
            cleaned.to_string()
        };
        out.push(formatted);
    }
    if out.is_empty() {
        out.push("• 体验优化与问题修复".to_string());
    }
    out
}

/// Bounded concurrent cross-platform playlist track matcher (`Semaphore` + `JoinSet`).
/// Preserves exact source track ordering via original indices, reports live per-track progress,
/// and immediately aborts all in-flight worker tasks on cancellation or task abort (`JoinSet` drop).
pub async fn match_playlist_tracks_concurrent<F, Fut, P>(
    tracks: Vec<AgentTrackInput>,
    concurrency: usize,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    matcher: F,
    mut on_progress: P,
) -> Option<Vec<AgentTrackInput>>
where
    F: Fn(AgentTrackInput) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Option<AgentTrackInput>> + Send + 'static,
    P: FnMut(usize, usize, usize, &str, &str),
{
    let total = tracks.len();
    if total == 0 {
        return Some(Vec::new());
    }
    let limit = concurrency.max(1);
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(limit));
    let matcher = std::sync::Arc::new(matcher);
    let mut join_set: tokio::task::JoinSet<(usize, String, String, Option<AgentTrackInput>)> =
        tokio::task::JoinSet::new();
    let mut ordered: Vec<Option<AgentTrackInput>> = vec![None; total];
    let mut next_idx = 0usize;
    let mut completed = 0usize;
    let mut matched = 0usize;

    while next_idx < total || !join_set.is_empty() {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            join_set.abort_all();
            return None;
        }
        while next_idx < total && join_set.len() < limit {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                join_set.abort_all();
                return None;
            }
            let Ok(permit) = sem.clone().acquire_owned().await else {
                join_set.abort_all();
                return None;
            };
            let idx = next_idx;
            next_idx += 1;
            let src = tracks[idx].clone();
            let name = src.name.clone();
            let artist = src.artist_name.clone();
            let m = std::sync::Arc::clone(&matcher);
            let cancel_c = std::sync::Arc::clone(&cancel);
            join_set.spawn(async move {
                let _permit = permit;
                if cancel_c.load(std::sync::atomic::Ordering::Acquire) {
                    return (idx, name, artist, None);
                }
                let hit = m(src).await;
                (idx, name, artist, hit)
            });
        }
        if let Some(joined) = join_set.join_next().await {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                join_set.abort_all();
                return None;
            }
            if let Ok((idx, name, artist, hit)) = joined {
                completed += 1;
                if let Some(track) = hit {
                    matched += 1;
                    ordered[idx] = Some(track);
                }
                on_progress(completed, matched, total, &name, &artist);
            }
        }
    }
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    Some(ordered.into_iter().flatten().collect())
}

/// Same bounded concurrent matcher as `match_playlist_tracks_concurrent`, but also preserves the
/// exact ordered list of unmatched source tracks so Apple Music batch import can optionally
/// check existing library songs, download, decrypt (NCM), transcode (FLAC -> ALAC), and stage them.
pub async fn match_playlist_tracks_with_unmatched<F, Fut, P>(
    tracks: Vec<AgentTrackInput>,
    concurrency: usize,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    matcher: F,
    mut on_progress: P,
) -> Option<(Vec<AgentTrackInput>, Vec<AgentTrackInput>)>
where
    F: Fn(AgentTrackInput) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Option<AgentTrackInput>> + Send + 'static,
    P: FnMut(usize, usize, usize, &str, &str),
{
    let total = tracks.len();
    if total == 0 {
        return Some((Vec::new(), Vec::new()));
    }
    let limit = concurrency.max(1);
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(limit));
    let matcher = std::sync::Arc::new(matcher);
    let mut join_set: tokio::task::JoinSet<(usize, String, String, Option<AgentTrackInput>)> =
        tokio::task::JoinSet::new();
    let mut ordered_hits: Vec<Option<AgentTrackInput>> = vec![None; total];
    let mut next_idx = 0usize;
    let mut completed = 0usize;
    let mut matched = 0usize;

    while next_idx < total || !join_set.is_empty() {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            join_set.abort_all();
            return None;
        }
        while next_idx < total && join_set.len() < limit {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                join_set.abort_all();
                return None;
            }
            let Ok(permit) = sem.clone().acquire_owned().await else {
                join_set.abort_all();
                return None;
            };
            let idx = next_idx;
            next_idx += 1;
            let src = tracks[idx].clone();
            let name = src.name.clone();
            let artist = src.artist_name.clone();
            let m = std::sync::Arc::clone(&matcher);
            let cancel_c = std::sync::Arc::clone(&cancel);
            join_set.spawn(async move {
                let _permit = permit;
                if cancel_c.load(std::sync::atomic::Ordering::Acquire) {
                    return (idx, name, artist, None);
                }
                let hit = m(src).await;
                (idx, name, artist, hit)
            });
        }
        if let Some(joined) = join_set.join_next().await {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                join_set.abort_all();
                return None;
            }
            if let Ok((idx, name, artist, hit)) = joined {
                completed += 1;
                if let Some(track) = hit {
                    matched += 1;
                    ordered_hits[idx] = Some(track);
                }
                on_progress(completed, matched, total, &name, &artist);
            }
        }
    }
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let mut matched_tracks = Vec::with_capacity(matched);
    let mut unmatched_tracks = Vec::with_capacity(total.saturating_sub(matched));
    for (src, hit) in tracks.into_iter().zip(ordered_hits.into_iter()) {
        match hit {
            Some(m) => matched_tracks.push(m),
            None => unmatched_tracks.push(src),
        }
    }
    Some((matched_tracks, unmatched_tracks))
}

/// Minimum interval (ms) between UI progress wakeups during 6-way playlist transfer so 5,000-track
/// playlists never flood the Win32 message queue while ALWAYS emitting the final completion update.
pub const PLAYLIST_TRANSFER_PROGRESS_THROTTLE_MS: u64 = 40;

/// Unified async seek anti-bounce window (ms) shared across all playback backends so stale poll
/// snapshots never snap lyrics or playhead back to the prior line after clicking a lyric line.
pub const UNIFIED_SEEK_ANTIBOUNCE_MS: u64 = 450;

/// Maximum number of top warning banner toasts shown per session for Apple Music playback
/// command/state mismatches; subsequent occurrences still log & update the bottom-left error badge.
pub const PLAYBACK_MISMATCH_MAX_TOASTS: u32 = 3;
pub const BANNER_DEFAULT_DURATION_MS: u64 = 4500;
pub const BANNER_MISMATCH_DURATION_MS: u64 = 7500;
/// Polite cooldown (seconds) between manual playlist / detail refreshes to avoid cloud API rate-limit risk control.
pub const MANUAL_REFRESH_COOLDOWN_SEC: f64 = 3.0;
/// Minimum crisp clockwise spin duration for manual refresh buttons so fast responses still animate cleanly.
pub const REFRESH_BTN_MIN_SPIN_SEC: f32 = 0.45;
/// Brief local spin duration when clicking again during the 3s anti-risk-control cooldown while idle.
pub const REFRESH_BTN_COOLDOWN_SPIN_SEC: f32 = 0.35;
/// Duration the completion checkmark remains visible before reverting to `SfIcon::Refresh`.
pub const REFRESH_BTN_CHECK_HOLD_SEC: f32 = 1.1;
/// Safety ceiling so an abandoned refresh never spins indefinitely.
pub const REFRESH_BTN_MAX_SPIN_SEC: f32 = 20.0;
/// Clockwise angular velocity (`360 deg/s`) while spinning.
pub const REFRESH_BTN_SPIN_SPEED_RAD: f32 = std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum RefreshBtnPhase {
    #[default]
    Idle,
    Spinning,
    Checkmark,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RefreshBtnAnim {
    pub phase: RefreshBtnPhase,
    pub angle_rad: f32,
    pub spin_elapsed: f32,
    pub min_spin_sec: f32,
    pub completed: bool,
    pub check_elapsed: f32,
}

impl RefreshBtnAnim {
    #[inline]
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.phase != RefreshBtnPhase::Idle
    }

    #[inline]
    pub fn is_network_spinning(&self) -> bool {
        self.phase == RefreshBtnPhase::Spinning && !self.completed
    }

    pub fn start_spinning(&mut self) {
        let keep_angle = if self.phase == RefreshBtnPhase::Spinning {
            self.angle_rad
        } else {
            0.0
        };
        self.phase = RefreshBtnPhase::Spinning;
        self.angle_rad = keep_angle;
        self.spin_elapsed = 0.0;
        self.min_spin_sec = REFRESH_BTN_MIN_SPIN_SEC;
        self.completed = false;
        self.check_elapsed = 0.0;
    }

    /// Brief local visual spin -> checkmark feedback when clicking during cooldown while idle
    /// (zero network hit, zero popup toast).
    pub fn start_local_feedback(&mut self, reduce_motion: bool) {
        if reduce_motion {
            self.phase = RefreshBtnPhase::Checkmark;
            self.angle_rad = 0.0;
            self.spin_elapsed = 0.0;
            self.min_spin_sec = 0.0;
            self.completed = true;
            self.check_elapsed = 0.0;
        } else {
            self.phase = RefreshBtnPhase::Spinning;
            self.angle_rad = 0.0;
            self.spin_elapsed = 0.0;
            self.min_spin_sec = REFRESH_BTN_COOLDOWN_SPIN_SEC;
            self.completed = true;
            self.check_elapsed = 0.0;
        }
    }

    pub fn mark_completed(&mut self, reduce_motion: bool) {
        if self.phase != RefreshBtnPhase::Spinning {
            return;
        }
        self.completed = true;
        if reduce_motion || self.spin_elapsed >= self.min_spin_sec {
            self.phase = RefreshBtnPhase::Checkmark;
            self.angle_rad = 0.0;
            self.check_elapsed = 0.0;
        }
    }

    pub fn step(&mut self, anim_dt: f32, timer_dt: f32, reduce_motion: bool) {
        match self.phase {
            RefreshBtnPhase::Idle => {}
            RefreshBtnPhase::Spinning => {
                self.spin_elapsed += timer_dt;
                if reduce_motion {
                    self.angle_rad = 0.0;
                } else {
                    self.angle_rad = (self.angle_rad + anim_dt * REFRESH_BTN_SPIN_SPEED_RAD)
                        % std::f32::consts::TAU;
                }
                if self.completed && (reduce_motion || self.spin_elapsed >= self.min_spin_sec) {
                    self.phase = RefreshBtnPhase::Checkmark;
                    self.angle_rad = 0.0;
                    self.check_elapsed = 0.0;
                } else if !self.completed && self.spin_elapsed >= REFRESH_BTN_MAX_SPIN_SEC {
                    self.reset();
                }
            }
            RefreshBtnPhase::Checkmark => {
                self.check_elapsed += timer_dt;
                if self.check_elapsed >= REFRESH_BTN_CHECK_HOLD_SEC {
                    self.reset();
                }
            }
        }
    }

    #[inline]
    pub fn fingerprint_hash(&self) -> u64 {
        match self.phase {
            RefreshBtnPhase::Idle => 0,
            RefreshBtnPhase::Spinning => {
                let ang_q = (self.angle_rad * 256.0).round() as u64;
                let el_q = (self.spin_elapsed * 60.0).round() as u64;
                1 | ((ang_q & 0x00FF_FFFF) << 8) | (el_q << 32)
            }
            RefreshBtnPhase::Checkmark => {
                let el_q = (self.check_elapsed * 60.0).round() as u64;
                2 | (el_q << 8)
            }
        }
    }
}

/// Computes horizontally and vertically centered `(icon_rect, text_draw_rect, text_ink_rect)` for
/// an `[icon + gap + label]` pill button so the combined ink bounding box `[icon_rect, text_ink_rect]`
/// centers accurately inside `pill` across all locales while `text_draw_rect` retains slight trailing
/// slack to avoid spurious DirectWrite ellipsis clipping.
#[inline]
pub fn compute_centered_icon_label_layout(
    pill: RectF,
    icon_w: f32,
    icon_h: f32,
    gap: f32,
    measured_text_w: f32,
    min_pad_x: f32,
) -> (RectF, RectF, RectF) {
    let avail_text_w = (pill.w - min_pad_x * 2.0 - icon_w - gap).max(12.0);
    let fitted_text_w = measured_text_w.max(0.0).min(avail_text_w);
    let total_w = icon_w + gap + fitted_text_w;
    let start_x = pill.x + (pill.w - total_w) * 0.5;
    let icon_rect = RectF::new(start_x, pill.center_y() - icon_h * 0.5, icon_w, icon_h);
    let text_x = start_x + icon_w + gap;
    let max_draw_w = (pill.right() - text_x - 2.0).max(fitted_text_w);
    let text_draw_rect = RectF::new(
        text_x,
        pill.y,
        (fitted_text_w + 4.0).min(max_draw_w),
        pill.h,
    );
    let text_ink_rect = RectF::new(text_x, pill.y, fitted_text_w, pill.h);
    (icon_rect, text_draw_rect, text_ink_rect)
}

#[derive(Clone, Copy, Debug)]
pub struct PlaylistProgressThrottle {
    pub(in crate::app_ui) interval: std::time::Duration,
    pub(in crate::app_ui) last_emit: Option<Instant>,
}

impl PlaylistProgressThrottle {
    pub fn new(interval_ms: u64) -> Self {
        Self {
            interval: std::time::Duration::from_millis(interval_ms),
            last_emit: None,
        }
    }

    pub fn should_emit_at(&mut self, now: Instant, completed: usize, total: usize) -> bool {
        if total == 0 || completed >= total {
            self.last_emit = Some(now);
            return true;
        }
        match self.last_emit {
            None => {
                self.last_emit = Some(now);
                true
            }
            Some(prev) if now.saturating_duration_since(prev) >= self.interval => {
                self.last_emit = Some(now);
                true
            }
            Some(_) => false,
        }
    }

    pub fn should_emit(&mut self, completed: usize, total: usize) -> bool {
        self.should_emit_at(Instant::now(), completed, total)
    }
}

pub enum AsyncMsg {
    HomeLoaded {
        epoch: u64,
        albums: Vec<MediaCardItem>,
        playlists: Vec<MediaCardItem>,
        songs: Vec<AgentTrackInput>,
    },
    RadioLoaded {
        epoch: u64,
        cards: Vec<MediaCardItem>,
    },
    // --- Phase 3 Theme & Lyrics Presets ---
    ThemePackImported(Result<(crate::plugins::theme_and_presets::AmThemePackV2, PathBuf), String>),
    ThemePackExported(Result<PathBuf, String>),
    LyricsPresetImported(Result<(crate::plugins::theme_and_presets::AmLyricsPreset, PathBuf), String>),
    LyricsPresetExported(Result<PathBuf, String>),
    SearchDebounceDue {
        gen: u64,
    },
    SearchCompleted {
        seq: u64,
        backend: PlaybackBackend,
        cache_key: String,
        query: String,
        res: Result<SearchCatalogPayload, String>,
    },
    LibraryCardsLoaded {
        backend: PlaybackBackend,
        epoch: u64,
        route_key: String,
        cards: Vec<MediaCardItem>,
    },
    LibrarySongsLoaded {
        backend: PlaybackBackend,
        epoch: u64,
        songs: Vec<AgentTrackInput>,
    },
    SidebarPlaylistsLoaded {
        backend: PlaybackBackend,
        epoch: u64,
        playlists: Vec<MediaCardItem>,
    },
    SidebarPlaylistsRefreshDone {
        backend: PlaybackBackend,
        epoch: u64,
        res: Result<Vec<MediaCardItem>, String>,
    },
    ContainerLoaded {
        seq: u64,
        backend: PlaybackBackend,
        req_kind: String,
        expected_id: String,
        res: Result<ContainerDetailData, String>,
        extra_meta: Option<DetailExtraMeta>,
    },
    ArtistViewsExpanded {
        seq: u64,
        backend: PlaybackBackend,
        req_kind: String,
        expected_id: String,
        data: ContainerDetailData,
    },
    PlaylistBackgroundUpdated {
        backend: PlaybackBackend,
        epoch: u64,
        data: ContainerDetailData,
    },
    PeriodicPlaylistSyncDue,
    DownloadsLoaded(Result<DownloadsOverview, String>),
    CustomSourceImported(Result<crate::custom_sources::CustomSourceRecord, String>),
    CustomSourceRefreshed {
        id: String,
        res: Result<crate::custom_sources::CustomSourceRecord, String>,
    },
    CustomSourceCatalogRefreshed {
        id: String,
        res: Result<crate::custom_sources::CustomSourceRecord, String>,
    },
    CustomSourceDownloadDirPicked(PathBuf),
    PluginsReloaded {
        plugins: Vec<crate::plugins::PluginSummary>,
        configs: HashMap<String, serde_json::Map<String, serde_json::Value>>,
        secret_present: HashMap<(String, String), bool>,
        announce: bool,
    },
    PluginImported(Result<crate::plugins::PluginSummary, String>),
    PluginFolderFieldPicked {
        id: String,
        key: String,
        path: PathBuf,
    },
    PluginActionResult {
        plugin_id: String,
        message: String,
        is_error: bool,
    },
    PluginRuntimeSynced,
    WebViewCoverBytes {
        url: String,
        bytes: Vec<u8>,
    },
    PlaybackUpdated(SmtcState),
    AgentStatusUpdated(AgentStatus),
    AudioPrefsLoaded(AudioPrefs),
    DevicesLoaded(Vec<AudioOutputDevice>),
    AuthVerified(AuthVerifyResult),
    ArtworkBytes {
        url: String,
        hero: bool,
        bytes: Vec<u8>,
    },
    ArtworkDecoded {
        req_key: String,
        url: String,
        hero: bool,
        priority: bool,
        req_epoch: u64,
        decoded: crate::d2d_renderer::DecodedArtworkCpu,
    },
    DetailPrefetched {
        backend: PlaybackBackend,
        epoch: u64,
        req_kind: String,
        expected_id: String,
        res: Result<(ContainerDetailData, Option<DetailExtraMeta>), String>,
    },
    ArtworkFailed {
        req_key: String,
    },
    ArtworkCancelled {
        req_key: String,
    },
    OfficialAccountDetected {
        official: am_api::OfficialClientAccountInfo,
        legacy_token: Option<String>,
        legacy_storefront: Option<String>,
        show_banner: bool,
    },
    SmtcCatalogEnriched {
        meta_key: String,
        adam_id: String,
        artwork_url: Option<String>,
        audio_quality: Option<String>,
        stream_specs: Option<audio_viz::StreamAudioSpecs>,
        validated_with_dur: bool,
    },
    SmtcThumbnailBytesReady {
        track_key: String,
        bytes: Vec<u8>,
    },
    LyricsFetched {
        key: String,
        seq: u64,
        lyrics: Option<ParsedLyrics>,
    },
    BannerNotice(String),
    BannerError(String),
    QueueNextContainerLoaded {
        title: String,
        tracks: Vec<AgentTrackInput>,
    },
    AmLibraryItemAdded,
    LibraryItemRemoved {
        backend: PlaybackBackend,
        kind: String,
        id: String,
        title: String,
    },
    PlaylistTracksAdded {
        backend: PlaybackBackend,
        playlist_id: String,
        notice: String,
    },
    TrackRemovedFromPlaylist {
        playlist_id: String,
        track_id: String,
        playlist_name: String,
    },
    /// A song could not be started. `auto`: it was not the user who asked for it.
    TrackStartFailed {
        request: StartRequest,
        error: String,
        auto: bool,
    },
    /// Queue saved by the previous run.
    SavedQueueLoaded(Box<queue_session::SavedQueue>),
    DrmDiagUpdated {
        report: DrmDiagReport,
        banner: Option<(String, bool)>,
    },
    AmpCompatUpdated {
        report: AmpCompatReport,
        banner: Option<(String, bool)>,
    },
    HomeShelvesLoaded {
        epoch: u64,
        shelves: Vec<EditorialShelf>,
    },
    BrowseShelvesLoaded {
        epoch: u64,
        shelves: Vec<EditorialShelf>,
    },
    RadioShelvesLoaded {
        epoch: u64,
        shelves: Vec<EditorialShelf>,
    },
    TrackMotionVideoResolved {
        track_key: String,
        video_url: Option<String>,
    },
    UpdateCheckResult {
        latest_tag: Option<String>,
        release_url: Option<String>,
        release_info: Option<ReleaseUpdateInfo>,
        message: String,
        is_newer: bool,
        manual: bool,
    },
    UpdateDownloadProgress {
        tag: String,
        downloaded: u64,
        total: Option<u64>,
    },
    UpdateDownloadFinished {
        tag: String,
        info: ReleaseUpdateInfo,
        auto_launch: bool,
        result: Result<PendingUpdateManifest, String>,
    },
    BackendHomeLoaded {
        backend: PlaybackBackend,
        home_shelves: Vec<EditorialShelf>,
        browse_shelves: Vec<EditorialShelf>,
        albums: Vec<MediaCardItem>,
        playlists: Vec<MediaCardItem>,
        songs: Vec<AgentTrackInput>,
    },
    BackendRadioLoaded {
        backend: PlaybackBackend,
        shelves: Vec<EditorialShelf>,
        cards: Vec<MediaCardItem>,
    },
    NetEaseAccountVerified {
        cookie: String,
        info: netease_api::NetEaseAccountInfo,
    },
    NetEaseQrStarted(NetEaseQrState),
    NetEaseQrPolled {
        unikey: String,
        code: i64,
        message: String,
        cookie: Option<String>,
    },
    QQAccountVerified {
        cookie: String,
        info: qq_api::QQAccountInfo,
    },
    QQQrSessionCreated(u64, Result<qq_api::QQQrSession, String>),
    QQQrPolled(String, Result<qq_api::QQQrPollResult, String>),
    LocalHomeLoaded(local_media::LocalHomeBundle),
    LocalScanFailed(String),
    LocalCoversMatched(HashMap<String, String>),
    LocalViewportCoversFinished,
    LocalTrackCoverRematched {
        track_id: String,
        artwork_url: Option<String>,
        title: String,
    },
    LocalCoversBatchRematchFinished {
        matched_count: usize,
    },
    LocalTrackTagsWritten {
        track_id: String,
        title: String,
        outcome: Result<crate::audio_tags::TagWriteOutcome, String>,
    },
    MetadataEditorCoverPicked(Result<(Vec<u8>, String), String>),
    MetadataEditorSaved {
        track_id: String,
        file_path: PathBuf,
        title: String,
        artist: String,
        album: String,
        album_artist: String,
        year: Option<u32>,
        track_number: Option<u32>,
        cover_changed: bool,
        cover_rev: u64,
        cover_bytes: Option<Vec<u8>>,
        rematch_after_save: bool,
        outcome: Result<crate::audio_tags::TagWriteOutcome, String>,
    },
    PlaybackControlRejected {
        error: String,
        refresh: Option<SmtcState>,
    },
    PlayingLocalTrackCoverMatched {
        track_id: String,
        artwork_url: String,
    },
    LocalLibraryWatchTriggered(local_media::WatchEvent),
    LyricsLibraryIndexed {
        count: usize,
        refetch_playing: bool,
    },
    LyricsLibraryDirPicked(PathBuf),
    LocalSourceTested {
        ok: bool,
        message: String,
    },
    LocalFolderPicked(PathBuf),
    LocalAudioFilesPicked(Vec<PathBuf>),
    LocalAudioTracksResolved {
        tracks: Vec<AgentTrackInput>,
        from_drop: bool,
    },
    LocalLyricsFilePicked {
        path: PathBuf,
        song: LyricsImportSong,
    },
    LocalLyricsFileParsed {
        song: LyricsImportSong,
        res: Result<ParsedLyrics, String>,
    },
    LyricsCustomFontImported(Result<(PathBuf, String), String>),
    LyricsLatinCustomFontImported(Result<(PathBuf, String), String>),
    LyricsLanguageCustomFontImported {
        language_tag: String,
        result: Result<(PathBuf, String), String>,
    },
    CustomBgFilePicked(PathBuf),
    AmUploadAudioFilesPicked {
        target_playlist_id: Option<String>,
        paths: Vec<PathBuf>,
    },
    UnseenDiagLogDetected {
        mtime: u64,
        is_hang: bool,
    },
    ClearPlaybackLoading,
    BiliAccountVerified {
        cookie: String,
        info: bilibili_api::BiliAccountInfo,
    },
    BiliQrStarted(NetEaseQrState),
    BiliQrPolled {
        unikey: String,
        code: i64,
        message: String,
        cookie: Option<String>,
    },
    KuGouAccountVerified {
        cookie: String,
        info: kugou_api::KuGouAccountInfo,
    },
    KuGouQrStarted(NetEaseQrState),
    KuGouQrPolled {
        unikey: String,
        res: kugou_api::KuGouQrPollResult,
    },
    BiliDirectDetailOpened {
        seq: u64,
        backend: PlaybackBackend,
        detail: ContainerDetailData,
        extra_meta: Option<DetailExtraMeta>,
    },
    SleepTimerCheckDue {
        gen: u64,
    },
    WebAmStatusUpdated(WebAmStatus),
    NativeAmMediaTokenUpdated {
        epoch: u64,
        account_id: Option<String>,
        token: Option<String>,
        warning: Option<String>,
    },
    SpotifyStatusUpdated(spotify_player::SpotifyWebStatus),
    SpotifyAccountVerified {
        token: String,
        auth_epoch: u64,
        info: spotify_api::SpotifyAccountInfo,
    },
    SpotifyDirectDetailOpened {
        seq: u64,
        backend: PlaybackBackend,
        detail: ContainerDetailData,
    },
    ResolvedArtistNav {
        backend: PlaybackBackend,
        kind: String,
        id: String,
        name: String,
    },
    ResolvedArtistNavFailed {
        backend: PlaybackBackend,
        name: String,
    },
    ResolvedAlbumNav {
        backend: PlaybackBackend,
        kind: String,
        id: String,
        name: String,
    },
    PlaylistTransferProgress {
        gen: u64,
        completed: usize,
        matched: usize,
        fallback_imported: usize,
        fallback_failed: usize,
        fallback_cloud_uploaded: usize,
        total: usize,
        phase_label: String,
        current_name: String,
    },
    PlaylistTransferDone {
        gen: u64,
        ok: bool,
        message: String,
        target_backend: PlaybackBackend,
        created_playlist_id: Option<String>,
        matched_tracks: Vec<AgentTrackInput>,
        unmatched_tracks: Vec<AgentTrackInput>,
        fallback_imported: usize,
        fallback_failed: usize,
        fallback_cloud_uploaded: usize,
        used_fallback_sync: bool,
    },
    ListenTogetherCreated(Result<ListenTogetherStatus, String>),
    ListenTogetherJoined(Result<(ListenTogetherStatus, Vec<AgentTrackInput>), String>),
    ListenTogetherStatusPolled(Result<ListenTogetherStatus, String>),
    ListenTogetherPlaylistLoaded(Result<Vec<AgentTrackInput>, String>),
    ListenTogetherInvitesLoaded(Result<Vec<ListenTogetherInvite>, String>),
    ListenTogetherMutualFriendsLoaded(Result<Vec<ListenTogetherFriend>, String>),
    ListenTogetherFriendInvited {
        friend_uid: u64,
        friend_name: String,
        res: Result<Option<ListenTogetherStatus>, String>,
    },
    ListenTogetherShortLinkResolved(Result<ParsedListenInvite, String>),
    ListenTogetherEnded(Result<bool, String>),
    ListenTogetherRemoteLoadSettled {
        song_id: String,
        remote_seq: i64,
        ok: bool,
        error: Option<String>,
    },
    ListenTogetherCommandError {
        code: i64,
        message: String,
    },
    /// The internet can be reached again.
    BackOnline,
    /// Folders are not watched since a drive was released.
    LocalFoldersUnwatched,
    NetEaseBrowseCategoryLoaded {
        category: String,
        res: Result<Vec<PlatformCard>, String>,
    },
    /// `account` is the `NetEaseInboxUiState::account` the answer was asked for.
    NetEaseInboxMarkedRead {
        account: u64,
        res: Result<(), String>,
    },
    NetEaseInboxUnreadLoaded {
        account: u64,
        counts: netease_api::NeMsgUnreadCounts,
    },
    NetEaseInboxConversationsLoaded {
        account: u64,
        res: Result<Vec<netease_api::NePrivateConversation>, String>,
    },
    NetEaseInboxThreadLoaded {
        account: u64,
        peer_uid: u64,
        res: Result<Vec<netease_api::NePrivateMessageItem>, String>,
    },
    NetEaseInboxSendFinished {
        account: u64,
        peer_uid: u64,
        text: String,
        res: Result<(), String>,
    },
    NetEaseInboxNoticesLoaded {
        account: u64,
        tab: u8,
        res: Result<Vec<netease_api::NeNoticeItem>, String>,
    },
    NetEasePlaylistCreated(Result<(String, String), String>),
    NetEaseLikedIdsLoaded(std::collections::HashSet<String>),
    NetEaseLikeFailed {
        song_id: String,
        revert_to: bool,
        error: String,
    },
    AmFavoritedIdsLoaded(std::collections::HashSet<String>),
    AmFavoriteFailed {
        song_id: String,
        revert_to: bool,
        error: String,
    },
    AmAutoAddPendingCountUpdated(usize),
    AmPendingSyncUpserted(am_import::AmPendingSyncEntry),
    AmVirtualPlaylistCreated(am_import::VirtualPlaylist),
    AmPlaylistTracksMutated {
        playlist_id: String,
        notice: String,
    },
    AmSidebarPlaylistsCacheRefreshed {
        epoch: u64,
        cards: Vec<MediaCardItem>,
    },
    AmSyncEntryStatusUpdated {
        entry_id: String,
        status: am_import::AmSyncVerifyStatus,
        synced_lib_id: Option<String>,
        linked_playlist_ids: Vec<String>,
        auto_add_filename: Option<String>,
        last_error: Option<String>,
    },
    AmSyncVerifyProgress {
        status_text: String,
    },
    AmSyncVerifyFinished {
        verified_count: usize,
        local_only_count: usize,
        failed_count: usize,
        playlist_linked_count: usize,
        playlist_id: Option<String>,
        affected_playlist_ids: Vec<String>,
        summary: String,
        is_err: bool,
    },
    LocalAmUploadDone {
        ok_count: usize,
        fail_count: usize,
        skipped_existing_count: usize,
        first_title: String,
        err_summary: Option<String>,
    },
    NetEasePersonalFmBatchLoaded {
        gen: u64,
        is_initial: bool,
        result: Result<Vec<AgentTrackInput>, String>,
    },
    LocalPlayHistoryLoaded(PlayHistoryDiskStore),
    PlayHistoryLoaded {
        backend: PlaybackBackend,
        bundle: PlayHistoryBundle,
    },
    BackendHomeSectionsLoaded {
        backend: PlaybackBackend,
        data: HomePageData,
    },
    CommentsLoaded {
        epoch: u64,
        track_key: String,
        result: crate::comments::CommentsPageResult,
    },
    BiliVideoMetaLoaded {
        epoch: u64,
        track_id: String,
        seamless: bool,
        res: Result<crate::bilibili_api::BiliVideoAndDanmakuMeta, String>,
    },
    BiliDanmakuLoaded {
        epoch: u64,
        cid: u64,
        res: Result<Vec<crate::bili_danmaku::DanmakuItem>, String>,
    },
    CacheOverviewLoaded(CacheOverviewSnapshot),
    PlatformCacheCleared {
        category_id: &'static str,
        freed_bytes: u64,
        snapshot: CacheOverviewSnapshot,
    },
    SupportersLoaded(Result<Vec<crate::supporters::SupporterEntry>, String>),
    SupporterAvatarLoaded {
        key: String,
        bytes: Vec<u8>,
    },
    SupporterAvatarFailed {
        key: String,
    },
    BiliHomeFeedLoaded {
        epoch: u64,
        tab: BiliHomeTab,
        append: bool,
        res: Result<Vec<crate::bilibili_api::BiliFeedVideoItem>, String>,
    },
    BiliHomeSeeded {
        items: Vec<crate::bilibili_api::BiliFeedVideoItem>,
    },
    BiliMessageUnreadLoaded(crate::bilibili_api::BiliMessageUnread),
    BiliMessagesLoaded {
        epoch: u64,
        tab: crate::bilibili_api::BiliMessageTab,
        res: Result<Vec<crate::bilibili_api::BiliMessageItem>, String>,
    },
    BiliDynamicLoaded {
        epoch: u64,
        append: bool,
        res: Result<crate::bilibili_api::BiliDynamicPage, String>,
    },
    BiliFavoriteFoldersLoaded {
        epoch: u64,
        res: Result<Vec<crate::bilibili_api::BiliCard>, String>,
    },
    BiliFavoriteTracksLoaded {
        epoch: u64,
        folder_id: String,
        append: bool,
        /// Tracks of this batch and the page to continue from.
        res: Result<(Vec<AgentTrackInput>, Option<u32>), String>,
    },
    BiliFavDetailMoreLoaded {
        folder_id: String,
        /// Tracks shown when the batch was requested.
        shown: usize,
        res: Result<(Vec<AgentTrackInput>, Option<u32>), String>,
    },
    BiliFollowingPartsLoaded {
        track_id: String,
        parts: Vec<AgentTrackInput>,
    },
    BiliVideoFavStatusLoaded {
        bvid: String,
        favored: bool,
    },
    BiliVideoFavRemoveAsk {
        bvid: String,
        folders: Vec<(String, String)>,
    },
    BiliVideoPageInfoLoaded {
        epoch: u64,
        bvid: String,
        res: Result<crate::bilibili_api::BiliVideoPageInfo, String>,
    },
    BiliVideoCommentsLoaded {
        epoch: u64,
        sort: crate::comments::CommentSortTab,
        append: bool,
        res: crate::comments::CommentsPageResult,
    },
    BiliVideoLikeResult {
        bvid: String,
        liked: bool,
        err: Option<String>,
    },
    BiliVideoCoinStateLoaded {
        bvid: String,
        res: Result<bool, String>,
    },
    BiliVideoCoinResult {
        bvid: String,
        coined: bool,
        err: Option<String>,
    },
    BiliUpFollowResult {
        mid: u64,
        followed: bool,
        err: Option<String>,
    },
    BiliDanmakuSent {
        cid: u64,
        item: Option<crate::bili_danmaku::DanmakuItem>,
        err: Option<String>,
    },
    BiliSponsorSegmentsLoaded {
        epoch: u64,
        bvid: String,
        cid: u64,
        segments: Vec<crate::bili_sponsorblock::SponsorSegment>,
    },
    BiliCloudDanmakuFiltersLoaded(Result<Vec<String>, String>),
}

#[derive(Clone, Debug, Default)]
pub struct SupportersState {
    pub items: Vec<crate::supporters::SupporterEntry>,
    pub loading: bool,
    pub error: Option<String>,
    pub fetched_at: Option<std::time::Instant>,
    pub requested_avatars: std::collections::HashSet<String>,
    pub avatar_bytes: std::collections::HashMap<String, Vec<u8>>,
}

#[derive(Clone, Debug, Default)]
pub struct DetailExtraMeta {
    pub creator: Option<(String, String, String)>, // (name, kind, id)
    pub extra_tags: Vec<String>,
    pub initial_track_index: Option<usize>,
    pub is_subscribed: Option<bool>,
    pub about: DetailAbout,
}

impl DetailExtraMeta {
    pub(in crate::app_ui) fn from_platform_detail(det: &PlatformDetail) -> Self {
        let creator = det
            .creator_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|name| {
                let kind = det.creator_kind.as_deref().unwrap_or("").trim();
                let id = det.creator_id.as_deref().unwrap_or("").trim();
                if !kind.is_empty() && !id.is_empty() {
                    Some((name.to_string(), kind.to_string(), id.to_string()))
                } else {
                    None
                }
            });
        Self {
            creator,
            extra_tags: det.extra_tags.clone(),
            initial_track_index: det.initial_track_index,
            is_subscribed: det.is_subscribed,
            about: DetailAbout::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CachedSmtcEnrichment {
    pub adam_id: String,
    pub artwork_url: Option<String>,
    pub audio_quality: Option<String>,
    pub stream_specs: Option<audio_viz::StreamAudioSpecs>,
    pub validated_with_dur: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiliVideoPopover {
    Quality,
    Codec,
    DanmakuSettings,
    PlayerSettings,
    Volume,
}

/// Question the video page asks before an action that cannot simply be clicked away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BiliVideoConfirm {
    Coin,
    /// Folders `(id, title)` the video would be removed from.
    RemoveFavorites(Vec<(String, String)>),
}

#[derive(Clone, Copy, Debug)]
pub enum ActiveDrag {
    FieldTextSelect,
    LyricsSeek(RectF),
    LyricsVolume(RectF),
    MiniPlayerSeek(RectF),
    PopoverVolume(RectF),
    VerticalVolume(RectF),
    BiliDanmakuOpacity(RectF),
    BiliDanmakuFontScale(RectF),
    BiliPortraitSwipe {
        start_y: f32,
        cur_y: f32,
        dragged: bool,
    },
    BiliCarousel {
        start_x: f32,
        cur_x: f32,
        dragged: bool,
    },
    WindowCornerRadius(RectF),
    AnimationSpeed(RectF),
    LiquidGlassRefraction(RectF),
    LiquidGlassDispersion(RectF),
    LiquidGlassOpacity(RectF),
    LiquidGlassBlur(RectF),
    AppleParkPreviewScroll {
        start_y: f32,
        start_scroll: f32,
    },
    FrostedGlassOpacity(RectF),
    FrostedGlassResolution(RectF),
    CustomBgRed(RectF),
    CustomBgGreen(RectF),
    CustomBgBlue(RectF),
    CustomBgDim(RectF),
    CustomBgBlur(RectF),
    CustomBgScale(RectF),
    CustomBgOffsetX(RectF),
    CustomBgOffsetY(RectF),
    SidebarTransparency(RectF),
    CustomBgGradientAngle(RectF),
    VizCustomFps(RectF),
    LyricsCustomFps(RectF),
    LyricsFontScale(RectF),
    PluginSlider,
    ThemeColorChannel(ThemeColorTarget, RgbChannel, RectF),
    LiquidGlassTintAlpha(RectF),
    DesktopLyricsOpacity(RectF),
    DesktopLyricsGlowIntensity(RectF),
    LyricsBlossomGlowBoost(RectF),
    LyricsBackdropSensitivity(RectF),
    LyricsBackdropSpeed(RectF),
    LyricsBackdropSaturation(RectF),
    LyricsBackdropManualScrim(RectF),
    LyricsBackdropManualBlur(RectF),
    PageScrollbar {
        track: RectF,
        thumb_h: f32,
        grab_offset_y: f32,
    },
    AlphaIndexScrub(RectF),
    DolbyHead {
        last_x: f32,
        last_y: f32,
    },
    DolbyObjectClick,
    DolbyGainSlider {
        id: u16,
        slider: RectF,
    },
    DolbyMarquee {
        start_x: f32,
        start_y: f32,
    },
    CompactTabBar {
        track: RectF,
        press_x: f32,
        press_at: std::time::Instant,
        initial_tab_idx: usize,
        dragged: bool,
    },
    QueueRow(QueueRowDrag),
    SearchTextSelect,
}

/// Which user-customizable color slot a Settings control edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeColorTarget {
    /// Primary accent (`强调色`).
    Accent,
    /// Primary canvas background (`背景`).
    Canvas,
    /// Sidebar & card surface (`表面`).
    Surface,
    /// Primary & derived text ink (`文字`).
    Text,
    /// `液态玻璃底色` (`AppSettings::liquid_glass_tint_rgb`).
    GlassTint,
    /// `已唱歌词颜色` (`AppSettings::desktop_lyrics_sung_color`).
    DesktopLyricsSung,
    /// `未唱歌词颜色` (`AppSettings::desktop_lyrics_unsung_color`).
    DesktopLyricsUnsung,
}

impl ThemeColorTarget {
    #[inline]
    pub const fn from_role(role: ThemeColorRole) -> Self {
        match role {
            ThemeColorRole::Accent => Self::Accent,
            ThemeColorRole::Canvas => Self::Canvas,
            ThemeColorRole::Surface => Self::Surface,
            ThemeColorRole::Text => Self::Text,
        }
    }

    #[inline]
    pub const fn as_role(self) -> Option<ThemeColorRole> {
        match self {
            Self::Accent => Some(ThemeColorRole::Accent),
            Self::Canvas => Some(ThemeColorRole::Canvas),
            Self::Surface => Some(ThemeColorRole::Surface),
            Self::Text => Some(ThemeColorRole::Text),
            Self::GlassTint | Self::DesktopLyricsSung | Self::DesktopLyricsUnsung => None,
        }
    }
}

/// Active gradient stop being edited in Settings -> Appearance -> Solid / Gradient background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CustomBgGradientStop {
    #[default]
    Start,
    Mid,
    End,
}

impl CustomBgGradientStop {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Start => "起点色",
            Self::Mid => "中间色",
            Self::End => "终点色",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RgbChannel {
    R,
    G,
    B,
}

impl RgbChannel {
    pub const ALL: [Self; 3] = [Self::R, Self::G, Self::B];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::R => 0,
            Self::G => 1,
            Self::B => 2,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SleepTimerMode {
    #[default]
    Off,
    Minutes {
        total_minutes: u32,
        deadline: Instant,
    },
    EndOfTrack {
        armed_track_key: String,
    },
}

impl SleepTimerMode {
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn remaining_sec(&self) -> Option<u64> {
        match self {
            Self::Minutes { deadline, .. } => {
                let now = Instant::now();
                Some(deadline.saturating_duration_since(now).as_secs())
            }
            _ => None,
        }
    }

    pub fn short_badge(&self) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Minutes { .. } => {
                let rem = self.remaining_sec().unwrap_or(0);
                let m = rem / 60;
                let s = rem % 60;
                Some(format!("⏱ {:02}:{:02}", m, s))
            }
            Self::EndOfTrack { .. } => Some("播完后".to_string()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NasEditorState {
    pub open: bool,
    pub kind: LocalSourceKind,
    pub path_or_url: String,
    pub username: String,
    pub password: String,
    /// `Some(0)`=path/url, `Some(1)`=username, `Some(2)`=password
    pub focused_field: Option<u8>,
    pub field_rects: [RectF; 3],
    pub testing: bool,
    pub test_result: Option<(bool, String)>,
}

#[derive(Clone, Debug)]
pub enum UiAction {
    SwallowClick,
    WindowMinimize,
    WindowToggleMaximize,
    WindowClose,
    ToggleFullscreen,
    ToggleMinimalMode,
    ExitMinimalModeAndOpenLyrics,
    ToggleMinimalSectionDiscover,
    ToggleMinimalSectionLibrary,
    ToggleMinimalSectionPlaylists,
    ToggleMinimalSectionBiliSeasons,
    MinimalOpenRoute(PageRoute),
    MinimalNavigateBack,
    Navigate(PageRoute),
    OpenContainerFromCard {
        kind: String,
        id: String,
        title_hint: String,
        artwork_url: Option<String>,
        motion_video_url: Option<String>,
        card_rect: RectF,
        card_radius: f32,
    },
    CoverFlowSelect(i32),
    ToggleAlbumsCoverFlow,
    NavigateBack,
    ToggleSidebar,
    ToggleSidebarEdit,
    ToggleSidebarItemHidden(String),
    ToggleSectionLibrary,
    ToggleSectionPlaylists,
    ToggleSectionBiliSeasons,
    ToggleSectionNeSubPlaylists,
    ToggleMinimalSectionNeSubPlaylists,
    OpenNetEaseCreatePlaylist,
    CloseNetEaseCreatePlaylist,
    SubmitNetEaseCreatePlaylist,
    OpenNetEaseInbox,
    CloseNetEaseInbox,
    NetEaseInboxSetTab(u8),
    NetEaseInboxOpenThread {
        peer_uid: u64,
        nickname: String,
        avatar_url: Option<String>,
    },
    NetEaseInboxBackToList,
    NetEaseInboxFocusComposer,
    NetEaseInboxSend,
    NetEaseInboxMarkAllRead,
    NetEaseInboxRefresh,
    FocusSearch,
    ClearSearch,
    SetSearchFilter(u8),
    SetArtistReleaseTab(usize),
    RunSearchQuery(String),
    ClearRecentSearches,
    RemoveRecentSearch(String),
    PlayContainer {
        kind: String,
        id: String,
        shuffle: bool,
    },
    PlayDetailTracks {
        start_index: usize,
        shuffle: bool,
    },
    PlayTrackList {
        source: TrackListSource,
        index: usize,
    },
    PlaySingleTrack(AgentTrackInput),
    AddContainerToLibrary {
        kind: String,
        id: String,
    },
    AddSongToLibrary(String),
    RemoveSongFromLibrary {
        id: String,
        title: String,
    },
    RemoveContainerFromLibrary {
        kind: String,
        id: String,
        title: String,
    },
    RemoveTrackFromPlaylist {
        playlist_id: String,
        playlist_kind: String,
        playlist_name: String,
        track: AgentTrackInput,
    },
    TogglePlayPause,
    PrevTrack,
    NextTrack,
    SeekRatio(f64),
    SetVolumeRatio(f64),
    ScrubMiniPlayerSeek(RectF),
    ScrubPopoverVolume(RectF),
    ScrubVerticalVolume(RectF),
    ScrubPageScrollbar {
        track: RectF,
        thumb: RectF,
    },
    ScrubAlphaIndex(RectF),
    ToggleShuffleMode,
    ToggleRepeatMode,
    ToggleLyricsOverlay,
    ToggleQueuePopover,
    ToggleMorePopover,
    OpenQrZoomModal,
    CloseQrZoomModal,
    JumpQueueIndex(usize),
    RemoveQueueIndex(usize),
    ClearUpcomingQueue,
    RefreshCurrentView,
    RefreshPlaylistsManual,
    ClearSourcePlaylistCacheAndRefresh,
    RefreshCurrentDetail,
    // Downloads actions
    OpenDownloadsFolder,
    OpenLogsFolder,
    TogglePauseDownloads(bool),
    RevealDownload(String),
    PlayDownload(String),
    DeleteDownload(String),
    // Custom Audio Sources & Track Download Manager actions
    FocusCustomSourceUrlInput,
    CustomSourceImportUrl,
    CustomSourceImportLocalFile,
    CustomSourceSetActive(String),
    CustomSourceToggleEnabled(String, bool),
    CustomSourceRefreshOnline(String),
    CustomSourceRefreshCatalog(String),
    CustomSourceDelete(String),
    SetCustomSourceQuality(String),
    SetCustomSourcePlatformQuality(String, Option<String>),
    ToggleCustomSourcePerPlatformExpanded,
    FocusCustomSourceQualityInput,
    ApplyCustomSourceQualityInput,
    SelectCustomSourceQualityTargetPlatform(Option<String>),
    SetDownloadQualitySettingsBackend(PlaybackBackend),
    SetDownloadAppleMusicQuality(crate::backends::AppleMusicDownloadQuality),
    SetDownloadNetEaseQuality(NetEaseQuality),
    SetDownloadQQQuality(QQQuality),
    SetDownloadKuGouQuality(KuGouQuality),
    SetDownloadBiliQuality(BilibiliQuality),
    SetDownloadSpotifyQuality(SpotifyQuality),
    SetDownloadCustomSourceQuality(String),
    SetDownloadCustomSourcePlatformQuality(String, Option<String>),
    ToggleDownloadCustomSourcePerPlatformExpanded,
    FocusDownloadCustomSourceQualityInput,
    ApplyDownloadCustomSourceQualityInput,
    SelectDownloadCustomSourceQualityTargetPlatform(Option<String>),
    DownloadTrack(AgentTrackInput),
    CancelDownloadTask(u64),
    RetryDownloadTask(u64),
    ClearFinishedDownloads,
    ToggleDownloadEmbedTags,
    ToggleDownloadEmbedLyrics,
    ToggleDownloadExportLrc,
    PickDownloadDir,
    OpenTrackDownloadDir,
    RevealDownloadedFile(String),
    // Plugins & Extensions actions (Phase 1b)
    PluginFocusInput(page_plugins::PluginFocusedInput),
    PluginImportUrl,
    PluginImportFile,
    PluginImportFolder,
    PluginRescan,
    PluginOpenDir,
    PluginOpenItemDir(String),
    PluginOpenConfigFile(String),
    PluginOpenEntryFile(String),
    PluginSetEnabled {
        id: String,
        enabled: bool,
    },
    PluginToggleExpand(String),
    PluginTrust(String),
    PluginResetBreaker(String),
    PluginReloadOne(String),
    PluginRemove(String),
    PluginSetConfigBool {
        id: String,
        key: String,
        value: bool,
    },
    PluginSetConfigNumber {
        id: String,
        key: String,
        value: f64,
    },
    PluginScrubSlider {
        id: String,
        key: String,
        bar: RectF,
        min: f64,
        max: f64,
        step: f64,
    },
    PluginSetConfigString {
        id: String,
        key: String,
        value: String,
    },
    PluginSaveSecret {
        id: String,
        key: String,
    },
    PluginDeleteSecret {
        id: String,
        key: String,
    },
    PluginPickFolderField {
        id: String,
        key: String,
    },
    PluginClearFolderField {
        id: String,
        key: String,
    },
    PluginInvokeSchemaAction {
        id: String,
        key: String,
        label: String,
    },
    // Plugins & Extensions runtime wiring actions (Phase 2b)
    PluginInvokeMenuAction {
        plugin_id: String,
        action_id: String,
        target: crate::plugins::js_host::PluginMenuTarget,
        payload_json: String,
    },
    PluginSchemaAction {
        plugin_id: String,
        key: String,
    },
    SelectPluginBackend(backends::BackendId),
    // Declarative JSON UI slot layout actions
    LayoutOpenFile,
    LayoutReload,
    LayoutResetDefault,
    // --- Phase 5 Companion Gateway ---
    ToggleCompanionGateway,
    CopyCompanionToken,
    ResetCompanionToken,
    // Settings actions
    SettingsJumpSection(settings_nav::SettingsSectionId),
    SettingsNavigateRoot,
    OpenSettingsSubpage(settings_nav::SettingsSectionId),
    OpenSettingsDetail(settings_nav::SettingsDetailPage),
    CloseSettingsDetail,
    /// Shows the confirmation for a destructive action and runs it once it is accepted.
    AskBefore(Box<UiAction>),
    // --- Phase 3 Theme & Lyrics Presets ---
    ApplyDefaultThemePack,
    ImportThemePackFile,
    ExportThemePackFile,
    ApplyDiscoveredThemePlugin(String),
    ImportLyricsPresetFile,
    ExportLyricsPresetFile,
    ApplyDiscoveredLyricsPlugin(String),
    RefreshSupporters,
    // --- Phase 4 Lyrics View Engine ---
    SetLyricsViewEngine(crate::plugins::lyrics_canvas::LyricsViewEngine),
    SetAppLanguage(AppLanguage),
    SetThemeMode(AppThemeMode),
    SetPlaybackBackend(PlaybackBackend),
    StartWebAmLogin,
    NativeAmLoginSubmit,
    NativeAmLoginCancel,
    NativeAmLogout,
    StartSpotifyLogin,
    ToggleSpotifyWindow,
    SyncSpotifyToken,
    PasteSpotifyToken,
    VerifySpotifyAccount,
    ShutdownSpotify,
    LogoutSpotify,
    SetSpotifyQuality(SpotifyQuality),
    StartNetEaseQrLogin,
    CancelNetEaseQrLogin,
    PasteNetEaseCookie,
    ClearNetEaseAuth,
    SetNetEaseQuality(NetEaseQuality),
    ToggleNetEaseScrobble,
    OpenWebNetEase,
    OpenWebQQMusic,
    StartQQQrLogin(qq_api::QQQrLoginMode),
    CancelQQQrLogin,
    PasteQQCookie,
    ClearQQAuth,
    SetQQQuality(QQQuality),
    // Local / NAS source manager & standalone Local Music actions
    PickLocalFolder,
    PickLyricsLibraryDir,
    RemoveLyricsLibraryDir(String),
    PickLocalAudioFiles,
    SetLocalMusicSubTab(LocalMusicSubTab),
    SetLocalMusicTab(LocalMusicTab),
    OpenLocalMusicDownloadsTab,
    SelectLocalMasterGroup {
        tab: LocalMusicTab,
        key: String,
    },
    PlayLocalVisibleTracks {
        index: usize,
    },
    OpenLocalVisibleTrackContextMenu {
        index: usize,
        anchor: RectF,
    },
    CycleLocalSortColumn(LocalMusicSortColumn),
    SetLocalSortMode(LocalMusicSortMode),
    EnterLocalBatchMode,
    ExitLocalBatchMode,
    LocalBatchToggleTrack(String),
    LocalBatchToggleSelectAll,
    LocalBatchPlaySelected,
    LocalBatchQueueNextSelected,
    LocalBatchTogglePlaylistMenu,
    LocalBatchClosePlaylistMenu,
    LocalBatchAddToPlaylist {
        playlist_id: Option<String>,
        playlist_name: String,
    },
    LocalBatchRemoveSelected,
    LocalPlaylist(LocalPlaylistAction),
    PlayLocalMusicShuffled,
    FocusLocalFilter,
    ClearLocalFilter,
    ToggleLocalSourcesChips,
    ToggleLocalMoreMenu,
    CloseLocalMoreMenu,
    BatchMatchLocalMetadata,
    OpenLocalFolderPickerModal,
    CloseLocalFolderPickerModal,
    ToggleLocalFolderModalEntry(usize),
    AddFolderInLocalFolderModal,
    ConfirmLocalFolderPickerModal,
    RevealLocalTrackInExplorer(String),
    ToggleNasEditor,
    SetNasEditorKind(LocalSourceKind),
    FocusNasField(u8),
    TestNasConnection,
    SaveNasSource,
    RemoveLocalSource(String),
    RescanLocalLibrary,
    RescanLocalMedia,
    OpenSettingsForLocalNas,
    // Bilibili Audio actions
    StartBiliQrLogin,
    CancelBiliQrLogin,
    PasteBiliCookie,
    VerifyBiliAccount,
    ClearBiliAuth,
    SetBiliQuality(BilibiliQuality),
    SetBiliCdnPref(BilibiliCdnPref),
    ToggleBiliPreferDolby,
    ToggleBiliReportHistory,
    OpenWebBilibili,
    // KuGou Music actions
    StartKuGouQrLogin(kugou_api::KuGouQrLoginMode),
    CancelKuGouQrLogin,
    PasteKuGouCookie,
    VerifyKuGouAccount,
    ClearKuGouAuth,
    SetKuGouQuality(KuGouQuality),
    OpenWebKuGou,
    // Unified HomeSection & Listening History actions
    ToggleHomeShelfExpand(String),
    /// Scrolls a shelf by one page of cards.
    PageShelf { key: u64, forward: bool },
    OpenShelfMore(ShelfMoreTarget),
    PlayShelfTrack {
        from_browse: bool,
        section_index: usize,
        track_index: usize,
    },
    SetPlayHistoryTab(PlayHistoryTab),
    ClearLocalPlayHistory,
    PlayHistoryTrackList {
        tab: PlayHistoryTab,
        index: usize,
    },
    // Sleep timer (`0`=off, `15`/`30`/`45`/`60`=minutes, `999`=end of track)
    SetSleepTimer(u32),
    SetStorefront(String),
    ToggleAmNativeGuideExpanded,
    SyncOfficialClientAccount,
    CheckDrmHealth,
    RunDrmRepair,
    OpenDrmFixRepo,
    OpenSettingsToDiagnostics,
    VerifyAmpCommandTable,
    OpenAppleMusicStore,
    ClearPlaybackMismatchErrors,
    FocusTokenBox,
    PasteUserToken,
    OpenWebAppleMusic,
    VerifyUserToken,
    ClearUserToken,
    SetUseBuiltinService(bool),
    DisconnectBuiltinService,
    SetStreamingQuality {
        lossless: bool,
        quality: i64,
    },
    SetAtmosMode(i64),
    ToggleSoundCheck,
    ToggleCrossfade,
    ToggleSmtcPublish,
    ToggleGlobalHotkeys,
    StartRecordGlobalHotkey(GlobalHotkeySlot),
    ResetGlobalHotkeys,
    RestartCurrentTrack,
    AdjustVolumeStep(f64),
    ToggleMute,
    LikeCurrentTrack,
    ToggleNetEaseTrackLike(AgentTrackInput),
    ToggleTrackFavorite(AgentTrackInput),
    ToggleMainWindowVisibility,
    SelectGlobalHotkeySlot(GlobalHotkeySlot),
    SetGlobalHotkeyEditorLayer(u32),
    BindGlobalHotkeyFromKey {
        slot: GlobalHotkeySlot,
        modifiers: u32,
        vk: u16,
    },
    ClearGlobalHotkey(GlobalHotkeySlot),
    ToggleGlobalHotkeySlotEnabled(GlobalHotkeySlot),
    ToggleAmExclusiveMode,
    ToggleLocalBitPerfect,
    SetAmExclusiveHardwareBufferMs(u32),
    ToggleAmExclusiveAllowResampling,
    SelectOutputDevice(String),
    ToggleOutputDevicePopover,
    CloseOutputDevicePopover,
    SelectFollowSystemDefaultOutput,
    SetCloseWindowAction(CloseWindowAction),
    ClosePromptToggleRemember,
    ClosePromptChoose(CloseWindowAction),
    ClosePromptCancel,
    ConfirmPromptAccept,
    StartNetEaseHeartbeatMode {
        song_id: Option<String>,
        playlist_id: Option<String>,
    },
    SetVizFpsCap(FpsCap),
    SetLyricsFpsCap(FpsCap),
    SetVizCustomFps(u32),
    ScrubVizCustomFps(RectF),
    SetLyricsCustomFps(u32),
    ScrubLyricsCustomFps(RectF),
    ToggleLyricsLimitUnfocusedFps,
    SetWindowCornerRadius(f32),
    ScrubWindowCornerRadius(RectF),
    SetAnimationSpeed(f32),
    ScrubAnimationSpeed(RectF),
    ToggleLiquidGlass,
    SetUiSurfaceStyle(UiSurfaceStyle),
    SetFrostedGlassOpacity(f32),
    ScrubFrostedGlassOpacity(RectF),
    SetFrostedGlassResolution(f32),
    ScrubFrostedGlassResolution(RectF),
    SetFrostedGlassBorderLightInDark(bool),
    SetFrostedGlassBorderLightInLight(bool),
    SetLiquidGlassStyle(LiquidGlassStyle),
    ScrubLiquidGlassRefraction(RectF),
    ScrubLiquidGlassDispersion(RectF),
    SetLiquidGlassOpacity(f32),
    ScrubLiquidGlassOpacity(RectF),
    SetLiquidGlassBlur(f32),
    ScrubLiquidGlassBlur(RectF),
    ToggleLiquidGlassScatter,
    DragAppleParkPreview(RectF),
    SetCustomBgMode(CustomBgMode),
    SetCustomBgColor([u8; 3]),
    ToggleCustomBgGradient,
    SetCustomBgGradientStop(CustomBgGradientStop),
    ToggleCustomBgGradientMid,
    SetCustomBgGradientAngle(f32),
    ScrubCustomBgGradientAngle(RectF),
    ScrubCustomBgRed(RectF),
    ScrubCustomBgGreen(RectF),
    ScrubCustomBgBlue(RectF),
    ScrubCustomBgDim(RectF),
    ScrubCustomBgBlur(RectF),
    SetCustomBgFitMode(crate::custom_bg::CustomBgFitMode),
    ScrubCustomBgScale(RectF),
    ScrubCustomBgOffsetX(RectF),
    ScrubCustomBgOffsetY(RectF),
    ScrubSidebarTransparency(RectF),
    /// Applies one of the curated 1-click theme presets (`THEME_PRESETS[idx]`).
    ApplyThemePreset(usize),
    /// Switches the active 4-slot theme color editor tab (`强调色 | 背景 | 表面 | 文字`).
    SetActiveThemeRole(ThemeColorRole),
    /// Resets all 4 custom theme slots for the active appearance back to built-in defaults.
    /// Sets (`Some`) or resets to default (`None`) the accent, palette slot, or Liquid Glass tint color.
    SetThemeColor(ThemeColorTarget, Option<[u8; 3]>),
    ToggleThemeColorRgb(ThemeColorTarget),
    ScrubThemeColorChannel(ThemeColorTarget, RgbChannel, RectF),
    ScrubLiquidGlassTintAlpha(RectF),
    PickCustomBgFile,
    ClearCustomBgFile,
    TogglePageCache,
    NudgeLyricsOffset(f64),
    ResetLyricsOffset,
    ToggleLyricsLeftEnlarged,
    ToggleLyricsCenterAxis,
    CycleLyricsSourceFromMenu,
    SelectLyricsSourceFromMenu(crate::lyrics::LyricsSourcePref),
    ToggleLyricsLatinByWord,
    SetLyricsNonEmphasisEffect(NonEmphasisLyricsEffect),
    ToggleLyricsAutoEmphasis,
    /// Toggles an individual visual effect (`0 = glow`, `1 = scale`, `2 = float_lift`)
    /// for tagged (`auto_detected == false`) or auto-detected (`auto_detected == true`) emphasis.
    ToggleLyricsEmphasisFx {
        auto_detected: bool,
        effect: u8,
    },
    ToggleLyricsAudioQualityBadge,
    /// Toggles an individual audio quality badge field (`0 = codec`, `1 = spec`, `2 = bitrate`).
    ToggleLyricsQualityField(u8),
    SetLyricsLosslessIconStyle(d2d_renderer::QualityIconStyle),
    SetLyricsHiResIconStyle(d2d_renderer::QualityIconStyle),
    ToggleLyricsHiResIconGold,
    ToggleLyricsQualityShowIcon,
    ToggleLyricsQualityShowBorder,
    SetLyricsQualityFillOpacity(u8),
    SetLyricsQualityFillColor(d2d_renderer::QualityBadgeFillColor),
    ToggleLyricsLatinLongWordFloat,
    SetLyricsLatinLetterSpacing(LyricsLatinLetterSpacing),
    SetLyricsLiftDistance(LyricsLiftDistance),
    ToggleLyricsBlossomMotion,
    SetLyricsBlossomLiftLevel(u8),
    SetLyricsBlossomEmphasisVersion(crate::lyrics_blossom::BlossomEmphasisVersion),
    ScrubLyricsBlossomGlowBoost(RectF),
    ToggleLyricsBlossomBaseGlow,
    SetLyricsBlossomEchoMode(crate::lyrics_blossom::BlossomEchoMode),
    ToggleLyricsFrontierWave,
    ToggleLyricsCjkWaveShear,
    ToggleLyricsEndHoldGlow,
    ToggleLyricsDisableBlur,
    ToggleLyricsBlurDownsample,
    SetLyricsCoverClarity(LyricsCoverClarityMode),
    // Adaptive performance policy
    SetPerfPolicyMode(PerfPolicyMode),
    /// Puts every policy parameter except the mode back to its default.
    ResetPerfPolicyParams,
    ToggleMotionArtwork,
    ToggleLiveEqIconSpectrum,
    ToggleAggressiveMemoryRelease,
    TogglePerfMonitorOverlay,
    SetLyricsBackdropStyle(LyricsBackdropStyle),
    CycleLyricsBackdropStyle,
    ToggleLyricsLightweightBackdrop,
    ToggleLyricsBackdropAudio,
    ToggleLyricsBackdropVolumeNorm,
    ScrubLyricsBackdropSensitivity(RectF),
    SetLyricsBackdropPreset(u8),
    CycleLyricsBackdropPreset,
    ScrubLyricsBackdropSpeed(RectF),
    ScrubLyricsBackdropSaturation(RectF),
    ToggleLyricsBackdropAutoScrim,
    ScrubLyricsBackdropManualScrim(RectF),
    ToggleLyricsBackdropAutoBlur,
    ScrubLyricsBackdropManualBlur(RectF),
    ToggleLyricsBackdropRetro,
    ToggleLyricsBackdropReduceMotion,
    ToggleLyricsBackdropPortraitScrim,
    ToggleLyricsBackdropWireframe,
    SetLyricsBackdropStage(BackdropStageView),
    ResetLyricsBackdropDefaults,
    SetVisualRenderTier(VisualRenderTier),
    ToggleLyricsImmersiveMode,
    ToggleLyricsAutoHideTradZhTranslation,
    ToggleLyricsShowTranslation,
    ToggleLyricsShowRomaji,
    ToggleLyricsShowFurigana,
    ToggleDesktopLyrics,
    ToggleDesktopLyricsLocked,
    SetDesktopLyricsLocked(bool),
    ToggleDesktopLyricsAboveTaskbar,
    SetDesktopLyricsFontSize(f32),
    ResetDesktopLyricsPos,
    ToggleDesktopLyricsShowTranslation,
    ToggleDesktopLyricsFloat,
    ToggleDesktopLyricsGlow,
    SetDesktopLyricsGlowIntensity(f32),
    ScrubDesktopLyricsGlowIntensity(RectF),
    ToggleDesktopLyricsMultiVocal,
    SetDesktopLyricsSingleLine(bool),
    SetDesktopLyricsAlign(crate::desktop_lyrics::DesktopLyricsAlign),
    SetDesktopLyricsFontWeight(u16),
    SetDesktopLyricsOpacity(f32),
    ScrubDesktopLyricsOpacity(RectF),
    ToggleDesktopLyricsOutline,
    SetDesktopLyricsLineTransition(crate::desktop_lyrics::DesktopLyricsLineTransition),
    ToggleLiquidGlassShadow,
    ToggleLiquidGlassButtonHover,

    ToggleSidebarButtonsRecessed,
    ToggleSidebarFooterShowUserProfile,
    ToggleSidebarFooterCapsuleButton,
    TogglePlayerBarShowProgressTime,
    TogglePlayerBarVolumeExpanded,
    TogglePlayerBarToggleGlow,
    ToggleUseStarLikeIcon,
    ToggleTaskbarAlbumArtPreview,
    ToggleLyricsAntialiasing,
    SetLyricsAntialiasingMode(d2d_renderer::LyricsAntialiasingMode),
    SetBrowseCategoryFilter(u8),
    ToggleSearchBarGlass,
    ToggleSearchBarRecessed,
    RefreshCacheStats,
    ClearPlatformCache(&'static str),
    CloseSettingsOverlay,
    SetLyricsFontScale(f32),
    ScrubLyricsFontScale(RectF),
    SetLyricsFontWeight(d2d_renderer::LyricsFontWeightPreset),
    ToggleLyricsFontItalic,
    ImportLyricsCustomFont,
    ResetLyricsCustomFont,
    ImportLyricsLatinCustomFont,
    ResetLyricsLatinCustomFont,
    ToggleLyricsLanguageFontPicker,
    ToggleAllLyricsLanguages,
    FocusLyricsLanguageSearch,
    SelectLyricsFontLanguage(String),
    ImportLyricsLanguageCustomFont(String),
    ResetLyricsLanguageCustomFont(String),
    ToggleReduceMotion,
    ToggleReduceTransparency,
    CloseNarrowSidebarOverlay,
    ToggleSidebarFooterPopover,
    CloseSidebarFooterPopover,
    CompactTabPress {
        track: RectF,
        tab_idx: usize,
    },
    // Context menus (`•••`), Artist/Album quick nav, Play Next, Add to Playlist, Cross-Platform Transfer
    OpenTrackContextMenu {
        track: AgentTrackInput,
        anchor: RectF,
    },
    OpenDetailContextMenu {
        anchor: RectF,
    },
    OpenPlaylistCardContextMenu {
        card: MediaCardItem,
        anchor: RectF,
    },
    ExportCurrentDetailJson,
    ExportPlaylistCardJson {
        backend: PlaybackBackend,
        card: MediaCardItem,
    },
    CloseContextMenu,
    PlayNextTrack(AgentTrackInput),
    QueueNextContainer {
        kind: String,
        id: String,
        title_hint: String,
    },
    QueueNextContainerTracks {
        title: String,
        tracks: std::sync::Arc<[AgentTrackInput]>,
    },
    ToggleContextPlaylistSubmenu,
    ToggleContextDisplaySubmenu,
    ToggleContextArtistSubmenu,
    ToggleContextSortSubmenu,
    ToggleContextLyricsSubmenu,
    ToggleContextLyricsSourceExpanded,
    ToggleContextGotoSubmenu,
    ToggleContextGotoArtistsExpanded,
    GoToPlayingSourcePlaylist,
    ToggleMorePopoverArtistSubmenu,
    ToggleMorePopoverGotoSubmenu,
    ToggleMorePopoverGotoArtistsExpanded,
    ToggleMorePopoverAddToSubmenu,
    ToggleMorePopoverSleepSubmenu,
    ToggleMorePopoverDevicesSubmenu,
    OpenArtistMenu { artists: Vec<String> },
    SetDetailSortField(DetailSortField),
    SetDetailSortDescending(bool),
    /// Column title: ascending, descending, back to the list's own order.
    CycleDetailSort(DetailSortField),
    ToggleDetailDescription,
    ToggleAllTopSongs,
    AddTrackToPlaylist {
        playlist_id: String,
        playlist_name: String,
        track: AgentTrackInput,
    },
    GoToArtistByName(String),
    GoToArtistExact(String),
    OpenArtistPicker {
        artists: Vec<String>,
        source_title: String,
    },
    CloseArtistPicker,
    GoToAlbumByName {
        album_name: String,
        artist_name: String,
    },
    OpenPlaylistTransferModal,
    ClosePlaylistTransferModal,
    MinimizePlaylistTransferModal,
    ReopenPlaylistTransferModal,
    CancelPlaylistTransfer,
    SelectTransferTarget(PlaybackBackend),
    ToggleTransferFallbackUpload,
    ToggleTransferNetEaseCloudUpload,
    StartTransferFallbackForUnmatched,
    OpenAmAutoAddFolder,
    UploadLocalFilesToAmLibrary,
    SyncStagedFilesToAppleMusic,
    SyncAmLibraryAndVerify {
        playlist_id: Option<String>,
    },
    CancelAmLibrarySync,
    RetrySyncSinglePendingTrack(String),
    RemovePendingTrackFromPlaylist {
        entry_id: String,
        playlist_id: String,
    },
    DeletePendingSyncEntry(String),
    DeleteVirtualPlaylist(String),
    StartPlaylistTransfer,
    PlayTransferMatchedTracks,
    ImportTrackToAmLibrary {
        track: AgentTrackInput,
        target_playlist: Option<(String, String)>,
    },
    OpenListenTogetherModal,
    CloseListenTogetherModal,
    OpenCommentsModal,
    Comments(CommentsModalAction),
    SearchSetPage(u32),
    SearchNextPage,
    SearchPrevPage,
    ToggleBiliVideoStage,
    OpenBiliVideoStage,
    CloseBiliVideoStage,
    RetryBiliVideoStage,
    ToggleBiliDanmaku,
    SwitchBiliVideoToLyrics,
    ToggleBiliVideoHwAccel,
    SetBiliVideoCodecPref(crate::bilibili_api::BiliVideoCodecPref),
    SetBiliVideoMaxHeight(u32),
    ToggleBiliVideoPopover(BiliVideoPopover),
    CloseBiliVideoPopover,
    ExpandBiliPiP,
    ScrubBiliDanmakuOpacity(RectF),
    ScrubBiliDanmakuFontScale(RectF),
    SetBiliDanmakuOpacity(f32),
    SetBiliDanmakuFontScale(f32),
    SetBiliDanmakuArea(f32),
    SetBiliDanmakuSpeed(f32),
    SetBiliDanmakuMaxVisible(usize),
    ToggleBiliDanmakuFilter(u8),
    ResetBiliDanmakuSettings,
    SetBiliVideoAspectMode(BiliVideoAspectMode),
    ToggleBiliPortraitScrollMode,
    BiliPortraitStepVideo(i32),
    OpenCommentLink(crate::comments::CommentLinkTarget),
    ToggleBiliVideoStats,
    ToggleBiliLoopSingle,
    ToggleBiliMute,
    ToggleBiliVideoFavorite,
    ToggleBiliVideoDesc,
    ToggleBiliVideoCollectionExpand,
    ToggleBiliVideoPartsExpand,
    ToggleBiliVideoLike,
    ToggleBiliVideoDislike,
    CoinBiliVideo,
    AcceptBiliVideoConfirm,
    CancelBiliVideoConfirm,
    ShareBiliVideo,
    ToggleBiliFollowUp,
    ToggleBiliVideoCommentSort,
    RetryBiliVideoComments,
    /// Shows a long comment in full, or folds it again.
    ToggleBiliCommentExpand(String),
    LoadMoreBiliVideoComments,
    UndoBiliSponsorSkip,
    AcceptBiliSponsorSkip,
    DismissBiliSponsorPrompt,
    ToggleBiliSponsorBlock,
    ToggleBiliSponsorBlockAutoSkip,
    ToggleBiliSponsorBlockCategory(crate::bili_sponsorblock::SponsorBlockCategory),
    ToggleBiliDanmakuBlocklist,
    AddBiliDanmakuBlockRule,
    RemoveBiliDanmakuBlockRule(usize),
    SyncBiliDanmakuCloudFilters,
    FocusBiliDanmakuBlockInput,
    SetBiliDanmakuSettingsTab(u8),
    FocusBiliDanmakuInput,
    SubmitBiliDanmaku,
    SelectBiliHomeTab(BiliHomeTab),
    RefreshBiliHomeFeed,
    LoadMoreBiliHomeFeed,
    BiliCarouselStep(i32),
    BiliCarouselSelect(usize),
    PlayBiliVideo {
        track: AgentTrackInput,
        open_stage: bool,
    },
    PlayBiliVideoQueue {
        tracks: std::sync::Arc<Vec<AgentTrackInput>>,
        index: usize,
    },
    /// Row of the open video page's part list (`parts`) or collection list.
    PlayBiliVideoEpisode {
        parts: bool,
        index: usize,
    },
    ToggleBiliUiMode,
    AddBiliToView(String),
    SelectBiliMessageTab(crate::bilibili_api::BiliMessageTab),
    RefreshBiliMessages,
    SelectBiliDynamicFilter(crate::bilibili_api::BiliDynamicFilter),
    SelectBiliDynamicUp(Option<u64>),
    StepBiliDynamicUpStrip(i32),
    LoadMoreBiliDynamic,
    RefreshBiliDynamic,
    SelectBiliFavoriteFolder(String),
    LoadMoreBiliFavorites,
    LoadMoreBiliFavDetail,
    RefreshBiliFavorites,
    LtCreateRoom,
    LtJoinFromClipboard,
    LtJoinInvite {
        room_id: String,
        inviter_id: Option<u64>,
    },
    LtRefreshStatus,
    LtForceResync,
    LtFetchInboxInvites,
    LtFetchMutualFriends,
    LtInviteFriend {
        friend_uid: u64,
        friend_name: String,
    },
    LtSetModalTab(u8),
    LtCopyShareUrl,
    LtSyncRoomPlaylist,
    LtPlayRoomTrack(usize),
    LtEndOrLeaveRoom,
    ImportLocalLyricsFromMenu,
    RematchLocalTrackCover(AgentTrackInput),
    RematchAllLocalCovers,
    RematchCurrentLyrics,
    RematchLocalTrackLyrics(AgentTrackInput),
    WriteLocalTrackTags(AgentTrackInput),
    TogglePodcastSubscription(Box<crate::podcasts_api::PodcastShow>),
    OpenMetadataEditor(Box<AgentTrackInput>),
    CloseMetadataEditor,
    MetadataEditorPickCover,
    MetadataEditorToggleRematch,
    MetadataEditorSave,
    FocusMetadataField(u8),
    CheckForUpdates,
    TogglePlaybackProxy,
    ToggleUpdateProxy,
    FocusNetworkProxyUrl(NetworkProxyTarget),
    SaveNetworkProxyUrl(NetworkProxyTarget),
    ToggleAutoCheckUpdates,
    SetUpdateChannel(updater::UpdateChannel),
    ToggleAutoDownloadSilentInstall,
    OpenUpdateAvailableModal,
    CloseUpdateModal,
    StartAutoUpdateNow,
    SkipThisUpdateVersion,
    DisableAutoCheckUpdates,
    OpenWhatsNewModal,
    DismissWhatsNewModal,
    OpenUrl(String),
    /// Apple Music Web only: toggle the Dolby Atmos renderer.
    ToggleWebAmDolbyBinaural,
    /// Apple Music Web Dolby output mode: 0 binaural, 1 speaker 7.1.4, 2 passthrough.
    SetDolbyOutputMode(u8),
    DismissBanner,
}

/// What a confirmed `ConfirmPrompt` goes on to do.
#[derive(Clone, Debug)]
pub enum ConfirmAction {
    RecycleDownload(String),
    AddLocalFolders(Vec<PathBuf>),
    Run(Box<UiAction>),
}

/// A yes/no question shown in place of the close-window prompt, sharing its modal behaviour.
#[derive(Clone, Debug)]
pub struct ConfirmPrompt {
    pub title: &'static str,
    /// File or folder names, shown as they are and never translated.
    pub subject: String,
    pub note: &'static str,
    pub confirm_label: &'static str,
    /// Destructive questions highlight Cancel, which is then what Enter does.
    pub destructive: bool,
    pub action: ConfirmAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkProxyTarget {
    Playback,
    Updates,
}

#[derive(Clone, Debug, Default)]
pub struct SearchCatalogPayload {
    pub artists: Vec<MediaCardItem>,
    pub albums: Vec<MediaCardItem>,
    pub playlists: Vec<MediaCardItem>,
    pub songs: Vec<AgentTrackInput>,
    pub page: u32,
    pub page_size: u32,
    pub num_pages: u32,
    pub total_results: u32,
    pub has_more: bool,
}

#[derive(Clone, Debug)]
pub struct CachedSearchEntry {
    pub payload: SearchCatalogPayload,
    pub fetched_at: Instant,
    pub last_used: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum LocalMusicSubTab {
    #[default]
    Songs,
    Albums,
    Artists,
    Folders,
    Playlists,
    Downloads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum LocalMusicTab {
    #[default]
    Default,
    Artists,
    Albums,
    Folders,
    Downloads,
}

impl LocalMusicTab {
    #[inline]
    pub fn from_subtab(sub: LocalMusicSubTab) -> Self {
        match sub {
            LocalMusicSubTab::Songs | LocalMusicSubTab::Playlists => Self::Default,
            LocalMusicSubTab::Artists => Self::Artists,
            LocalMusicSubTab::Albums => Self::Albums,
            LocalMusicSubTab::Folders => Self::Folders,
            LocalMusicSubTab::Downloads => Self::Downloads,
        }
    }

    #[inline]
    pub fn to_subtab(self) -> LocalMusicSubTab {
        match self {
            Self::Default => LocalMusicSubTab::Songs,
            Self::Artists => LocalMusicSubTab::Artists,
            Self::Albums => LocalMusicSubTab::Albums,
            Self::Folders => LocalMusicSubTab::Folders,
            Self::Downloads => LocalMusicSubTab::Downloads,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum DetailSortField {
    #[default]
    Default,
    Title,
    Artist,
    Album,
    Duration,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub struct DetailSortMode {
    pub field: DetailSortField,
    pub descending: bool,
}

impl DetailSortMode {
    /// What a click on a column title does: ascending, descending, back to the list's own order.
    pub fn cycled(self, field: DetailSortField) -> Self {
        match (self.field == field, self.descending) {
            (false, _) => Self { field, descending: false },
            (true, false) => Self { field, descending: true },
            (true, true) => Self::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum LocalMusicSortMode {
    #[default]
    Default,
    TitleAsc,
    TitleDesc,
    ArtistAsc,
    ArtistDesc,
    AlbumAsc,
    AlbumDesc,
    DurationAsc,
    DurationDesc,
    SizeAsc,
    SizeDesc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalMusicSortColumn {
    Title,
    Album,
    Duration,
    Size,
}

impl LocalMusicSortMode {
    /// Cycles sort mode when clicking a Local Music table column header:
    /// - `Title`: Default -> TitleAsc -> TitleDesc -> ArtistAsc -> ArtistDesc -> Default
    /// - `Album` / `Duration` / `Size`: Default -> Asc -> Desc -> Default
    #[inline]
    pub const fn cycle_column(self, col: LocalMusicSortColumn) -> Self {
        match col {
            LocalMusicSortColumn::Title => match self {
                Self::TitleAsc => Self::TitleDesc,
                Self::TitleDesc => Self::ArtistAsc,
                Self::ArtistAsc => Self::ArtistDesc,
                Self::ArtistDesc => Self::Default,
                _ => Self::TitleAsc,
            },
            LocalMusicSortColumn::Album => match self {
                Self::AlbumAsc => Self::AlbumDesc,
                Self::AlbumDesc => Self::Default,
                _ => Self::AlbumAsc,
            },
            LocalMusicSortColumn::Duration => match self {
                Self::DurationAsc => Self::DurationDesc,
                Self::DurationDesc => Self::Default,
                _ => Self::DurationAsc,
            },
            LocalMusicSortColumn::Size => match self {
                Self::SizeAsc => Self::SizeDesc,
                Self::SizeDesc => Self::Default,
                _ => Self::SizeAsc,
            },
        }
    }

    #[inline]
    pub const fn active_column(self) -> Option<LocalMusicSortColumn> {
        match self {
            Self::Default => None,
            Self::TitleAsc | Self::TitleDesc | Self::ArtistAsc | Self::ArtistDesc => {
                Some(LocalMusicSortColumn::Title)
            }
            Self::AlbumAsc | Self::AlbumDesc => Some(LocalMusicSortColumn::Album),
            Self::DurationAsc | Self::DurationDesc => Some(LocalMusicSortColumn::Duration),
            Self::SizeAsc | Self::SizeDesc => Some(LocalMusicSortColumn::Size),
        }
    }

    /// Returns `(base_label, optional_arrow)` for a given column header.
    #[inline]
    pub const fn column_header_parts(
        self,
        col: LocalMusicSortColumn,
    ) -> (&'static str, Option<&'static str>) {
        match col {
            LocalMusicSortColumn::Title => match self {
                Self::TitleAsc => ("标题", Some("↑")),
                Self::TitleDesc => ("标题", Some("↓")),
                Self::ArtistAsc => ("歌手", Some("↑")),
                Self::ArtistDesc => ("歌手", Some("↓")),
                _ => ("标题", None),
            },
            LocalMusicSortColumn::Album => match self {
                Self::AlbumAsc => ("专辑", Some("↑")),
                Self::AlbumDesc => ("专辑", Some("↓")),
                _ => ("专辑", None),
            },
            LocalMusicSortColumn::Duration => match self {
                Self::DurationAsc => ("时长", Some("↑")),
                Self::DurationDesc => ("时长", Some("↓")),
                _ => ("时长", None),
            },
            LocalMusicSortColumn::Size => match self {
                Self::SizeAsc => ("大小", Some("↑")),
                Self::SizeDesc => ("大小", Some("↓")),
                _ => ("大小", None),
            },
        }
    }
}

/// The song that was playing when the user chose to import lyrics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LyricsImportSong {
    pub title: String,
    pub artist: String,
    pub key: String,
}

#[derive(Clone, Debug, Default)]
pub struct LocalBatchState {
    pub active: bool,
    pub selected_ids: HashSet<String>,
    pub playlist_menu_open: bool,
    /// First playlist shown in the menu.
    pub playlist_menu_first: usize,
    pub playlist_btn_rect: RectF,
    pub playlist_menu_rect: RectF,
    /// The button the menu grows from; kept while it closes.
    pub playlist_menu_anchor: RectF,
    /// Last row clicked: where a Shift+click starts its range.
    pub anchor_id: Option<String>,
    /// Where the song rows are, to tell a click on a row from one on the Play button.
    pub rows_rect: RectF,
}

#[derive(Clone, Debug)]
pub struct LocalUiAnimState {
    /// 0.0 = normal toolbar, 1.0 = batch operations toolbar
    pub batch_t: f32,
    /// Smoothly sliding segmented tab capsule (`x`, `w`)
    pub tab_pill_x: f32,
    pub tab_pill_w: f32,
    pub tab_pill_target_x: f32,
    pub tab_pill_target_w: f32,
    pub tab_pill_init: bool,
    /// Subtle sort-change row reorder reveal (`0.0` on sort click -> `1.0` settled)
    pub sort_reveal_t: f32,
    /// `•••` popover open/close animation progress (`0.0..=1.0`)
    pub more_popover_t: f32,
    pub(in crate::app_ui) more_turn: motion::MenuTurn,
    /// The same for the menu that adds selected songs to a playlist
    pub playlist_popover_t: f32,
    pub(in crate::app_ui) playlist_turn: motion::MenuTurn,
    /// Search pill focus/blur blend (`0.0..=1.0`) and animated width (DIP)
    pub search_focus_t: f32,
    pub search_w: f32,
    pub search_w_target: f32,
    pub search_w_init: bool,
    /// Search page results fading in (`0.0..=1.0`), and the query they were last shown for
    pub results_reveal_t: f32,
    pub results_shown_for: String,
    pub(in crate::app_ui) speeds: pace::Speeds<&'static str>,
}

impl Default for LocalUiAnimState {
    fn default() -> Self {
        Self {
            batch_t: 0.0,
            tab_pill_x: 0.0,
            tab_pill_w: 0.0,
            tab_pill_target_x: 0.0,
            tab_pill_target_w: 0.0,
            tab_pill_init: false,
            sort_reveal_t: 1.0,
            more_popover_t: 0.0,
            more_turn: motion::MenuTurn::default(),
            playlist_popover_t: 0.0,
            playlist_turn: motion::MenuTurn::default(),
            search_focus_t: 0.0,
            search_w: 138.0,
            search_w_target: 138.0,
            search_w_init: false,
            results_reveal_t: 1.0,
            results_shown_for: String::new(),
            speeds: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalMusicGroup {
    pub key: String,
    pub label: String,
    pub track_count: usize,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalFolderModalEntry {
    pub label: String,
    pub path: String,
    pub checked: bool,
    pub is_standard: bool,
    pub existing_source_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalFolderPickerModalState {
    pub entries: Vec<LocalFolderModalEntry>,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub list_rect: RectF,
}

#[derive(Clone, Copy, Debug)]
pub enum TrackListSource {
    HomeSongs,
    SearchSongs,
    SearchLocalSongs,
    LibrarySongs,
    LocalMusicSongs,
    DetailTracks,
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub rect: RectF,
    pub action: UiAction,
}

/// Tokio runtime wrapper whose `Drop` uses a bounded shutdown timeout (`450ms`) so blocked
/// background `spawn_blocking` I/O or COM calls can never leave zombie processes on exit.
pub struct ManagedRuntime(pub(in crate::app_ui) Option<tokio::runtime::Runtime>);

impl ManagedRuntime {
    pub fn new(rt: tokio::runtime::Runtime) -> Self {
        Self(Some(rt))
    }
}

impl std::ops::Deref for ManagedRuntime {
    type Target = tokio::runtime::Runtime;
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("ManagedRuntime active before drop")
    }
}

impl Drop for ManagedRuntime {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_timeout(std::time::Duration::from_millis(450));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CadenceStats {
    pub home_full_redraw_count: u64,
    pub home_video_frame_present_count: u64,
    pub home_non_video_playing_redraws: u64,
    pub home_dirty_rect_frames: u64,
}

pub(in crate::app_ui) type TrackSliceO1Sig = (u64, usize, usize, u64, u64);
type PendingSyncO1Sig = (usize, usize, u64);

#[inline]
pub(in crate::app_ui) fn track_slice_o1_sig(tracks: &[AgentTrackInput], rev: u64) -> TrackSliceO1Sig {
    let first_h = tracks
        .first()
        .map_or(0, |t| fnv1a_hover_key(&t.id, &t.name));
    let last_h = tracks
        .last()
        .map_or(0, |t| fnv1a_hover_key(&t.id, &t.name));
    (rev, tracks.len(), tracks.as_ptr() as usize, first_h, last_h)
}

#[inline]
pub(in crate::app_ui) fn card_slice_o1_sig(cards: &[MediaCardItem], rev: u64) -> TrackSliceO1Sig {
    let first_h = cards
        .first()
        .map_or(0, |c| fnv1a_hover_key(&c.id, &c.title));
    let last_h = cards
        .last()
        .map_or(0, |c| fnv1a_hover_key(&c.id, &c.title));
    (rev, cards.len(), cards.as_ptr() as usize, first_h, last_h)
}

#[inline]
pub(in crate::app_ui) fn pending_sync_o1_sig(entries: &[am_import::AmPendingSyncEntry]) -> PendingSyncO1Sig {
    let mut h = 0xcbf29ce484222325u64;
    for e in entries.iter().take(4).chain(entries.iter().rev().take(4)) {
        h ^= fnv1a_hover_key(&e.id, &e.staged_path);
        h = h.rotate_left(7) ^ (e.target_playlists.len() as u64);
    }
    (entries.len(), entries.as_ptr() as usize, h)
}

pub(in crate::app_ui) struct CachedLibSongsHybrid {
    pub(in crate::app_ui) sig: Option<(TrackSliceO1Sig, PendingSyncO1Sig, u8)>,
    pub(in crate::app_ui) tracks: std::sync::Arc<[AgentTrackInput]>,
}

impl Default for CachedLibSongsHybrid {
    fn default() -> Self {
        Self {
            sig: None,
            tracks: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
        }
    }
}

pub(in crate::app_ui) struct CachedDetailTracksHybrid {
    pub(in crate::app_ui) sig: Option<(String, TrackSliceO1Sig, PendingSyncO1Sig, u8)>,
    pub(in crate::app_ui) tracks: std::sync::Arc<[AgentTrackInput]>,
}

#[derive(Default)]
pub(in crate::app_ui) struct CachedDetailTracksSorted {
    pub(in crate::app_ui) sig:
        Option<(String, TrackSliceO1Sig, PendingSyncO1Sig, u8, DetailSortMode)>,
    pub(in crate::app_ui) tracks: std::sync::Arc<[AgentTrackInput]>,
}

impl Default for CachedDetailTracksHybrid {
    fn default() -> Self {
        Self {
            sig: None,
            tracks: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
        }
    }
}

pub(in crate::app_ui) type LocalSortedVisibleKey = (
    u64,
    TrackSliceO1Sig,
    usize,
    usize,
    String,
    LocalMusicSortMode,
    LocalMusicTab,
    Option<String>,
);

/// Library revision, contents, known file sizes and sort mode.
pub(in crate::app_ui) type LocalSortedKey = (u64, TrackSliceO1Sig, usize, LocalMusicSortMode);

/// Lowercase text the local search box looks in.
pub(in crate::app_ui) fn local_search_text(t: &AgentTrackInput) -> String {
    let mut hay =
        String::with_capacity(t.name.len() + t.artist_name.len() + t.album_name.len() + 2);
    hay.push_str(&t.name.to_lowercase());
    hay.push('\0');
    hay.push_str(&t.artist_name.to_lowercase());
    hay.push('\0');
    hay.push_str(&t.album_name.to_lowercase());
    hay
}

pub(in crate::app_ui) struct LocalSearchCache {
    pub(in crate::app_ui) index_sig: Option<TrackSliceO1Sig>,
    pub(in crate::app_ui) haystack: Vec<String>,
    pub(in crate::app_ui) songs_key: Option<(TrackSliceO1Sig, String)>,
    pub(in crate::app_ui) songs_arc: std::sync::Arc<[AgentTrackInput]>,
    pub(in crate::app_ui) cards_key: Option<(LocalMusicSubTab, TrackSliceO1Sig, String)>,
    pub(in crate::app_ui) cards_arc: std::sync::Arc<[MediaCardItem]>,
    pub(in crate::app_ui) groups_key: Option<(LocalMusicTab, TrackSliceO1Sig, usize, String)>,
    pub(in crate::app_ui) groups_arc: std::sync::Arc<[LocalMusicGroup]>,
    /// Whole library in the current order, so typing in the search box only filters.
    pub(in crate::app_ui) sorted_key: Option<LocalSortedKey>,
    pub(in crate::app_ui) sorted_arc: std::sync::Arc<[AgentTrackInput]>,
    pub(in crate::app_ui) sorted_haystack: Vec<String>,
    pub(in crate::app_ui) sorted_visible_key: Option<LocalSortedVisibleKey>,
    pub(in crate::app_ui) sorted_visible_arc: std::sync::Arc<[AgentTrackInput]>,
}

impl Default for LocalSearchCache {
    fn default() -> Self {
        Self {
            index_sig: None,
            haystack: Vec::new(),
            songs_key: None,
            songs_arc: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
            cards_key: None,
            cards_arc: std::sync::Arc::from(Vec::<MediaCardItem>::new()),
            groups_key: None,
            groups_arc: std::sync::Arc::from(Vec::<LocalMusicGroup>::new()),
            sorted_key: None,
            sorted_arc: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
            sorted_haystack: Vec::new(),
            sorted_visible_key: None,
            sorted_visible_arc: std::sync::Arc::from(Vec::<AgentTrackInput>::new()),
        }
    }
}

pub(in crate::app_ui) const HOVER_BAND_TOP: u8 = 1 << 0;
pub(in crate::app_ui) const HOVER_BAND_BOTTOM: u8 = 1 << 1;
pub(in crate::app_ui) const HOVER_BAND_SIDEBAR_REFL: u8 = 1 << 2;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app_ui) struct BackdropFingerprint {
    pub(in crate::app_ui) valid: bool,
    pub(in crate::app_ui) width_px: u32,
    pub(in crate::app_ui) height_px: u32,
    pub(in crate::app_ui) dpi_bits: u32,
    pub(in crate::app_ui) route_hash: u64,
    pub(in crate::app_ui) scroll_y_bits: u32,
    pub(in crate::app_ui) sb_layout_w_bits: u32,
    pub(in crate::app_ui) trans_dy_bits: u32,
    pub(in crate::app_ui) content_hash: u64,
    pub(in crate::app_ui) hover_top_hash: u64,
    pub(in crate::app_ui) hover_bottom_hash: u64,
    pub(in crate::app_ui) motion_top_hash: u64,
    pub(in crate::app_ui) motion_bottom_hash: u64,
    pub(in crate::app_ui) eq_top_hash: u64,
    pub(in crate::app_ui) eq_bottom_hash: u64,
}

#[derive(Clone, Debug)]
pub struct ListenTogetherUiState {
    pub modal_open: bool,
    pub modal_tab: u8, // 0 = 房间与互关邀请, 1 = 私信邀请
    pub modal_rect: RectF,
    pub modal_scroll_y: f32,
    pub modal_scroll_target_y: f32,
    pub modal_scroll_vel_y: f32,
    pub modal_max_scroll_y: f32,
    pub in_room: bool,
    pub busy: bool,
    pub room_id: String,
    pub creator_id: u64,
    pub share_url: String,
    pub users: Vec<ListenTogetherUser>,
    pub room_tracks: Vec<AgentTrackInput>,
    pub inbox_invites: Vec<ListenTogetherInvite>,
    pub mutual_friends: Vec<ListenTogetherFriend>,
    pub invited_friend_ids: HashSet<u64>,
    pub vip_warning: Option<String>,
    pub last_vip_warned_song_id: String,
    pub status_text: String,
    pub client_seq: i64,
    pub last_local_cmd_seq: i64,
    pub last_applied_remote_seq: i64,
    pub list_version: i64,
    pub last_synced_list_version: i64,
    pub last_local_cmd_at: Instant,
    pub remote_apply_guard_until: Instant,
    pub remote_loading_song_id: Option<(String, Instant)>,
    pub remote_failed_retry: Option<(String, i64, Instant)>,
    pub last_synced_song_id: String,
    pub pending_local_track_broadcast: bool,
    pub poller_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<listen_together::OutboundCmd>>,
    /// Commands that the server has not answered yet.
    pub cmds_in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub list_requested_at: Option<Instant>,
}

impl Default for ListenTogetherUiState {
    fn default() -> Self {
        let past = Instant::now() - std::time::Duration::from_secs(10);
        Self {
            modal_open: false,
            modal_tab: 0,
            modal_rect: RectF::default(),
            modal_scroll_y: 0.0,
            modal_scroll_target_y: 0.0,
            modal_scroll_vel_y: 0.0,
            modal_max_scroll_y: 0.0,
            in_room: false,
            busy: false,
            room_id: String::new(),
            creator_id: 0,
            share_url: String::new(),
            users: Vec::new(),
            room_tracks: Vec::new(),
            inbox_invites: Vec::new(),
            mutual_friends: Vec::new(),
            invited_friend_ids: HashSet::new(),
            vip_warning: None,
            last_vip_warned_song_id: String::new(),
            status_text: String::new(),
            client_seq: 1,
            last_local_cmd_seq: 0,
            last_applied_remote_seq: 0,
            list_version: 1,
            last_synced_list_version: 0,
            last_local_cmd_at: past,
            remote_apply_guard_until: past,
            remote_loading_song_id: None,
            remote_failed_retry: None,
            last_synced_song_id: String::new(),
            pending_local_track_broadcast: false,
            poller_stop: None,
            cmd_tx: None,
            cmds_in_flight: Default::default(),
            list_requested_at: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CoverLaunchAnimState {
    pub target_id: String,
    pub artwork_url: Option<String>,
    pub from_rect: RectF,
    pub from_radius: f32,
    pub started_at: Instant,
    pub duration_sec: f32,
    pub shown_loading_skeleton: bool,
}

#[derive(Clone, Debug)]
pub struct CoverReturnAnimState {
    pub target_id: String,
    pub target_kind: String,
    pub artwork_url: Option<String>,
    pub fallback_artwork_url: Option<String>,
    pub is_artist: bool,
    pub from_rect: RectF,
    pub from_radius: f32,
    pub to_rect: RectF,
    pub to_radius: f32,
    pub start_expand_t: f32,
    pub started_at: Instant,
    pub duration_sec: f32,
    pub linked_album_expand: bool,
    pub seen_target_card_this_frame: bool,
}

#[derive(Clone, Debug)]
pub struct AlbumBgExpandState {
    pub target_id: String,
    pub artwork_url: Option<String>,
    pub origin_rect: RectF,
    pub origin_radius: f32,
    pub origin_from_card: bool,
    pub palette: [Color; 4],
    pub derived: DerivedAlbumBackdrop,
    /// Snapshot of `palette` matching `derived`; if `palette` is mutated externally,
    /// `sync_derived_if_palette_mutated` recomputes `derived` automatically.
    pub derived_palette_tag: [Color; 4],
    pub palette_resolved: bool,
    /// How much of the colour shows. It stays at 0 until the colours of the cover are known.
    pub strength: f32,
    /// Outgoing detail backdrop palette retained beneath an in-page card-expand transition
    /// so Detail A -> Detail B card transitions never flash back to black.
    pub underlay_palette: Option<[Color; 4]>,
    pub underlay_derived: Option<DerivedAlbumBackdrop>,
    /// True while `derived` is smoothly lerping toward a newly resolved container palette
    /// (e.g. sidebar switch between two detail views with no card-expand replay).
    pub palette_transitioning: bool,
    pub is_closing: bool,
}

impl AlbumBgExpandState {
    pub fn sync_derived_if_palette_mutated(&mut self) {
        let changed = (0..4).any(|i| {
            (self.palette[i].r - self.derived_palette_tag[i].r).abs() > 1e-5
                || (self.palette[i].g - self.derived_palette_tag[i].g).abs() > 1e-5
                || (self.palette[i].b - self.derived_palette_tag[i].b).abs() > 1e-5
        });
        if changed {
            self.derived = DerivedAlbumBackdrop::from_palette(&self.palette);
            self.derived_palette_tag = self.palette;
        }
        if self.underlay_palette.is_none() {
            self.underlay_derived = None;
        } else if self.underlay_derived.is_none() {
            if let Some(up) = self.underlay_palette {
                self.underlay_derived = Some(DerivedAlbumBackdrop::from_palette(&up));
            }
        }
    }
}

#[inline]
pub(crate) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One frame of a menu or dialog that opens or closes.
#[derive(Clone, Copy, Debug)]
pub struct LiquidGlassMorePose {
    pub rect: RectF,
    pub radius: f32,
    pub alpha: f32,
    pub content_alpha: f32,
    /// How far the content is out of focus.
    pub content_blur: f32,
    pub content_scale: f32,
    /// Moves the scaled content to its place.
    pub content_offset: (f32, f32),
    pub blur_boost: f32,
    pub shadow_scale: f32,
    pub is_settled: bool,
}

impl LiquidGlassMorePose {
    fn settled(rect: RectF, radius: f32) -> Self {
        Self {
            rect,
            radius: radius.min(rect.w * 0.5).min(rect.h * 0.5),
            alpha: 1.0,
            content_alpha: 1.0,
            content_blur: 0.0,
            content_scale: 1.0,
            content_offset: (0.0, 0.0),
            blur_boost: 0.0,
            shadow_scale: 1.0,
            is_settled: true,
        }
    }
}

/// Shape of a menu without Liquid Glass: it fades in while it grows a little from its button and
/// fades out where it is.
pub(in crate::app_ui) fn plain_menu_shape(t: f32, closing: bool) -> motion::MenuShape {
    let t = t.clamp(0.0, 1.0);
    let (scale, alpha) = if closing {
        (1.0, t)
    } else {
        (1.0 - 0.06 * (1.0 - t).powi(3), smoothstep(0.0, 0.6, t))
    };
    motion::MenuShape { scale, alpha }
}

/// Progress at which [`plain_menu_shape`] is as visible as `alpha`.
pub(in crate::app_ui) fn plain_menu_progress_at_alpha(alpha: f32, closing: bool) -> f32 {
    if closing {
        return alpha.clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0f32, 0.6f32);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if plain_menu_shape(mid, false).alpha < alpha {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

/// Identifies which popover's 16-spring Blossom morph slot to advance or render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum BlossomMenuId {
    Context,
    ContextSubmenu,
    More,
    MoreSubmenu,
    Queue,
    Output,
    Volume,
    Footer,
    LocalMore,
    LocalPlaylist,
}

/// Dedicated 16-spring `LyricsBlossom.exe` morph slots for every AM-Light Liquid Glass menu.
#[derive(Clone, Debug, Default)]
pub(in crate::app_ui) struct BlossomMenus {
    pub context: BlossomMenuSlot,
    pub context_submenu: BlossomMenuSlot,
    pub more: BlossomMenuSlot,
    pub more_submenu: BlossomMenuSlot,
    pub queue: BlossomMenuSlot,
    pub output: BlossomMenuSlot,
    pub volume: BlossomMenuSlot,
    pub footer: BlossomMenuSlot,
    pub local_more: BlossomMenuSlot,
    pub local_playlist: BlossomMenuSlot,
}

impl BlossomMenus {
    pub(in crate::app_ui) fn slot_mut(&mut self, id: BlossomMenuId) -> &mut BlossomMenuSlot {
        match id {
            BlossomMenuId::Context => &mut self.context,
            BlossomMenuId::ContextSubmenu => &mut self.context_submenu,
            BlossomMenuId::More => &mut self.more,
            BlossomMenuId::MoreSubmenu => &mut self.more_submenu,
            BlossomMenuId::Queue => &mut self.queue,
            BlossomMenuId::Output => &mut self.output,
            BlossomMenuId::Volume => &mut self.volume,
            BlossomMenuId::Footer => &mut self.footer,
            BlossomMenuId::LocalMore => &mut self.local_more,
            BlossomMenuId::LocalPlaylist => &mut self.local_playlist,
        }
    }

    pub(in crate::app_ui) fn any_animating(&self) -> bool {
        self.context.is_animating()
            || self.context_submenu.is_animating()
            || self.more.is_animating()
            || self.more_submenu.is_animating()
            || self.queue.is_animating()
            || self.output.is_animating()
            || self.volume.is_animating()
            || self.footer.is_animating()
            || self.local_more.is_animating()
            || self.local_playlist.is_animating()
    }
}

/// How the content of a menu is being drawn, from `begin_liquid_glass_more_content` or
/// `begin_unified_menu_popover` to `end_popover_morph_content`.
#[derive(Clone, Copy, Debug)]
pub(in crate::app_ui) enum MenuContent {
    Settled,
    Moving { layer: bool },
    /// Into a picture of its own that is then blurred.
    Soft { rect: RectF, radius: f32, blur: f32, alpha: f32 },
    /// Into the zero-copy DXGI-backed foreground surface for `shader_02.sksl` lensing.
    Blossom {
        guard: BlossomFgGuard,
        anchor_icon: Option<(SfIcon, Color)>,
    },
}

impl MenuContent {
    #[inline]
    pub(in crate::app_ui) fn skip_items(&self) -> bool {
        match self {
            MenuContent::Blossom { guard, .. } => guard.skip_items(),
            _ => false,
        }
    }
}

/// The glass a menu grows out of: its button, or a drop where the pointer clicked.
fn glass_source(target: RectF, anchor: RectF) -> RectF {
    const DROP: f32 = 28.0;
    let (anchor, w, h) = if anchor.w > 0.0 || anchor.x != 0.0 || anchor.y != 0.0 {
        let w = anchor.w.clamp(DROP, target.w.max(DROP));
        (anchor, w, anchor.h.clamp(DROP, (target.h * 0.5).max(DROP)))
    } else {
        (RectF::new(target.right() - 24.0, target.bottom() + 14.0, 0.0, 0.0), DROP, DROP)
    };
    // Out of a wide row the menu grows where it is closest.
    let near = |at: f32, from: f32, len: f32, size: f32| {
        let (lo, hi) = (from + size * 0.5, from + len - size * 0.5);
        if lo < hi { at.clamp(lo, hi) } else { from + len * 0.5 }
    };
    let cx = near(target.center_x(), anchor.x, anchor.w, w);
    let cy = near(target.center_y(), anchor.y, anchor.h, h);
    RectF::new(cx - w * 0.5, cy - h * 0.5, w, h)
}

/// Liquid Glass turns its button into the menu, as in Apple's recording (WWDC25, session 284): one
/// piece of glass changes its outline from that of the button to that of the menu. Apple's menu
/// covers its button and runs ahead of its size. Ours stands beside it, where that would push the
/// near edge past its place and back again: all edges arrive together. The content is as wide as
/// the glass and comes into focus while it grows, so the glass is never seen empty. Closing takes
/// the same way back, but the content goes first: `letting_go` is 0 while the menu opens and 1
/// while it closes.
pub fn glass_menu_pose(
    target: RectF,
    anchor: RectF,
    target_radius: f32,
    open_t: f32,
    is_closing: bool,
    letting_go: f32,
) -> LiquidGlassMorePose {
    if !is_closing && open_t == 1.0 {
        return LiquidGlassMorePose::settled(target, target_radius);
    }
    let p = ((open_t - motion::MENU_SHUT) / (1.0 - motion::MENU_SHUT)).clamp(0.0, 1.05);
    let from = glass_source(target, anchor);
    let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let (w, h) = (mix(from.w, target.w, p), mix(from.h, target.h, p));
    let rect = RectF::new(
        mix(from.x, target.x, p),
        mix(from.y, target.y, p),
        w,
        h,
    );
    let alpha = smoothstep(0.0, 0.1, p);
    let coming = ((p - 0.12) / 0.6).clamp(0.0, 1.0);
    let going = ((p - 0.5) / 0.5).clamp(0.0, 1.0);
    let focus = mix(coming, going, letting_go);
    let content_scale = rect.w / target.w.max(1.0);
    LiquidGlassMorePose {
        rect,
        radius: mix(from.w.min(from.h) * 0.5, target_radius, p).min(w.min(h) * 0.5),
        alpha,
        content_alpha: smoothstep(0.0, 1.0, focus),
        content_blur: 5.0 * (1.0 - focus),
        content_scale,
        content_offset: (
            rect.x - target.x * content_scale,
            rect.y - target.y * content_scale,
        ),
        blur_boost: 0.0,
        // The larger the glass, the higher it floats.
        shadow_scale: (0.3 + 0.7 * p) * alpha,
        is_settled: false,
    }
}

/// Pose of a menu that may have been turned round half way.
pub(in crate::app_ui) fn compute_turned_menu_pose(
    target: RectF,
    anchor: RectF,
    target_radius: f32,
    open_t: f32,
    is_closing: bool,
    turn: &motion::MenuTurn,
) -> LiquidGlassMorePose {
    if !turn.plain {
        return glass_menu_pose(target, anchor, target_radius, open_t, is_closing, turn.letting_go);
    }
    let shape = if turn.is_blending() {
        turn.shape(open_t)
    } else if !is_closing && open_t == 1.0 {
        return LiquidGlassMorePose::settled(target, target_radius);
    } else {
        plain_menu_shape(open_t, is_closing)
    };
    let about = if anchor.w > 4.0 && anchor.h > 4.0 {
        (anchor.center_x(), anchor.center_y())
    } else {
        (target.right() - 24.0, target.bottom() + 14.0)
    };
    plain_menu_pose(target, about, target_radius, shape)
}

/// Without Liquid Glass a menu or dialog grows as a whole about the point `about`.
pub(in crate::app_ui) fn plain_menu_pose(
    target: RectF,
    about: (f32, f32),
    target_radius: f32,
    shape: motion::MenuShape,
) -> LiquidGlassMorePose {
    let scale = shape.scale;
    let alpha = shape.alpha.clamp(0.0, 1.0);
    let offset = (about.0 * (1.0 - scale), about.1 * (1.0 - scale));
    let rect = RectF::new(
        offset.0 + target.x * scale,
        offset.1 + target.y * scale,
        target.w * scale,
        target.h * scale,
    );
    LiquidGlassMorePose {
        rect,
        radius: (target_radius * scale).min(rect.w * 0.5).min(rect.h * 0.5),
        alpha,
        content_alpha: alpha,
        content_blur: 0.0,
        content_scale: scale,
        content_offset: offset,
        blur_boost: 0.0,
        shadow_scale: alpha,
        is_settled: false,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct CachedPlaylistSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub badge: Option<String>,
}

impl CachedPlaylistSummary {
    pub fn from_card(c: &MediaCardItem) -> Self {
        Self {
            id: c.id.clone(),
            kind: c.kind.clone(),
            title: c.title.clone(),
            subtitle: c.subtitle.clone(),
            description: c.description.clone(),
            artwork_url: c.artwork_url.clone(),
            badge: c.badge.clone(),
        }
    }

    pub fn to_card(&self) -> MediaCardItem {
        MediaCardItem {
            id: self.id.clone(),
            kind: self.kind.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            description: self.description.clone(),
            artwork_url: self.artwork_url.clone(),
            badge: self.badge.clone(),
            track_input: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct CachedPlaylistDetail {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub artwork_url: Option<String>,
    pub tracks: Vec<AgentTrackInput>,
    pub updated_unix_sec: u64,
    /// Apple Music `attributes.lastModifiedDate` observed for this library playlist when it was
    /// last synced. Used to skip refetching unchanged playlists during background sync.
    /// `#[serde(default)]` keeps legacy `playlists_cache_v1.json` files loading cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified_date: Option<String>,
}

/// Process-wide hand-off of Apple Music `lastModifiedDate` values captured by the background
/// playlist sync, consumed by `PlaylistDiskCache::upsert_detail` when the matching detail lands.
static NOTED_PLAYLIST_LAST_MODIFIED: once_cell::sync::Lazy<
    std::sync::Mutex<HashMap<String, String>>,
> = once_cell::sync::Lazy::new(|| std::sync::Mutex::new(HashMap::new()));

/// Records the remote `lastModifiedDate` of a playlist whose detail is about to be delivered via
/// `AsyncMsg::PlaylistBackgroundUpdated`, so the next cache upsert persists it.
pub(crate) fn note_playlist_last_modified(id: &str, ts: &str) {
    if id.is_empty() || ts.is_empty() {
        return;
    }
    let mut g = NOTED_PLAYLIST_LAST_MODIFIED
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Bounded: stale notes (backend switched before delivery) never grow without limit.
    if g.len() >= 512 && !g.contains_key(id) {
        g.clear();
    }
    g.insert(id.to_string(), ts.to_string());
}

fn take_noted_playlist_last_modified(id: &str) -> Option<String> {
    NOTED_PLAYLIST_LAST_MODIFIED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id)
}

impl CachedPlaylistDetail {
    pub fn from_detail(d: &ContainerDetailData, now_unix: u64) -> Self {
        Self {
            id: d.id.clone(),
            kind: d.kind.clone(),
            title: d.title.clone(),
            subtitle: d.subtitle.clone(),
            description: d.description.clone(),
            artwork_url: d.artwork_url.clone(),
            tracks: d.tracks.clone(),
            updated_unix_sec: now_unix,
            last_modified_date: None,
        }
    }

    pub fn to_detail(&self) -> ContainerDetailData {
        ContainerDetailData {
            id: self.id.clone(),
            kind: self.kind.clone(),
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            description: self.description.clone(),
            artwork_url: self.artwork_url.clone(),
            motion_video_url: None,
            tracks: self.tracks.clone(),
            related_albums: Vec::new(),
            release_sections: Vec::new(),
        }
    }
}

/// `Arc`-backed serde-transparent wrapper around `CachedPlaylistDetail` so cloning
/// `PlaylistDiskCache` for debounced async disk writes bumps at most 64 refcounts (<20 µs)
/// instead of deep-cloning tens of thousands of `AgentTrackInput`s on the UI thread, while
/// keeping `playlists_cache_v1.json` 100% backwards-compatible.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedPlaylistDetail(pub std::sync::Arc<CachedPlaylistDetail>);

impl std::ops::Deref for SharedPlaylistDetail {
    type Target = CachedPlaylistDetail;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Serialize for SharedPlaylistDetail {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SharedPlaylistDetail {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        CachedPlaylistDetail::deserialize(deserializer).map(|d| Self(std::sync::Arc::new(d)))
    }
}

pub const PLAYLIST_CACHE_SCHEMA_VERSION: u32 = 4;

/// Single source of truth for which sidebar / playlist cache `kind` values belong to a given
/// `PlaybackBackend`. The six cacheable backends form an exact partition of all `kind` strings,
/// while `ExternalSmtc` owns no sidebar playlists. For `PlaybackBackend::Local`, folder, album,
/// and artist kinds are excluded so pre-v0.5.1 `playlists_cache_v1.json` entries containing
/// `local-folder` / `webdav-folder` cards self-heal on load.
pub fn is_sidebar_playlist_kind_for_backend(kind: &str, backend: PlaybackBackend) -> bool {
    match backend {
        PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
            !kind.starts_with("ne-")
                && !kind.starts_with("qq-")
                && !kind.starts_with("kg-")
                && !kind.starts_with("bili-")
                && kind != bilibili_api::BILI_HIRES_KIND
                && !kind.eq_ignore_ascii_case("hires")
                && !kind.starts_with("sp-")
                && !kind.starts_with("local-")
                && !kind.starts_with("webdav-")
                && !kind.starts_with("subsonic-")
                && !kind.starts_with("cs-")
        }
        PlaybackBackend::NetEase => kind.starts_with("ne-"),
        PlaybackBackend::QQMusic => kind.starts_with("qq-"),
        PlaybackBackend::KuGou => kind.starts_with("kg-"),
        PlaybackBackend::ApplePodcasts => kind == "podcast-show" || kind == "podcast-episode",
        PlaybackBackend::Bilibili => {
            kind.starts_with("bili-")
                || kind == bilibili_api::BILI_HIRES_KIND
                || kind.eq_ignore_ascii_case("hires")
        }
        PlaybackBackend::Spotify => kind.starts_with("sp-"),
        PlaybackBackend::Local => {
            matches!(kind, "local-playlist" | "subsonic-playlist")
        }
        PlaybackBackend::CustomSource => kind.starts_with("cs-"),
        PlaybackBackend::ExternalSmtc => false,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
pub struct PlaylistDiskCache {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub sidebar_by_backend: HashMap<String, Vec<CachedPlaylistSummary>>,
    /// Legacy v3 unpartitioned sidebar playlist list retained solely for backward-compatible
    /// deserialization of pre-v4 `playlists_cache_v1.json` files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sidebar_playlists: Vec<CachedPlaylistSummary>,
    #[serde(default)]
    pub details: HashMap<String, SharedPlaylistDetail>,
    #[serde(default)]
    pub last_sync_unix_sec: u64,
}

impl PlaylistDiskCache {
    pub fn backend_key(backend: PlaybackBackend) -> Option<&'static str> {
        match backend {
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                Some("apple_music")
            }
            PlaybackBackend::NetEase => Some("netease"),
            PlaybackBackend::QQMusic => Some("qqmusic"),
            PlaybackBackend::KuGou => Some("kugou"),
            PlaybackBackend::Local => Some("local"),
            PlaybackBackend::Bilibili => Some("bilibili"),
            PlaybackBackend::Spotify => Some("spotify"),
            PlaybackBackend::CustomSource => None,
            PlaybackBackend::ApplePodcasts => None,
            PlaybackBackend::ExternalSmtc => None,
        }
    }

    pub fn cache_path() -> Option<PathBuf> {
        AppSettings::config_paths()
            .into_iter()
            .next()
            .and_then(|p| p.parent().map(|dir| dir.join("playlists_cache_v1.json")))
    }

    pub fn load_from_path(path: &std::path::Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|txt| serde_json::from_str::<Self>(&txt).ok())
            .unwrap_or_default()
    }

    pub fn save_to_path(&self, path: &std::path::Path) {
        if let Ok(txt) = serde_json::to_string(self) {
            // Non-critical rebuildable cache: keep atomic tmp+rename without blocking `sync_all()`.
            AppSettings::write_file_atomically_ex(&path.to_path_buf(), &txt, false);
        }
    }

    pub fn load() -> Self {
        Self::cache_path()
            .map(|p| Self::load_from_path(&p))
            .unwrap_or_default()
    }

    pub fn upsert_detail(&mut self, detail: &ContainerDetailData, now_unix: u64) {
        // A freshly noted remote `lastModifiedDate` wins; otherwise keep the previous value. The
        // incoming detail is always at least as fresh as the previously recorded timestamp, so a
        // retained timestamp can only cause an extra (never a missed) refetch on the next sync.
        let prev_lmd = self
            .details
            .get(&detail.id)
            .and_then(|p| p.last_modified_date.clone());
        let mut entry = CachedPlaylistDetail::from_detail(detail, now_unix);
        entry.last_modified_date = take_noted_playlist_last_modified(&detail.id).or(prev_lmd);
        self.details.insert(
            detail.id.clone(),
            SharedPlaylistDetail(std::sync::Arc::new(entry)),
        );
        if self.details.len() > 64 {
            let mut ages: Vec<(String, u64)> = self
                .details
                .iter()
                .map(|(k, v)| (k.clone(), v.updated_unix_sec))
                .collect();
            ages.sort_by_key(|x| x.1);
            let drop_n = self.details.len() - 64;
            for (old_k, _) in ages.into_iter().take(drop_n) {
                self.details.remove(&old_k);
            }
        }
        self.schema_version = PLAYLIST_CACHE_SCHEMA_VERSION;
        self.last_sync_unix_sec = now_unix;
    }

    fn migrate_legacy_sidebar(&mut self) {
        if self.sidebar_playlists.is_empty() {
            return;
        }
        let legacy = std::mem::take(&mut self.sidebar_playlists);
        const PARTITIONED_BACKENDS: [PlaybackBackend; 6] = [
            PlaybackBackend::AppleMusicNative,
            PlaybackBackend::NetEase,
            PlaybackBackend::QQMusic,
            PlaybackBackend::Local,
            PlaybackBackend::Bilibili,
            PlaybackBackend::Spotify,
        ];
        for backend in PARTITIONED_BACKENDS {
            let Some(key) = Self::backend_key(backend) else {
                continue;
            };
            if self.sidebar_by_backend.contains_key(key) {
                continue;
            }
            let matched: Vec<CachedPlaylistSummary> = legacy
                .iter()
                .filter(|p| is_sidebar_playlist_kind_for_backend(&p.kind, backend))
                .cloned()
                .collect();
            if !matched.is_empty() {
                self.sidebar_by_backend.insert(key.to_string(), matched);
            }
        }
    }

    pub fn upsert_sidebar_for(
        &mut self,
        backend: PlaybackBackend,
        pls: &[MediaCardItem],
        now_unix: u64,
    ) {
        let Some(key) = Self::backend_key(backend) else {
            return;
        };
        self.migrate_legacy_sidebar();
        let filtered: Vec<CachedPlaylistSummary> = pls
            .iter()
            .filter(|c| is_sidebar_playlist_kind_for_backend(&c.kind, backend))
            .map(CachedPlaylistSummary::from_card)
            .collect();
        self.sidebar_by_backend.insert(key.to_string(), filtered);
        self.schema_version = PLAYLIST_CACHE_SCHEMA_VERSION;
        self.last_sync_unix_sec = now_unix;
    }

    pub fn sidebar_for(&self, backend: PlaybackBackend) -> Vec<MediaCardItem> {
        let Some(key) = Self::backend_key(backend) else {
            return Vec::new();
        };
        let source = self
            .sidebar_by_backend
            .get(key)
            .map(Vec::as_slice)
            .unwrap_or(self.sidebar_playlists.as_slice());
        source
            .iter()
            .filter(|p| is_sidebar_playlist_kind_for_backend(&p.kind, backend))
            .map(CachedPlaylistSummary::to_card)
            .collect()
    }

    pub fn clear_sidebar_for(&mut self, backend: PlaybackBackend) {
        let Some(key) = Self::backend_key(backend) else {
            return;
        };
        self.migrate_legacy_sidebar();
        self.sidebar_by_backend.remove(key);
    }

    pub fn clear_for_backend(&mut self, backend: PlaybackBackend) {
        self.clear_sidebar_for(backend);
        if Self::backend_key(backend).is_some() {
            self.details
                .retain(|_, v| !is_sidebar_playlist_kind_for_backend(&v.kind, backend));
            self.schema_version = PLAYLIST_CACHE_SCHEMA_VERSION;
        }
    }
}

pub const PLAY_HISTORY_SCHEMA_VERSION: u32 = 1;
pub const PLAY_HISTORY_MAX_PER_BACKEND: usize = 300;
/// Minimum active playback seconds before recording/scrobbling a track into listening history.
pub const PLAY_HISTORY_REPORT_MIN_SEC: f64 = 15.0;
/// A song skipped sooner than this was not listened to.
pub const PLAY_REPORT_START_SEC: f64 = 5.0;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayHistoryDiskStore {
    pub schema_version: u32,
    pub by_backend: HashMap<String, Vec<PlayHistoryEntry>>,
}

impl PlayHistoryDiskStore {
    pub fn cache_path() -> Option<PathBuf> {
        AppSettings::config_paths()
            .into_iter()
            .next()
            .and_then(|p| p.parent().map(|dir| dir.join("play_history.json")))
    }

    pub fn load_from_path(path: &std::path::Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|txt| serde_json::from_str::<Self>(&txt).ok())
            .unwrap_or_default()
    }

    pub fn save_to_path(&self, path: &std::path::Path) {
        if let Ok(txt) = serde_json::to_string(self) {
            // The local listening history exists nowhere else, so it has to survive a power loss.
            AppSettings::write_file_atomically_ex(&path.to_path_buf(), &txt, true);
        }
    }

    pub fn load() -> Self {
        Self::cache_path()
            .map(|p| Self::load_from_path(&p))
            .unwrap_or_default()
    }

    pub fn entries_for(&self, backend: PlaybackBackend) -> &[PlayHistoryEntry] {
        self.by_backend
            .get(backend.mode_tag())
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn record_play(
        &mut self,
        backend: PlaybackBackend,
        track: AgentTrackInput,
        now_unix: u64,
        progress_sec: Option<f64>,
    ) {
        if track.name.trim().is_empty() && track.id.trim().is_empty() {
            return;
        }
        let key = backend.mode_tag().to_string();
        let list = self.by_backend.entry(key).or_default();
        let incoming_id = track.id.trim().to_string();
        let incoming_norm = (
            backends::normalize_match_text(&track.name),
            backends::normalize_match_text(&track.artist_name),
        );
        let existing_pos = list.iter().position(|e| {
            if !incoming_id.is_empty() && !e.track.id.trim().is_empty() {
                e.track.id.trim() == incoming_id
            } else {
                backends::normalize_match_text(&e.track.name) == incoming_norm.0
                    && backends::normalize_match_text(&e.track.artist_name) == incoming_norm.1
            }
        });
        let prev_count = existing_pos
            .and_then(|idx| list.remove(idx).play_count)
            .unwrap_or(0);
        let mut entry = PlayHistoryEntry::from_track(track, now_unix);
        entry.play_count = Some(prev_count.saturating_add(1));
        entry.progress_sec = progress_sec;
        list.insert(0, entry);
        if list.len() > PLAY_HISTORY_MAX_PER_BACKEND {
            list.truncate(PLAY_HISTORY_MAX_PER_BACKEND);
        }
        self.schema_version = PLAY_HISTORY_SCHEMA_VERSION;
    }

    pub fn clear_backend(&mut self, backend: PlaybackBackend) {
        self.by_backend.remove(backend.mode_tag());
    }
}

#[derive(Clone, Debug)]
pub(in crate::app_ui) struct ActivePlaySession {
    pub(in crate::app_ui) backend: PlaybackBackend,
    pub(in crate::app_ui) track_key: String,
    pub(in crate::app_ui) track: AgentTrackInput,
    pub(in crate::app_ui) accumulated_sec: f64,
    pub(in crate::app_ui) last_pos_sec: f64,
    pub(in crate::app_ui) last_tick: Instant,
    /// Whether the song was playing since `last_tick`.
    pub(in crate::app_ui) was_playing: bool,
    pub(in crate::app_ui) reported_local: bool,
    pub(in crate::app_ui) reported_cloud: bool,
    pub(in crate::app_ui) reported_start: bool,
    pub(in crate::app_ui) source_kind: Option<String>,
    pub(in crate::app_ui) source_id: Option<String>,
}

impl ActivePlaySession {
    /// What a service is told about this play.
    pub(in crate::app_ui) fn report(&self, completed: bool) -> PlayReportEvent {
        PlayReportEvent {
            backend: self.backend,
            track: self.track.clone(),
            played_sec: self.accumulated_sec,
            duration_sec: self.track.duration_sec,
            source_kind: self.source_kind.clone(),
            source_id: self.source_id.clone(),
            completed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaylistDiffKind {
    KeptOrMoved { old_idx: usize, new_idx: usize },
    Added { new_idx: usize },
    Removed { old_idx: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistDiffEntry {
    pub track_key: String,
    pub kind: PlaylistDiffKind,
}

#[derive(Clone, Debug)]
pub struct PlaylistDiffAnimState {
    pub container_id: String,
    pub started_at: Instant,
    pub duration_sec: f32,
    pub old_tracks: Vec<AgentTrackInput>,
    pub new_tracks: Vec<AgentTrackInput>,
    pub entries: Vec<PlaylistDiffEntry>,
    pub bake_slots: HashMap<usize, usize>,
}

pub(in crate::app_ui) fn track_diff_base_key(t: &AgentTrackInput) -> String {
    if !t.id.trim().is_empty() {
        format!("id:{}", t.id.trim())
    } else if !t.effective_adam_id().is_empty() {
        format!("aid:{}", t.effective_adam_id())
    } else {
        format!(
            "meta:{}|{}|{}",
            t.name.trim(),
            t.artist_name.trim(),
            t.album_name.trim()
        )
    }
}

pub(in crate::app_ui) fn make_unique_diff_keys(tracks: &[AgentTrackInput]) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    tracks
        .iter()
        .map(|t| {
            let base = track_diff_base_key(t);
            let occ = counts.entry(base.clone()).or_insert(0);
            *occ += 1;
            format!("{base}#{occ}")
        })
        .collect()
}

pub fn compute_playlist_diff(
    old_tracks: &[AgentTrackInput],
    new_tracks: &[AgentTrackInput],
) -> Option<Vec<PlaylistDiffEntry>> {
    let old_keys = make_unique_diff_keys(old_tracks);
    let new_keys = make_unique_diff_keys(new_tracks);
    if old_keys == new_keys {
        return None;
    }
    let old_pos: HashMap<&str, usize> = old_keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    let new_pos: HashMap<&str, usize> = new_keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();

    let mut entries = Vec::with_capacity(old_keys.len() + new_keys.len());
    for (old_idx, key) in old_keys.iter().enumerate() {
        if !new_pos.contains_key(key.as_str()) {
            entries.push(PlaylistDiffEntry {
                track_key: key.clone(),
                kind: PlaylistDiffKind::Removed { old_idx },
            });
        }
    }
    for (new_idx, key) in new_keys.iter().enumerate() {
        if let Some(&old_idx) = old_pos.get(key.as_str()) {
            entries.push(PlaylistDiffEntry {
                track_key: key.clone(),
                kind: PlaylistDiffKind::KeptOrMoved { old_idx, new_idx },
            });
        } else {
            entries.push(PlaylistDiffEntry {
                track_key: key.clone(),
                kind: PlaylistDiffKind::Added { new_idx },
            });
        }
    }
    Some(entries)
}

pub fn clip_hit_regions_below_topbar(regions: &mut Vec<HitRegion>, min_y: f32) {
    regions.retain_mut(|hr| {
        if hr.rect.bottom() <= min_y {
            return false;
        }
        if hr.rect.y < min_y {
            let new_h = hr.rect.bottom() - min_y;
            if new_h <= 1.0 {
                return false;
            }
            hr.rect = RectF::new(hr.rect.x, min_y, hr.rect.w, new_h);
        }
        true
    });
}

pub(in crate::app_ui) fn current_unix_sec() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// RAII guard for active background page-load requests. Guarantees the counter always
/// returns to `0` on completion, error, empty result, or cancellation so idle CPU hits 0%.
pub(in crate::app_ui) struct InFlightGuard {
    pub(in crate::app_ui) counter: std::sync::Arc<std::sync::atomic::AtomicU32>,
    pub(in crate::app_ui) wake_hwnd: usize,
}

impl InFlightGuard {
    pub(in crate::app_ui) fn acquire(counter: &std::sync::Arc<std::sync::atomic::AtomicU32>, wake_hwnd: usize) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self {
            counter: counter.clone(),
            wake_hwnd,
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.counter
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        AppUi::post_ui_wake(self.wake_hwnd);
    }
}

#[cfg(test)]
mod playlist_cache_lmd_tests {
    use super::*;

    #[test]
    fn legacy_cached_playlist_detail_json_without_last_modified_loads() {
        let legacy = r#"{
            "schema_version": 3,
            "sidebar_playlists": [],
            "details": {
                "p.legacy": {
                    "id": "p.legacy",
                    "kind": "library-playlists",
                    "title": "Legacy",
                    "subtitle": "",
                    "description": "",
                    "artwork_url": null,
                    "tracks": [],
                    "updated_unix_sec": 42
                }
            },
            "last_sync_unix_sec": 42
        }"#;
        let cache: PlaylistDiskCache = serde_json::from_str(legacy).expect("legacy cache parses");
        let det = cache.details.get("p.legacy").expect("legacy detail present");
        assert_eq!(det.title, "Legacy");
        assert_eq!(det.updated_unix_sec, 42);
        assert_eq!(det.last_modified_date, None);

        // Round-trip: absent value is not serialized, present value survives.
        let txt = serde_json::to_string(&cache).expect("serialize");
        assert!(!txt.contains("last_modified_date"));
        let mut d2 = (**det).clone();
        d2.last_modified_date = Some("2026-01-02T03:04:05Z".to_string());
        let back: CachedPlaylistDetail =
            serde_json::from_str(&serde_json::to_string(&d2).unwrap()).unwrap();
        assert_eq!(back.last_modified_date.as_deref(), Some("2026-01-02T03:04:05Z"));
    }

    #[test]
    fn upsert_detail_persists_noted_last_modified_and_retains_previous() {
        let id = "p.lmd-upsert-test";
        let detail = CachedPlaylistDetail {
            id: id.to_string(),
            kind: "library-playlists".to_string(),
            tracks: vec![AgentTrackInput::default()],
            ..Default::default()
        }
        .to_detail();
        let mut cache = PlaylistDiskCache::default();
        cache.upsert_detail(&detail, 1);
        assert_eq!(cache.details[id].last_modified_date, None);

        note_playlist_last_modified(id, "2026-05-05T00:00:00Z");
        cache.upsert_detail(&detail, 2);
        assert_eq!(
            cache.details[id].last_modified_date.as_deref(),
            Some("2026-05-05T00:00:00Z")
        );

        // Note consumed; a later (user-opened) refresh keeps the recorded timestamp.
        cache.upsert_detail(&detail, 3);
        assert_eq!(
            cache.details[id].last_modified_date.as_deref(),
            Some("2026-05-05T00:00:00Z")
        );
        assert_eq!(cache.details[id].updated_unix_sec, 3);
    }

    #[test]
    fn playlist_disk_cache_partitions_backends_and_heals_legacy_v3_poisoning() {
        let legacy_bili_poisoned = r#"{
            "schema_version": 3,
            "sidebar_playlists": [
                {"id": "toview", "kind": "bili-toview", "title": "稍后再看", "subtitle": "B 站", "description": "", "artwork_url": null, "badge": null},
                {"id": "history", "kind": "bili-history", "title": "观看历史", "subtitle": "B 站", "description": "", "artwork_url": null, "badge": null},
                {"id": "fav-1", "kind": "bili-fav", "title": "我的音乐收藏夹", "subtitle": "B 站", "description": "", "artwork_url": null, "badge": null},
                {"id": "hires-1", "kind": "bili-hires", "title": "Hi-Res 精选", "subtitle": "B 站", "description": "", "artwork_url": null, "badge": null}
            ],
            "details": {},
            "last_sync_unix_sec": 100
        }"#;
        let mut cache: PlaylistDiskCache =
            serde_json::from_str(legacy_bili_poisoned).expect("legacy v3 cache parses");

        assert!(cache.sidebar_for(PlaybackBackend::NetEase).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::QQMusic).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::AppleMusicNative).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::AppleMusicWeb).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::Spotify).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::Local).is_empty());
        assert!(cache.sidebar_for(PlaybackBackend::ExternalSmtc).is_empty());
        assert_eq!(cache.sidebar_for(PlaybackBackend::Bilibili).len(), 4);

        let mk_card = |id: &str, kind: &str, title: &str| MediaCardItem {
            id: id.to_string(),
            kind: kind.to_string(),
            title: title.to_string(),
            subtitle: String::new(),
            description: String::new(),
            artwork_url: None,
            badge: None,
            track_input: None,
        };

        // Writing NetEase migrates legacy Bilibili entries into their own bucket, clears legacy
        // unkeyed `sidebar_playlists`, and rejects foreign kinds from the NetEase bucket.
        cache.upsert_sidebar_for(
            PlaybackBackend::NetEase,
            &[
                mk_card("ne-1", "ne-playlist", "我喜欢的音乐"),
                mk_card("fav-rogue", "bili-fav", "不应混入网易云"),
            ],
            200,
        );
        assert_eq!(cache.schema_version, PLAYLIST_CACHE_SCHEMA_VERSION);
        assert!(cache.sidebar_playlists.is_empty());
        let ne_cards = cache.sidebar_for(PlaybackBackend::NetEase);
        assert_eq!(ne_cards.len(), 1);
        assert_eq!(ne_cards[0].id, "ne-1");
        assert_eq!(cache.sidebar_for(PlaybackBackend::Bilibili).len(), 4);

        let serialized = serde_json::to_string(&cache).expect("serialize v4 cache");
        assert!(
            !serialized.contains("\"sidebar_playlists\""),
            "clean v4 cache must omit empty legacy sidebar_playlists field"
        );

        // Apple Music Native & Web share the apple_music partition; ExternalSmtc never stores.
        cache.upsert_sidebar_for(
            PlaybackBackend::AppleMusicNative,
            &[mk_card("p.am1", "library-playlists", "AM 歌单")],
            201,
        );
        assert_eq!(cache.sidebar_for(PlaybackBackend::AppleMusicWeb).len(), 1);
        cache.upsert_sidebar_for(
            PlaybackBackend::ExternalSmtc,
            &[mk_card("p.ext", "library-playlists", "Should Ignore")],
            202,
        );
        assert!(cache.sidebar_for(PlaybackBackend::ExternalSmtc).is_empty());

        // Clearing Bilibili removes only Bilibili's partition and leaves NetEase / AM untouched.
        cache.clear_sidebar_for(PlaybackBackend::Bilibili);
        assert!(cache.sidebar_for(PlaybackBackend::Bilibili).is_empty());
        assert_eq!(cache.sidebar_for(PlaybackBackend::NetEase).len(), 1);
        assert_eq!(cache.sidebar_for(PlaybackBackend::AppleMusicNative).len(), 1);
    }

    #[test]
    fn playlist_disk_cache_heals_legacy_local_folder_entries() {
        let legacy_local_json = r#"{
            "schema_version": 4,
            "sidebar_by_backend": {
                "local": [
                    {"id": "pl-1", "kind": "local-playlist", "title": "M3U 歌单", "subtitle": "3 首", "description": "", "artwork_url": null, "badge": null},
                    {"id": "sub-1", "kind": "subsonic-playlist", "title": "Navidrome 歌单", "subtitle": "5 首", "description": "", "artwork_url": null, "badge": null},
                    {"id": "dir-1", "kind": "local-folder", "title": "专辑目录 A", "subtitle": "10 首", "description": "", "artwork_url": null, "badge": null},
                    {"id": "wd-1", "kind": "webdav-folder", "title": "WebDAV 目录", "subtitle": "4 首", "description": "", "artwork_url": null, "badge": null}
                ]
            },
            "details": {},
            "last_sync_unix_sec": 300
        }"#;
        let mut cache: PlaylistDiskCache =
            serde_json::from_str(legacy_local_json).expect("legacy local cache parses");

        let healed = cache.sidebar_for(PlaybackBackend::Local);
        assert_eq!(healed.len(), 2);
        assert_eq!(healed[0].id, "pl-1");
        assert_eq!(healed[1].id, "sub-1");

        let mk_card = |id: &str, kind: &str, title: &str| MediaCardItem {
            id: id.to_string(),
            kind: kind.to_string(),
            title: title.to_string(),
            subtitle: String::new(),
            description: String::new(),
            artwork_url: None,
            badge: None,
            track_input: None,
        };
        cache.upsert_sidebar_for(
            PlaybackBackend::Local,
            &[
                mk_card("pl-2", "local-playlist", "用户歌单"),
                mk_card("sub-2", "subsonic-playlist", "服务器歌单"),
                mk_card("dir-2", "local-folder", "不应进入侧栏的目录"),
                mk_card("wd-2", "webdav-folder", "不应进入侧栏的 WebDAV 目录"),
            ],
            301,
        );
        let saved = cache.sidebar_for(PlaybackBackend::Local);
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].id, "pl-2");
        assert_eq!(saved[1].id, "sub-2");
    }
}
