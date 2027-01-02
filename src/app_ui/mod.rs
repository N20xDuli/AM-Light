#![cfg(target_os = "windows")]

use crate::web_am_player;

use crate::am_agent::{
    self, format_artwork_template, format_audio_traits_badge, parse_track_from_am_json,
    AgentStatus, AgentTrackInput, AudioPrefs, CachedTrackMeta, PlaybackMismatchEvent,
};
use crate::am_api::{self, AuthVerifyResult, EditorialShelf, EditorialShelfKind};
use crate::am_import;
use crate::amp_compat::{self, AmpCompatReport};
use crate::audio_viz::{self, AudioOutputDevice, LiveVisualizerSnapshot};
use crate::backends::{
    self, hot_disable_shuffle, hot_enable_shuffle, merge_play_history_entries, BilibiliCdnPref,
    BilibiliQuality, HomePageData, HomeSection, HomeSectionLayout, KuGouQuality, LibraryTabKind,
    LocalNasSource, LocalSourceKind, NetEaseQrState, NetEaseQuality, PlayHistoryBundle, PlayHistoryEntry,
    PlayHistoryTab, PlayReportEvent, PlayReportStage, PlaybackBackend, PlatformCard, PlatformDetail,
    PlatformReleaseSection, QQQuality, RepeatMode, ShelfMoreTarget, SpotifyQuality, WebAmStatus,
};
use crate::bilibili_api;
use crate::blossom_menu_morph::{
    compute_blossom_top_left_placement, normalize_anchor_32, BlossomMenuSlot,
};
use crate::custom_bg::{self, CustomBgConfig, CustomBgMediaKind, CustomBgMode};
use crate::d2d_renderer::{
    self, BlossomFgGuard, D2DRenderer, DerivedAlbumBackdrop, DirtyFramePlan, GlassBtnVariant,
    BackdropStageView, LyricsBackdropConfig, LyricsBackdropStyle, LyricsLatinLetterSpacing, SfIcon, TextAlign, UiSurfaceStyle,
    BACKDROP_DIRTY_ALL, BACKDROP_DIRTY_BOTTOM, BACKDROP_DIRTY_TOP,
};
use crate::liquid_glass_gpu::{GlassUserTint, LiquidGlassStyle, LiquidGlassTuning};
use crate::downloads::{self, DownloadsOverview};
use crate::drm_fix::{self, DrmDiagReport};
use crate::i18n::{self, AppLanguage};
use crate::kugou_api;
use crate::listen_together::{
    self, ListenTogetherFriend, ListenTogetherInvite, ListenTogetherStatus, ListenTogetherUser,
    ParsedListenInvite, RemoteSyncAction,
};
use crate::local_media;
use crate::lyrics::{self, LyricsLiftDistance, NonEmphasisLyricsEffect, ParsedLyrics};
use crate::lyrics_view::{lyrics_click_seek_margin_sec, LyricsHitAction, LyricsViewState};
use crate::motion_art::{self, MotionArtManager, MotionTelemetry, MAX_VIEWPORT_SLOTS};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager;
use crate::native_player;
use crate::pace;
use crate::netease_api;
use crate::perf_policy::{
    self, EffectivePerfDirectives, PerfPolicyConfig, PerfPolicyEngine, PerfPolicyMode,
    PerfTelemetryMonitor, PerfTelemetrySnapshot,
};
use crate::playlist_export;
use crate::popover_morph::LrSpring;
use crate::qq_api;
use crate::smtc::{self, SmtcSessionFilter, SmtcState};
use crate::spotify_api;
use crate::spotify_player;
use crate::theme::{
    Color, CustomThemePalette, RectF, ScopedDarkTheme, Theme, ThemeColorRole, THEME_PRESETS,
};
use crate::updater::{self, PendingUpdateManifest, PostUpdateSummary, ReleaseUpdateInfo};
use crate::visualizers::{VizHitAction, VizStyle, VisualizerState};

/// Custom Win32 message posted when toggling Minimal Mode so `wnd_proc` resizes to/from the square window.
pub const WM_APP_SYNC_MINIMAL_WINDOW: u32 = 0x801B;
/// Custom Win32 message posted when minimizing main window to the Windows System Tray (`SW_HIDE`).
pub const WM_APP_TRAY_HIDE_WINDOW: u32 = 0x801C;
/// Custom Win32 message posted when confirmed exit bypasses the close prompt (`force_exit = true` + `DestroyWindow`).
pub const WM_APP_TRAY_FORCE_EXIT: u32 = 0x801D;
/// Custom Win32 message posted when playing track changes so `wnd_proc` refreshes the tray tooltip.
pub const WM_APP_TRAY_UPDATE_TOOLTIP: u32 = 0x801E;
/// Custom Win32 message posted by single-instance handoff so `wnd_proc` restores & focuses a tray-hidden window cleanly.
pub const WM_APP_TRAY_RESTORE_WINDOW: u32 = 0x801F;
/// Custom Win32 message posted when toggling borderless fullscreen mode on Lyrics or Visualizer.
pub const WM_APP_SYNC_FULLSCREEN_WINDOW: u32 = 0x8020;
/// Custom Win32 message posted when switching Light / Dark / System appearance so `wnd_proc` updates DWM theme.
pub const WM_APP_SYNC_WINDOW_THEME: u32 = 0x8021;
/// Custom Win32 message posted when toggling or editing independent system-wide global media hotkeys.
pub const WM_APP_SYNC_GLOBAL_HOTKEYS: u32 = 0x8022;
/// Custom Win32 message posted by the opt-in `WH_KEYBOARD_LL` fallback hook when a bound slot fires.
pub const WM_APP_GLOBAL_HOTKEY_FALLBACK: u32 = 0x8030;
/// Open or focus the native Settings window.
pub const WM_APP_SETTINGS_WINDOW: u32 = 0x8036;
/// Toggle main window visibility between visible/focused and tray-hidden (global hotkey).
pub const WM_APP_TRAY_TOGGLE_WINDOW: u32 = 0x8037;
/// Dispatch a button click or hover repaint from the custom frosted tray popup window.
pub const WM_APP_TRAY_POPUP_ACTION: u32 = 0x8038;
/// Notify main window that the custom frosted tray popup window dismissed itself.
pub const WM_APP_TRAY_POPUP_CLOSED: u32 = 0x8039;
/// Notify main window of commands from the standalone performance monitor window (e.g. Close).
pub const WM_APP_PERF_MONITOR_CMD: u32 = 0x803A;

static SMTC_POLL_RESET_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WIC_DECODE_SEM: once_cell::sync::Lazy<tokio::sync::Semaphore> =
    once_cell::sync::Lazy::new(|| tokio::sync::Semaphore::new(8));
static PENDING_SYNC_SAVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PENDING_SYNC_DIRTY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static VIRTUAL_PL_SAVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static VIRTUAL_PL_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FILE_DIALOG_OPEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static VOLUME_MONO_EPOCH: once_cell::sync::Lazy<Instant> =
    once_cell::sync::Lazy::new(Instant::now);
static VOLUME_DRAG_GUARD_HWND: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(usize::MAX);
static VOLUME_DRAG_GUARD_UNTIL_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static VOLUME_IPC_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Latest queued volume ratio (`f64::to_bits`), or `u64::MAX` when idle.
static VOLUME_IPC_LATEST_BITS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(u64::MAX);
static VOLUME_IPC_LATEST_BACKEND: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);
static VOLUME_IPC_LATEST_ECHO: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(in crate::app_ui) fn mark_volume_drag_guard(hwnd: usize) {
    let until = VOLUME_MONO_EPOCH.elapsed().as_millis() as u64 + 450;
    VOLUME_DRAG_GUARD_HWND.store(hwnd, std::sync::atomic::Ordering::Release);
    VOLUME_DRAG_GUARD_UNTIL_MS.store(until, std::sync::atomic::Ordering::Release);
}

pub(in crate::app_ui) fn is_volume_drag_guarded(hwnd: usize) -> bool {
    let until = VOLUME_DRAG_GUARD_UNTIL_MS.load(std::sync::atomic::Ordering::Acquire);
    until != 0
        && VOLUME_DRAG_GUARD_HWND.load(std::sync::atomic::Ordering::Acquire) == hwnd
        && (VOLUME_MONO_EPOCH.elapsed().as_millis() as u64) < until
}

pub use runtime_ctx::{
    active_bili_cdn_pref, active_bili_cookie, active_bili_prefer_dolby, active_netease_cookie,
    active_qq_cookie, active_spotify_quality, get_active_playback_backend,
    get_active_playback_backend_id, get_active_playing_backend, get_active_playing_backend_id,
    set_active_playback_backend, set_active_playback_backend_id, set_active_playing_backend,
    set_active_playing_backend_id, sync_am_pending_runtime_paths,
};
use runtime_ctx::sync_backend_runtime_globals;
pub use page_local::{
    apply_local_folder_modal_entries, build_local_folder_modal_entries,
    detect_windows_standard_music_dirs, extract_media_card_year, format_local_file_size,
    group_local_tracks_by_album, group_local_tracks_by_artist, group_local_tracks_by_folder,
    natural_cmp_ci, sort_detail_tracks_in_place, sort_local_tracks_in_place, sort_media_cards,
};
pub use context_menu::{compute_cascading_submenu_rect, is_in_submenu_hover_corridor};
pub use sidebar::{concentric_top_bar_metrics, sidebar_footer_corner_radii};
use empty_state::{label_on, EmptyState};
pub(in crate::app_ui) use sidebar::SidebarBackdropMode;

/// 3-tier visual rendering optimization profile persisted in `AppSettings::visual_render_tier`.
pub use crate::d2d_renderer::VisualRenderTier;
/// Application Light / Dark / System appearance mode persisted in `AppSettings::theme_mode`.
pub use crate::theme::AppThemeMode;
/// Independent visual effect controls for tagged vs. auto-detected emphasized lyrics.
pub use crate::lyrics::LyricsEmphasisEffectConfig;
/// Unified DirectComposition window transition state machine & sample types.
pub use crate::window_transition::{
    MinimizeCommandDecision, WindowRectDip, WindowTransitionKind, WindowTransitionSample,
    WindowTransitionState,
};

fn backend_to_u8(b: PlaybackBackend) -> u8 {
    b.to_u8()
}

#[cfg(test)]
fn backend_from_u8(v: u8) -> PlaybackBackend {
    PlaybackBackend::from_u8(v)
}

pub fn native_tag_to_backend(tag: &str) -> PlaybackBackend {
    match tag {
        "qqmusic" => PlaybackBackend::QQMusic,
        "kugou" => PlaybackBackend::KuGou,
        "podcasts" => PlaybackBackend::ApplePodcasts,
        "local" | "am-pending" => PlaybackBackend::Local,
        "bilibili" => PlaybackBackend::Bilibili,
        "custom-source" => PlaybackBackend::CustomSource,
        "web-am" => PlaybackBackend::AppleMusicWeb,
        _ => PlaybackBackend::NetEase,
    }
}

/// Whether a state's `backend_mode` is a queue tag of the native player.
pub(in crate::app_ui) fn is_native_player_tag(tag: &str) -> bool {
    matches!(
        tag,
        "netease"
            | "qqmusic"
            | "kugou"
            | "podcasts"
            | "local"
            | "am-pending"
            | "bilibili"
            | "custom-source"
            | "web-am"
    )
}

pub fn track_playback_backend(tr: &AgentTrackInput, fallback: PlaybackBackend) -> PlaybackBackend {
    if tr.id.starts_with(am_import::AM_PENDING_ID_PREFIX)
        || tr.id.starts_with("local:")
        || tr.id.starts_with("webdav:")
        || tr.id.starts_with("subsonic:")
    {
        PlaybackBackend::Local
    } else if tr.id.starts_with(crate::custom_sources::CUSTOM_TRACK_ID_PREFIX) {
        PlaybackBackend::CustomSource
    } else if tr.id.starts_with("bili:") {
        PlaybackBackend::Bilibili
    } else if tr.id.starts_with("ne:") {
        if fallback == PlaybackBackend::CustomSource {
            PlaybackBackend::CustomSource
        } else {
            PlaybackBackend::NetEase
        }
    } else if tr.id.starts_with("qq:") {
        if fallback == PlaybackBackend::CustomSource {
            PlaybackBackend::CustomSource
        } else {
            PlaybackBackend::QQMusic
        }
    } else if tr.id.starts_with("kg:") {
        if fallback == PlaybackBackend::CustomSource {
            PlaybackBackend::CustomSource
        } else {
            PlaybackBackend::KuGou
        }
    } else if tr.id.starts_with("pod:") {
        PlaybackBackend::ApplePodcasts
    } else if tr.id.starts_with("sp:") {
        PlaybackBackend::Spotify
    } else {
        fallback
    }
}

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn parse_semver_tuple(raw: &str) -> Option<(u32, u32, u32)> {
    let cleaned = raw
        .trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .split('-')
        .next()?
        .trim();
    let mut parts = cleaned.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_remote_version_newer(current: &str, remote_tag: &str) -> bool {
    match (parse_semver_tuple(current), parse_semver_tuple(remote_tag)) {
        (Some(cur), Some(rem)) => rem > cur,
        _ => false,
    }
}

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

mod actions;
mod alpha_index;
mod comments_modal;
mod compact;
mod context_menu;
mod detail_parts;
use detail_parts::*;
mod dialog_buttons;
use dialog_buttons::{dialog_button_width, dialog_buttons_height, layout_dialog_buttons};
mod empty_state;
mod fetch;
mod helpers;
mod input;
mod key_focus;
mod lifecycle;
mod live_tick;
mod menu_nav;
use live_tick::MiniProgress;
mod local_playlists;
mod metadata_editor;
mod messages;
mod modals;
mod motion;
use motion::*;
mod navigation;
pub(crate) mod native_am_login;
mod netease_inbox;
pub mod cache_stats;
pub use cache_stats::{CacheMemCounts, CacheOverviewSnapshot, PlatformCacheEntry};
mod page_bili_home;
mod page_bili_social;
mod page_bili_ui;
mod page_bili_video;
mod page_custom_sources;
mod page_detail;
mod page_home;
mod page_local;
mod page_netease;
mod page_plugins;
mod page_search;
mod page_settings;
mod language_fonts;
mod playback_and_sync;
mod player_fx;
use player_fx::{Fx, PlayerFx};
mod queue_control;
mod queue_popover;
use queue_popover::QueueFx;
mod queue_session;
mod render_loop;
pub(crate) mod runtime_ctx;
mod scrollbar;
mod settings_home;
mod settings_model;
pub mod settings_nav;
mod settings_widgets;
mod settings_window;
mod shelf;
pub(crate) use settings_window::{SettingsSurface, SettingsWindowCmd, SETTINGS_TITLEBAR_H};
mod sidebar;
mod sidebar_nav;
mod text_edit;
mod tooltip;
use text_edit::{FieldTextStyle, TextFieldId};
mod track_row;
use track_row::*;
mod types;

pub use alpha_index::*;
pub use comments_modal::{CommentsModalAction, CommentsModalState};
pub use local_playlists::{LocalPlaylistAction, LocalPlaylistDialog};
use local_playlists::NEW_LOCAL_PLAYLIST_ID;
pub use helpers::*;
pub use page_bili_home::{
    bili_grid_columns, bili_header_visible_labels, bili_home_channel_labels,
    bili_sidebar_visible_labels, format_bili_count, format_bili_duration, BiliHomeTab,
    BiliHomeUiState, BILI_BLUE, BILI_CHANNELS, BILI_EXCLUDED_LABELS, BILI_PINK,
};
pub use page_bili_social::{BiliFavDetailMore, BiliSocialUiState};
pub use page_bili_video::{
    compute_bili_video_two_column_layout, eval_bili_video_hud_target,
    eval_bili_video_player_hud_target, BiliVideoStageState,
};
pub use page_detail::{
    draw_detail_loading_dots, eval_detail_loading_dots, eval_detail_track_row_reveal,
    DetailLoadTransition, DETAIL_LOADER_EXIT_DURATION_SEC, DETAIL_TRACKS_REVEAL_DURATION_SEC,
    DETAIL_TRACK_MAX_STAGGER_SLOTS, DETAIL_TRACK_ROW_FADE_SEC, DETAIL_TRACK_ROW_STAGGER_SEC,
};
pub use page_plugins::{
    PluginFocusedInput, PluginPendingAction, PluginSliderDrag, PluginsUiState,
};
pub use queue_control::*;
pub use scrollbar::*;
pub use settings_model::*;
pub use types::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MorePopoverSubmenu {
    #[default]
    GoTo,
    AddTo,
    SleepTimer,
    Devices,
}

pub struct AppUi {
    pub settings: AppSettings,
    pub rt: ManagedRuntime,
    pub tx: Sender<AsyncMsg>,
    pub rx: Receiver<AsyncMsg>,
    pub wake_hwnd: usize,

    // Navigation, Page Transitions & Smooth Inertial Scroll
    pub route: PageRoute,
    pub nav_history: Vec<NavHistoryEntry>,
    /// Pages left with Back, which Forward returns to. Going anywhere else clears them.
    pub nav_forward: Vec<NavHistoryEntry>,
    detail_history_cache: Vec<(String, ContainerDetailData, Option<DetailExtraMeta>)>,
    pub route_trans: f32,
    pub route_trans_dir: f32,
    /// Opacity left of the old page while it fades over the new one, `1.0` at the start.
    page_fade_t: f32,
    page_fade_pending: bool,
    page_stretch: PageStretch,
    scroll_restore: Option<ScrollRestore>,
    pub lyrics_open_spring: lyrics::Spring1D,
    pub scroll_y: f32,
    pub scroll_target_y: f32,
    pub scroll_vel_y: f32,
    pub max_scroll_y: f32,
    pub page_scrollbar: PageScrollbarState,
    pub alpha_index: AlphaIndexState,
    pub detail_load_fx: DetailLoadTransition,
    pub sidebar_scroll_y: f32,
    pub sidebar_scroll_target_y: f32,
    pub sidebar_scroll_vel_y: f32,
    pub sidebar_max_scroll_y: f32,
    sidebar_scrollbar: PageScrollbarState,
    wheel: WheelState,
    wheel_glide: WheelGlide,
    pub sidebar_nav_rect: RectF,
    pub sidebar_edit_mode: bool,
    pub sec_library_open: bool,
    pub sec_playlists_open: bool,
    pub sec_bili_seasons_open: bool,
    pub sec_ne_sub_playlists_open: bool,
    pub sidebar_open_spring: lyrics::Spring1D,
    pub sec_library_spring: lyrics::Spring1D,
    pub sec_playlists_spring: lyrics::Spring1D,
    pub sec_bili_seasons_spring: lyrics::Spring1D,
    pub sec_ne_sub_playlists_spring: lyrics::Spring1D,
    pub sidebar_edit_spring: lyrics::Spring1D,
    pub sidebar_sel_y_spring: lyrics::Spring1D,
    pub sidebar_sel_alpha_spring: lyrics::Spring1D,
    sidebar_sel_initialized: bool,
    /// Hash of the row the selection pill rests on or travels to.
    sidebar_sel_key: u64,
    last_hovered_interactive: bool,
    last_comments_hover_hit: Option<usize>,

    // Minimal Mode (compact sidebar-width square window: sidebar + drill-down list + bottom Now Playing bar)
    pub minimal_mode: bool,
    pub minimal_nav_stack: Vec<MinimalNavPage>,
    /// Scroll offset each page below the top of `minimal_nav_stack` was left at.
    minimal_scroll_stack: Vec<f32>,
    pub minimal_sec_discover_open: bool,
    pub minimal_sec_library_open: bool,
    pub minimal_sec_playlists_open: bool,
    pub minimal_sec_bili_seasons_open: bool,
    pub minimal_sec_ne_sub_playlists_open: bool,
    pub minimal_sec_discover_spring: lyrics::Spring1D,
    pub minimal_sec_library_spring: lyrics::Spring1D,
    pub minimal_sec_playlists_spring: lyrics::Spring1D,
    pub minimal_sec_bili_seasons_spring: lyrics::Spring1D,
    pub minimal_sec_ne_sub_playlists_spring: lyrics::Spring1D,
    pub minimal_scroll_y: f32,
    pub minimal_scroll_target_y: f32,
    pub minimal_scroll_vel_y: f32,
    pub minimal_max_scroll_y: f32,
    pub minimal_list_rect: RectF,
    pub minimal_pill_rect: RectF,

    // Search & Input
    pub search_focused: bool,
    pub search_query: String,
    pub search_cursor: usize,
    pub search_sel_anchor: Option<usize>,
    pub search_scroll_x: f32,
    pub search_char_xs: Vec<(usize, f32)>,
    pub search_char_xs_query: String,
    pub search_caret_screen_x: f32,
    pub search_last_click_at: Option<Instant>,
    pub(in crate::app_ui) field_edit: text_edit::FieldEdit,
    pub search_filter: u8, // 0=All, 1=Songs, 2=Artists, 3=Albums, 4=Playlists
    pub last_search_typed: Option<Instant>,
    /// Page the search text was last edited on.
    typed_search_route: Option<PageRoute>,
    pub last_dispatched_query: String,
    pub search_loading: bool,
    pub search_error: Option<String>,
    pub search_req_seq: u64,
    pub search_completed_query: String,
    pub search_recent_queries: Vec<String>,
    pub search_cache: HashMap<String, CachedSearchEntry>,
    search_debounce_gen: u64,
    search_debounce_abort: Option<tokio::task::AbortHandle>,
    search_task_abort: Option<tokio::task::AbortHandle>,

    // Data Caches
    pub home_albums: Vec<MediaCardItem>,
    pub home_playlists: Vec<MediaCardItem>,
    pub home_songs: Vec<AgentTrackInput>,
    pub radio_cards: Vec<MediaCardItem>,
    pub home_shelves: Vec<EditorialShelf>,
    pub browse_shelves: Vec<EditorialShelf>,
    pub browse_category_filter: u8,
    /// By category; empty while loading, no entry when that failed.
    pub ne_browse_cat_cards: HashMap<String, Vec<PlatformCard>>,
    pub radio_shelves: Vec<EditorialShelf>,
    pub home_sections: Vec<HomeSection>,
    pub browse_sections: Vec<HomeSection>,
    pub expanded_shelf_ids: HashSet<String>,
    pub expanded_shelves_rev: u64,
    shelves: shelf::Shelves,
    pub recent_history_bundle: PlayHistoryBundle,
    pub active_history_tab: PlayHistoryTab,
    pub recent_history_rev: u64,
    cached_merged_recent_key: Option<(u64, PlaybackBackend)>,
    cached_merged_recent_tracks: Vec<PlayHistoryEntry>,
    cached_recent_containers_key: Option<(u64, PlaybackBackend)>,
    cached_recent_containers: Vec<MediaCardItem>,
    pub play_history_store: PlayHistoryDiskStore,
    play_history_save_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    play_history_dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_play_history_disk: std::sync::Arc<std::sync::Mutex<Option<PlayHistoryDiskStore>>>,
    active_play_session: Option<ActivePlaySession>,
    pub detail_initial_track_index: Option<usize>,
    pub detail_creator: Option<(String, String, String)>, // (name, kind, id)
    pub detail_extra_tags: Vec<String>,
    pub detail_is_subscribed: Option<bool>,
    pub search_artists: Vec<MediaCardItem>,
    pub search_albums: Vec<MediaCardItem>,
    pub search_playlists: Vec<MediaCardItem>,
    pub search_songs: Vec<AgentTrackInput>,
    pub search_page: u32,
    pub search_num_pages: u32,
    pub search_total_results: u32,
    pub search_has_more: bool,
    pub search_local_cards: Vec<MediaCardItem>,
    pub search_local_songs: Vec<AgentTrackInput>,
    pub lib_cards: HashMap<String, Vec<MediaCardItem>>,
    pub lib_songs: Vec<AgentTrackInput>,
    pub sidebar_playlists: Vec<MediaCardItem>,
    pub sidebar_epoch: u64,
    pub sidebar_playlists_refreshing: bool,
    pub last_manual_playlist_refresh: Option<Instant>,
    pub last_manual_detail_refresh: Option<Instant>,
    pub detail_refresh_anim: RefreshBtnAnim,
    pub detail_refresh_target_id: Option<String>,
    pub sidebar_refresh_anim: RefreshBtnAnim,
    pub last_detail_play_pill_layout: Option<(RectF, RectF, RectF)>,
    pub last_detail_hb_pill_layout: Option<(RectF, RectF, RectF)>,
    spotify_auth_epoch: u64,
    pub detail_data: Option<ContainerDetailData>,
    pub(in crate::app_ui) detail_ui: DetailPageUi,
    pub detail_loading: bool,
    pub detail_error: Option<String>,
    pub artist_release_tab: usize, // 0 = 全部, 1..=N = specific ArtistReleaseSection
    pub detail_sort_mode: DetailSortMode,
    detail_sort_overrides: HashMap<String, DetailSortMode>,
    home_shelves_rev: u64,
    browse_shelves_rev: u64,
    radio_shelves_rev: u64,
    home_fallback_rev: u64,
    radio_cards_rev: u64,
    detail_data_rev: u64,
    lib_cards_rev: u64,
    lib_songs_rev: u64,
    search_results_rev: u64,
    downloads_rev: u64,
    detail_task_abort: Option<tokio::task::AbortHandle>,
    track_motion_task_abort: Option<(String, tokio::task::AbortHandle)>,
    home_in_flight: std::sync::Arc<std::sync::atomic::AtomicU32>,
    browse_in_flight: std::sync::Arc<std::sync::atomic::AtomicU32>,
    radio_in_flight: std::sync::Arc<std::sync::atomic::AtomicU32>,
    lib_in_flight: HashMap<&'static str, std::sync::Arc<std::sync::atomic::AtomicU32>>,
    pub detail_mem_cache: HashMap<String, (std::sync::Arc<ContainerDetailData>, Instant)>,
    detail_mem_meta_cache: HashMap<String, DetailExtraMeta>,
    pub lib_route_fetched_at: HashMap<String, Instant>,
    detail_mem_lru: HashMap<String, u64>,
    detail_mem_lru_seq: u64,
    lyrics_queue_version: u64,
    lyrics_queue_sync_epoch: u64,
    last_lyrics_queue_sig: (u8, u64, u64, usize, u64, bool, u64, usize),
    last_queue_backend: Option<PlaybackBackend>,
    pub downloads_info: DownloadsOverview,
    pub downloads_paused: bool,

    // Playback, Audio, Visualizer, Lyrics
    /// Pinned active audio playback engine (`None` follows browse `settings.playback_backend` when idle).
    /// Allows seamless cross-source playback (e.g. NetEase song inside AM search) and preserves active
    /// playback + queue across UI source switches until the user plays a track on the new source.
    pub playing_backend: Option<PlaybackBackend>,
    /// Unified mixed-source queue for hybrid/virtual AM playlists & merged search so clicking Play/Shuffle
    /// never drops other-source tracks and Next/Prev/auto-advance seamlessly cross playback engines!
    pub hybrid_queue: Vec<AgentTrackInput>,
    pub hybrid_original_queue: Vec<AgentTrackInput>,
    pub hybrid_queue_index: usize,
    pub hybrid_queue_active: bool,
    hybrid_queue_ver: u64,
    pub smtc: SmtcState,
    pub agent_status: AgentStatus,
    pub audio_prefs: AudioPrefs,
    pub devices: Vec<AudioOutputDevice>,
    pub am_exclusive_status: crate::am_exclusive::ExclusiveStatusSnapshot,
    last_am_exclusive_rev: u64,
    /// Must stay `false` by default per requirement: "空间音频风味等的开关和设置默认隐藏"
    pub shuffle_on: bool,
    pub repeat_on: bool,
    pub repeat_mode: RepeatMode,
    pub show_lyrics_overlay: bool,
    pub show_queue_popover: bool,
    pub show_more_popover: bool,
    pub show_sidebar_footer_popover: bool,
    pub show_settings_overlay: bool,
    pub settings_overlay_open_t: f32,
    settings_overlay_vel: f32,
    pub settings_overlay_rect: RectF,
    pub(crate) settings_overlay_surface: Option<Box<SettingsSurface>>,
    pub(in crate::app_ui) apple_park_preview_rect: RectF,
    pub(in crate::app_ui) apple_park_preview_scroll_y: f32,
    pub(in crate::app_ui) apple_park_preview_scroll_target_y: f32,
    pub(in crate::app_ui) apple_park_preview_scroll_vel_y: f32,
    pub(in crate::app_ui) apple_park_preview_max_scroll_y: f32,
    pub cache_overview: CacheOverviewSnapshot,
    cache_scan_in_flight: bool,
    pub supporters: SupportersState,

    pub(in crate::app_ui) accent_rgb_expanded: bool,
    pub(in crate::app_ui) glass_tint_rgb_expanded: bool,
    pub(in crate::app_ui) active_theme_role: ThemeColorRole,
    pub(in crate::app_ui) active_custom_bg_stop: CustomBgGradientStop,
    pub(in crate::app_ui) dl_sung_rgb_expanded: bool,
    pub(in crate::app_ui) dl_unsung_rgb_expanded: bool,
    pub viz_state: VisualizerState,
    pub immersive_viz_hud_alpha: f32,
    pub latest_viz_snap: LiveVisualizerSnapshot,
    pub lyrics_view: LyricsViewState,
    pub desktop_lyrics: crate::desktop_lyrics::DesktopLyricsBridge,
    pub(in crate::app_ui) perf_window: crate::perf_window::PerfWindowBridge,
    pub current_lyrics_key: String,
    pub current_lyrics: Option<ParsedLyrics>,
    current_lyrics_rev: u64,
    pub lyrics_loading: bool,
    pub auth_result: Option<AuthVerifyResult>,
    pub official_account: am_api::OfficialClientAccountInfo,
    pub netease_account: netease_api::NetEaseAccountInfo,
    pub netease_qr: Option<NetEaseQrState>,
    netease_qr_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub qq_account: qq_api::QQAccountInfo,
    pub qq_qr_session: Option<qq_api::QQQrSession>,
    pub qq_qr_poll_in_flight: bool,
    pub qq_qr_last_poll: Instant,
    pub qq_qr_art_key: Option<String>,
    qq_qr_art_seq: u64,
    qq_qr_create_seq: u64,
    pub kugou_account: kugou_api::KuGouAccountInfo,
    pub kugou_qr: Option<NetEaseQrState>,
    kugou_qr_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub kugou_qr_mode: kugou_api::KuGouQrLoginMode,
    pub local_home_summary: String,
    pub local_scanning: bool,
    pub(in crate::app_ui) local_rescan_queued: bool,
    pub local_songs: Vec<AgentTrackInput>,
    pub local_track_file_sizes: HashMap<String, u64>,
    pub local_track_folder_paths: HashMap<String, String>,
    pub local_albums: Vec<MediaCardItem>,
    pub local_artists: Vec<MediaCardItem>,
    pub local_folders: Vec<MediaCardItem>,
    pub local_playlists: Vec<MediaCardItem>,
    pub local_filter_query: String,
    pub local_filter_focused: bool,
    pub local_filter_rect: RectF,
    pub local_music_subtab: LocalMusicSubTab,
    pub local_selected_artist_key: Option<String>,
    pub local_selected_album_key: Option<String>,
    pub local_selected_folder_key: Option<String>,
    pub local_master_scroll_y: f32,
    pub local_master_scroll_target_y: f32,
    pub local_master_scroll_vel_y: f32,
    pub local_master_max_scroll_y: f32,
    pub local_master_rect: RectF,
    pub local_more_menu_open: bool,
    /// First playlist listed in that menu, when they do not all fit.
    pub local_more_menu_first: usize,
    pub local_more_btn_rect: RectF,
    pub local_more_menu_rect: RectF,
    pub local_sort_mode: LocalMusicSortMode,
    pub local_batch: LocalBatchState,
    pub local_anim: LocalUiAnimState,
    pub local_cover_match_running: bool,
    pub local_folder_modal: Option<LocalFolderPickerModalState>,
    pub comments_modal: CommentsModalState,
    pub bili_home: page_bili_home::BiliHomeUiState,
    pub bili_social: page_bili_social::BiliSocialUiState,
    /// Track started from a feed card and the parts of its video that should follow it.
    pub bili_pending_parts: Option<(String, Vec<AgentTrackInput>)>,
    pub bili_video_stage: BiliVideoStageState,
    pub bili_video_engine: crate::bili_video::BiliVideoEngine,
    pub local_lyrics_indexed_count: usize,
    pub local_lib_rev: u64,
    pub local_sources_panel_open: bool,
    local_viewport_cover_pending: std::collections::VecDeque<AgentTrackInput>,
    local_viewport_cover_enqueued: HashSet<String>,
    local_viewport_cover_last_flush: Instant,
    local_viewport_cover_inflight: bool,
    pub nas_editor: NasEditorState,
    pub bili_account: bilibili_api::BiliAccountInfo,
    pub bili_qr: Option<NetEaseQrState>,
    bili_qr_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub qr_zoom_open: bool,
    pub sleep_timer: SleepTimerMode,
    sleep_timer_gen: u64,
    sleep_timer_abort: Option<tokio::task::AbortHandle>,
    pub web_am_status: WebAmStatus,
    pub(in crate::app_ui) native_am_login: native_am_login::NativeAmLoginUi,
    pub(in crate::app_ui) metadata_editor: Option<metadata_editor::MetadataEditorModal>,
    pub(in crate::app_ui) closing_metadata_editor: Option<metadata_editor::MetadataEditorModal>,
    pub(in crate::app_ui) metadata_editor_open_spring: lyrics::Spring1D,
    pub(in crate::app_ui) metadata_editor_rev: u64,
    pub spotify_status: spotify_player::SpotifyWebStatus,
    pub spotify_account: Option<spotify_api::SpotifyAccountInfo>,
    pub spotify_token_box_focused: bool,
    pub token_box_focused: bool,
    pub token_box_rect: RectF,

    // Pending artwork downloads & catalog enrichment caches
    pending_art: HashSet<String>,
    failed_art: HashSet<String>,
    art_attempted_dims: HashMap<String, u32>,
    art_epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pending_art_uploads: std::collections::VecDeque<(
        String,
        String,
        bool,
        u64,
        crate::d2d_renderer::DecodedArtworkCpu,
    )>,
    pending_art_bytes: std::collections::VecDeque<(String, bool, Vec<u8>)>,
    enriched_adam_ids: HashSet<String>,
    smtc_catalog_cache: HashMap<String, CachedSmtcEnrichment>,

    // Debounced async disk writers (eliminates blocking FlushFileBuffers on UI thread & 17x startup write storm!)
    settings_save_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    settings_dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_settings_disk: std::sync::Arc<std::sync::Mutex<Option<AppSettings>>>,
    playlist_cache_save_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    playlist_cache_dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_playlist_cache_disk: std::sync::Arc<std::sync::Mutex<Option<PlaylistDiskCache>>>,

    // Cached active queue slice (O(1) Arc clone instead of per-frame Vec<AgentTrackInput> deep clone!)
    play_next_queue_ver: u64,
    /// Song and position the player was at when a start was requested. Until the new song is
    /// ready, the web player and Spotify go on reporting it.
    loading_replaces: Option<(String, f64)>,
    /// Bumped for every start requested from the UI; see `StartRequest`.
    play_start_seq: u64,
    /// `play_start_seq` as seen by the starts running in the background; see `StartTicket`.
    newest_start: tokio::sync::watch::Sender<queue_control::NewestStart>,
    /// Playback is being started by the app itself (next song, skipped song), not by the user.
    auto_starting: bool,
    consecutive_play_failures: u32,
    last_user_nav: Option<Instant>,
    /// When a skip was last sent to Spotify or the web player, and the song shown at that moment.
    skipped_from: Option<(Instant, Option<String>, String)>,
    /// The mixed queue's current song has not been handed to its engine yet; Play starts it here.
    pending_hybrid_start: Option<f64>,
    /// Position to seek to once the song being started plays.
    resume_seek_sec: Option<f64>,
    /// A restored list handed back to its own player, with the request that started it.
    restored_list_start: Option<(u64, Vec<AgentTrackInput>, usize)>,
    /// The last transport command was Pause, so a failed song must not start the next one.
    paused_by_user: bool,
    /// Queue row picked up in the queue popover.
    queue_drag_track: Option<AgentTrackInput>,
    queue_saver: queue_session::QueueSaver,
    /// First upcoming row of `cached_queue_tracks`.
    cached_queue_upcoming_at: usize,
    cached_queue_sig: (u8, u64, u64, usize, u64, bool, u64, usize),
    cached_queue_tracks: std::sync::Arc<[AgentTrackInput]>,
    // Zero-clone tracklist & precomputed lowercase local-search caches (O(1) Arc clone per frame!)
    cached_lib_songs_hybrid: std::cell::RefCell<CachedLibSongsHybrid>,
    cached_detail_tracks_hybrid: std::cell::RefCell<CachedDetailTracksHybrid>,
    cached_detail_tracks_sorted: std::cell::RefCell<CachedDetailTracksSorted>,
    cached_local_search: std::cell::RefCell<LocalSearchCache>,
    // Safe >=180ms hover album/playlist detail prefetch (aborted immediately on route change!)
    hover_prefetch_candidate: Option<(String, String, String, Instant)>,
    hover_prefetch_in_flight: Option<(String, tokio::task::AbortHandle)>,
    hover_card_seen_this_frame: bool,
    last_home_scroll_at: Instant,

    // Transient feedback banner & click-to-play buffering state
    pub banner_text: Option<(String, bool, Instant)>,
    pub banner_duration_ms: u64,
    pub banner_toast_rect: RectF,
    pub banner_hovered: bool,
    pub banner_can_expand: bool,
    banner_hover_last_at: Option<Instant>,
    /// 0 → 1 while a new message takes the place of the one on screen.
    banner_swap_t: f32,
    banner_swap_from_w: f32,
    pub playback_loading: bool,
    pub playback_loading_started: Option<Instant>,
    pub playback_loading_track_id: Option<String>,
    pub playback_loading_container_id: Option<String>,
    pub loading_cmd_epoch: u64,
    pub last_agent_seq: u64,
    pub last_native_seq: u64,
    pub last_spotify_seq: u64,
    last_smtc_event_seq: u64,
    smtc_event_pull_in_flight: std::sync::Arc<std::sync::atomic::AtomicBool>,
    smtc_pub_thumb_key: String,
    pub spinner_phase: f32,
    pub is_window_maximized: bool,
    pub is_window_fullscreen: bool,
    pub is_window_focused: bool,
    pub is_window_minimized: bool,
    pub current_monitor_hz: u32,
    pub current_monitor_phys_size: (u32, u32),
    pub latched_lyrics_uncompressed: bool,
    latched_lyrics_clarity_track_key: String,

    // Pointer, Dragging & Hit-testing
    pub mouse_pos: (f32, f32),
    pub mouse_down: bool,
    /// What the button went down on. A click counts only if it comes up on the same thing.
    press_target: Option<u64>,
    /// The press that is held opened or closed a menu, so letting go does nothing.
    menu_press: bool,
    /// Rest of a horizontal wheel movement too small to turn a cover.
    wheel_h_left: f32,
    pub(in crate::app_ui) key_focus: key_focus::KeyFocus,
    pub active_drag: Option<ActiveDrag>,
    last_drag_ipc: Instant,
    last_repeat_trigger: Option<Instant>,
    pub hit_regions: Vec<HitRegion>,
    pub search_box_rect: RectF,
    pub measured_fps: f32,
    fps_frames: u32,
    fps_window_start: Instant,

    // Monotonic wall-clock playhead anchor, external SMTC phase/seek guards & lyrics duration guard
    playhead_anchor_sec: f64,
    playhead_anchor_inst: Instant,
    playhead_startup_floor_sec: f64,
    track_started_at: Option<Instant>,
    pending_open_lyrics_after_minimal_exit: bool,
    pub last_smtc_timeline_univ: i64,
    smtc_stale_prev_univ: Option<i64>,
    smtc_anchor_calibrated: bool,
    pub smtc_optimistic_seek: Option<(f64, Instant)>,
    pub seek_antibounce_lock: Option<(f64, Instant)>,
    pub optimistic_pause_until: Option<Instant>,
    pub post_resume_sync_until: Option<Instant>,
    control_dispatch_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    play_pause_lane: queue_control::CommandLane,
    smtc_seek_pre_univ: i64,
    native_seek_wait_seq: u64,
    pub lyrics_fetched_with_dur: f64,
    pub lyrics_manual_override_key: String,
    lyrics_req_seq: u64,
    lyrics_task_abort: Option<tokio::task::AbortHandle>,
    eq_bars_smooth: [f32; 5],
    hover_alphas: HashMap<u64, f32>,
    hover_backdrop_bands: HashMap<u64, u8>,
    visited_hover_keys: HashSet<u64>,
    has_settling_hover: bool,
    drawing_sidebar: bool,
    pub narrow_sidebar_overlay_open: bool,
    /// The overlay sidebar was opened by the user, not left over from narrowing the window.
    sidebar_drawer_used: bool,
    pub compact_tab_x: crate::popover_morph::LrAnimated,
    pub compact_tab_w: crate::popover_morph::LrAnimated,
    pub compact_tab_init: bool,
    pub compact_tab_drag_lift: crate::popover_morph::LrAnimated,
    pub compact_tab_drag_active: bool,
    pub compact_tab_drag_x: Option<f32>,
    last_sidebar_footer_click_at: Option<Instant>,
    pub theme_crossfade_t: f32,
    theme_crossfade_pending_capture: bool,
    pub last_win_w: f32,
    pub last_win_h: f32,
    last_sb_right_x: f32,
    motion_art: MotionArtManager,
    visible_home_motion_urls: Vec<String>,
    visible_home_motion_targets: Vec<(String, u32)>,
    prefetch_home_motion_targets: Vec<(String, u32)>,
    rendered_home_motion_urls: Vec<String>,
    rendered_home_motion_cards: Vec<(String, RectF)>,
    motion_fade_alphas: HashMap<String, f32>,
    visited_motion_fade_urls: HashSet<String>,
    detail_motion_fade: (String, f32),
    has_settling_motion_fade: bool,
    track_motion_urls: HashMap<String, Option<String>>,
    pending_motion_tracks: HashSet<String>,
    last_lyrics_motion_url: Option<String>,
    last_detail_motion_url: Option<String>,
    last_rendered_motion_seq: u64,
    last_card_motion_seqs: HashMap<String, u64>,
    drawn_home_motion_seqs: HashMap<String, u64>,
    last_progress_pixel_bucket: i32,
    last_progress_sec_bucket: i32,
    home_eq_cadence_accum_sec: f32,
    last_sidebar_eq_rect: Option<RectF>,
    live: live_tick::LiveTick,
    tooltip: tooltip::Tooltip,
    last_visible_playing_row_rect: Option<RectF>,
    last_detail_hero_rect: Option<RectF>,
    last_detail_hero_radius: f32,
    last_detail_hero_id: String,
    last_detail_hero_kind: String,
    last_detail_hero_artwork: Option<String>,
    last_detail_hero_fallback_artwork: Option<String>,
    last_detail_hero_is_artist: bool,
    last_detail_dots_btn_rect: Option<(String, RectF)>,
    live_ctx_anchor_this_frame: Option<RectF>,
    last_home_scene_fp: u64,
    settled_home_baseline_valid: bool,
    last_dirty_plan: DirtyFramePlan,
    cadence_stats: CadenceStats,
    pub update_checking: bool,
    pub update_status_msg: Option<String>,
    pub update_latest_url: Option<String>,
    pub latest_release_info: Option<ReleaseUpdateInfo>,
    pub update_modal: Option<UpdateAvailableModalState>,
    pub whats_new_modal: Option<WhatsNewModalState>,
    update_download_tag: Option<String>,
    update_download_auto_launch: std::sync::Arc<std::sync::atomic::AtomicBool>,
    update_download_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    update_download_abort: Option<tokio::task::AbortHandle>,
    startup_tasks_started: bool,
    art_fading_until: Option<Instant>,
    frame_dt: f32,
    pub playlist_cache: PlaylistDiskCache,
    pub playlist_diff_anim: Option<PlaylistDiffAnimState>,
    playlist_sync_in_flight: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub drm_diag: DrmDiagReport,
    pub drm_repair_running: bool,
    pub amp_compat: Option<AmpCompatReport>,
    pub amp_compat_checking: bool,
    pub playback_mismatch_toast_count: u32,
    pub playback_mismatch_unread_count: u32,
    pub recent_playback_mismatches: Vec<PlaybackMismatchEvent>,
    pub settings_scroll_to_local_nas: bool,
    pub settings_nav: settings_nav::SettingsNavState,
    /// True while the detached Settings window is using the shared settings renderer.
    pub(crate) settings_window_view: bool,
    settings_locating: bool,
    settings_controls: settings_widgets::SettingsControls,
    pub(crate) settings_hwnd: usize,
    pub(crate) pending_settings_section: Option<settings_nav::SettingsSectionId>,
    pub(crate) pending_settings_detail: Option<settings_nav::SettingsDetailPage>,
    pub detail_req_seq: u64,
    pub detail_desc_scroll_y: f32,
    pub detail_desc_scroll_target_y: f32,
    pub detail_desc_scroll_vel_y: f32,
    pub detail_desc_max_scroll_y: f32,
    pub detail_desc_rect: RectF,
    pub albums_cover_flow: bool,
    pub cover_flow_index: f32,
    cover_flow_vel: f32,
    pub cover_flow_target: i32,
    pub playlists_cover_flow: bool,
    pub playlists_cover_flow_index: f32,
    playlists_cover_flow_vel: f32,
    pub playlists_cover_flow_target: i32,
    pub cover_launch_anim: Option<CoverLaunchAnimState>,
    pub cover_return_anim: Option<CoverReturnAnimState>,
    pub(in crate::app_ui) last_clicked_hit_rect: Option<RectF>,
    pub win_max_trans: f32,
    pub win_max_going_max: bool,
    pub window_transition: WindowTransitionState,
    last_mem_trim_at: Instant,
    pending_route_mem_trim: bool,
    pending_heavy_mem_trim: bool,
    prev_route: PageRoute,
    prev_window_minimized: bool,
    lightweight_mem_trim_count: u64,
    heavy_mem_trim_count: u64,
    // Seamless detail-page cover placeholder during async loading (eliminates black-frame disappearance!)
    pub pending_detail_id: String,
    pub pending_detail_title: String,
    pub pending_detail_artwork: Option<String>,
    pub pending_detail_motion_url: Option<String>,
    /// Cached artist name -> `(kind, id, display_name, artwork_url)` for instant repeat navigation.
    pub(in crate::app_ui) artist_name_id_cache:
        HashMap<(PlaybackBackend, String), (String, String, String, Option<String>)>,
    // Unified `•••` Liquid Glass Context Menu + Cross-Platform Playlist Transfer Modal + Play Next Queue
    pub context_menu: Option<ContextMenuState>,
    menu_nav: menu_nav::MenuNav,
    pub artist_picker_modal: Option<ArtistPickerModal>,
    pub transfer_modal: Option<PlaylistTransferState>,
    pub bg_playlist_transfer: Option<PlaylistTransferState>,
    playlist_transfer_abort: Option<tokio::task::AbortHandle>,
    playlist_transfer_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    playlist_transfer_gen: u64,
    pub am_auto_add_pending_count: usize,
    pub local_am_upload_running: bool,
    pub am_pending_sync: Vec<am_import::AmPendingSyncEntry>,
    pub am_virtual_playlists: Vec<am_import::VirtualPlaylist>,
    pub am_sync_running: bool,
    pub am_sync_status_text: Option<String>,
    pub am_sync_last_report: Option<(String, bool)>,
    am_sync_abort: Option<tokio::task::AbortHandle>,
    am_sync_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub listen_together: ListenTogetherUiState,
    pub ne_inbox: netease_inbox::NetEaseInboxUiState,
    pub ne_inbox_btn_anchor: RectF,
    mini_marquee_title_key: String,
    mini_marquee_start: Instant,
    mini_marquee_text_w: f32,
    mini_marquee_box_w: f32,
    player_fx: PlayerFx,
    queue_fx: QueueFx,
    pub queue_popover_rect: RectF,
    pub queue_scroll_y: f32,
    pub queue_scroll_target_y: f32,
    pub queue_scroll_vel_y: f32,
    pub queue_max_scroll_y: f32,
    pub play_next_queue: std::collections::VecDeque<AgentTrackInput>,
    /// Source playlist of the current queue `(backend, id, title, kind)` for「前往播放列表」.
    pub playing_source_playlist: Option<(PlaybackBackend, String, String, String)>,
    #[cfg(test)]
    test_base_queue: Option<Vec<AgentTrackInput>>,
    #[cfg(test)]
    test_artist_lookup: Option<String>,
    pub last_mouse_move_at: Instant,
    pub last_user_interaction_at: Instant,
    has_active_glass_motion: bool,
    pub last_glass_refraction_blend: f32,
    has_active_custom_bg_animation: bool,
    last_custom_bg_active: bool,
    toggle_slide_anims: HashMap<u64, f32>,
    seg_slide_anims: HashMap<u64, f32>,
    /// How fast the values of the two maps above move.
    toggle_speeds: pace::Speeds,
    seg_speeds: pace::Speeds,
    has_settling_toggle: bool,
    #[cfg(test)]
    seen_toggle_ids_this_frame: std::collections::HashSet<u64>,
    pub queue_popover_anchor: RectF,
    pub more_popover_anchor: RectF,
    /// The player bar drew its own volume control (inline slider or collapsed speaker trigger),
    /// so the more popover leaves its volume row out.
    pub bar_volume_visible: bool,
    pub show_volume_popover: bool,
    pub volume_popover_anchor: RectF,
    pub volume_popover_rect: RectF,
    pub volume_popover_open_spring: lyrics::Spring1D,
    pub volume_popover_anim_t: f32,
    pub volume_popover_leave_sec: f32,
    pub more_popover_rect: RectF,
    pub sidebar_footer_popover_anchor: RectF,
    pub sidebar_footer_popover_rect: RectF,
    pub more_popover_artist_submenu_open: bool,
    pub more_popover_artist_row_rect: RectF,
    /// When non-empty the more popover lists these artists instead of its regular rows.
    pub more_popover_artists_only: Vec<String>,
    /// Artist link rect of the bottom player bar: the anchor of the multi-artist menu.
    pub player_bar_artist_hit: RectF,
    /// The active cascading submenu of the bottom player bar `•••` popover.
    pub more_popover_submenu_kind: MorePopoverSubmenu,
    /// Legacy mirror (`true` when `more_popover_submenu_kind == Devices`), kept synced.
    pub more_popover_submenu_devices: bool,
    pub more_popover_goto_artists_expanded: bool,
    pub more_popover_devices_row_rect: RectF,
    pub more_popover_sleep_row_rect: RectF,
    pub more_popover_add_to_row_rect: RectF,
    pub more_popover_submenu_rect: RectF,
    pub more_popover_submenu_scroll_y: f32,
    pub more_popover_submenu_max_scroll_y: f32,
    /// Selected platform tab inside Settings > Library "下载音质" (`None` follows active backend).
    pub download_quality_settings_backend: Option<PlaybackBackend>,
    pub lt_btn_anchor: RectF,
    pub context_menu_open_spring: lyrics::Spring1D,
    pub context_submenu_open_spring: lyrics::Spring1D,
    pub queue_popover_open_spring: lyrics::Spring1D,
    pub more_popover_open_spring: lyrics::Spring1D,
    /// How far the panel that switches the source is open.
    pub sidebar_footer_popover_t: f32,
    pub more_popover_submenu_open_spring: lyrics::Spring1D,
    /// How far each of these menus is open; [`MenuTurns`] moves them on.
    pub more_popover_anim_t: f32,
    pub queue_popover_anim_t: f32,
    pub output_device_popover_anim_t: f32,
    pub context_menu_anim_t: f32,
    menu_turns: MenuTurns,
    pub(in crate::app_ui) blossom_menus: BlossomMenus,
    pub lt_modal_open_spring: lyrics::Spring1D,
    pub transfer_modal_open_spring: lyrics::Spring1D,
    pub update_modal_open_spring: lyrics::Spring1D,
    pub whats_new_modal_open_spring: lyrics::Spring1D,
    pub artist_picker_modal_open_spring: lyrics::Spring1D,
    pub close_prompt_open_spring: lyrics::Spring1D,
    pub banner_toast_spring: lyrics::Spring1D,
    pub banner_expand_spring: lyrics::Spring1D,
    closing_context_menu: Option<ContextMenuState>,
    closing_local_folder_modal: Option<LocalFolderPickerModalState>,
    local_folder_open_spring: lyrics::Spring1D,
    closing_transfer_modal: Option<PlaylistTransferState>,
    closing_update_modal: Option<UpdateAvailableModalState>,
    closing_whats_new_modal: Option<WhatsNewModalState>,
    closing_artist_picker_modal: Option<ArtistPickerModal>,
    closing_banner_toast: Option<(String, bool)>,
    pub album_bg_expand: Option<AlbumBgExpandState>,
    pub album_bg_expand_spring: lyrics::Spring1D,
    backdrop_fp: BackdropFingerprint,
    // Collapsible Apple Music Native Backend Setup Guide state
    pub am_native_guide_expanded: bool,
    // Collapsible Adaptive Performance Policy UI & Runtime State
    perf_policy_engine: PerfPolicyEngine,
    perf_directives: EffectivePerfDirectives,
    perf_telemetry_monitor: Option<PerfTelemetryMonitor>,
    perf_telemetry_override: Option<PerfTelemetrySnapshot>,
    last_vram_poll_at: Instant,
    last_perf_frame_ms: f32,
    perf_vram_sampled_at: Option<Instant>,
    last_perf_telemetry: PerfTelemetrySnapshot,
    last_perf_target_hz: u32,
    last_perf_was_animating: bool,
    last_perf_sync_interval: u32,
    perf_high_hz_streak: u32,
    // System Tray Close Prompt Modal (`关闭 AM Light`)
    pub close_prompt_open: bool,
    pub local_playlist_dialog: Option<LocalPlaylistDialog>,
    closing_local_playlist_dialog: Option<LocalPlaylistDialog>,
    local_playlist_dialog_spring: lyrics::Spring1D,
    /// When set, the open prompt asks this question instead of how to close the window.
    pub confirm_prompt: Option<ConfirmPrompt>,
    pub close_prompt_remember: bool,
    last_tray_tooltip_title: String,
    // Floating Audio Output Device Popover (`跟随系统默认` + WASAPI render endpoints)
    pub show_output_device_popover: bool,
    pub output_device_popover_anchor: RectF,
    pub output_device_popover_rect: RectF,
    pub output_device_scroll_y: f32,
    pub output_device_scroll_target_y: f32,
    pub output_device_scroll_vel_y: f32,
    pub output_device_max_scroll_y: f32,
    pub output_device_popover_open_spring: lyrics::Spring1D,
    last_devices_refreshed_at: Option<Instant>,
    // Independent Win32 system-wide global media hotkeys (`WM_HOTKEY` / `WH_KEYBOARD_LL`) state
    pub recording_global_hotkey: Option<GlobalHotkeySlot>,
    pub global_hotkey_conflicts: [bool; GlobalHotkeySlot::COUNT],
    pub global_hotkey_fallback_active: [bool; GlobalHotkeySlot::COUNT],
    pub selected_global_hotkey: GlobalHotkeySlot,
    pub global_hotkey_editor_layer: u32,
    pub prev_lyr_open_visible: bool,
    pub liked_track_ids_optimistic: std::collections::HashSet<String>,
    pub(in crate::app_ui) netease_liked_ids: std::collections::HashSet<String>,
    pub(in crate::app_ui) am_favorited_ids: std::collections::HashSet<String>,
    pub(in crate::app_ui) am_favorite_queried_ids: std::collections::HashSet<String>,
    // NetEase Infinite Personal FM rolling deduplication & auto-refill state
    pub netease_personal_fm_active: bool,
    pub netease_personal_fm_seen_ids: std::collections::VecDeque<String>,
    pub netease_personal_fm_refilling: bool,
    netease_personal_fm_gen: u64,
    netease_personal_fm_last_err_at: Option<Instant>,
    /// State of the queue last looked at for a refill.
    netease_personal_fm_checked_rev: Option<u64>,
    pub custom_source_ui: page_custom_sources::CustomSourceUiState,
    pub(in crate::app_ui) network_proxy_editor: Option<(NetworkProxyTarget, String)>,
    pub plugins_ui: page_plugins::PluginsUiState,
    pub ui_layout: crate::plugins::ui_layout::UiLayoutManager,
    pub lyrics_canvas_host: crate::plugins::lyrics_canvas::LyricsCanvasHost,
    pub lyrics_webview_host: crate::plugins::lyrics_webview::LyricsWebViewHost,
    webview_last_plugin_id: String,
    webview_last_track_key: String,
    webview_last_lyrics_key: String,
    webview_last_cover_url: String,
    webview_last_theme_fp: u64,
    webview_last_clock_push: Option<Instant>,
    webview_last_audio_push: Option<Instant>,
    webview_fallback_notified: Option<String>,
}

impl AppUi {
    /// Returns `true` when browsing Bilibili in video-first card mode (as opposed to Pure Music Player mode).
    pub fn is_bili_video_mode(&self) -> bool {
        self.settings.playback_backend == PlaybackBackend::Bilibili
            && self.settings.bili_ui_mode == BiliUiMode::Video
    }

    /// Applies an interactive volume drag sample immediately to UI state, refreshes the 450ms
    /// post-drag snapback guard, and coalesces backend volume IPC through the single-flight worker.
    pub(in crate::app_ui) fn apply_volume_drag_ratio(&mut self, ratio: f64, commit: bool) {
        let v = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            self.settings.playback_volume.clamp(0.0, 1.0)
        };
        self.settings.playback_volume = v;
        self.smtc.volume = Some(v);
        // On the way down to silence the volume passes values nobody chose.
        if commit && v > 0.01 {
            self.settings.unmuted_volume = v;
        }
        am_agent::set_saved_volume(v);
        native_player::set_saved_volume(v);
        spotify_player::set_saved_volume(v);
        crate::web_am_player::set_saved_volume(v);
        mark_volume_drag_guard(self.wake_hwnd);
        self.dispatch_volume_ipc(v, false);
        if commit && self.wake_hwnd != 0 {
            self.save_settings();
        }
    }

    /// Single-flight latest-value dispatcher for backend volume IPC. At most one async worker runs
    /// at a time; intermediate drag samples overwrite `VOLUME_IPC_LATEST_BITS` in place so the
    /// worker always converges immediately to the final value without spawning unbounded tasks.
    pub(in crate::app_ui) fn dispatch_volume_ipc(&self, vol: f64, echo_state: bool) {
        if self.wake_hwnd == 0 {
            return;
        }
        let backend = self.effective_playing_backend();
        if backend == PlaybackBackend::ExternalSmtc {
            return;
        }
        let v = vol.clamp(0.0, 1.0);
        VOLUME_IPC_LATEST_BACKEND.store(backend.to_u8(), std::sync::atomic::Ordering::Release);
        if echo_state {
            VOLUME_IPC_LATEST_ECHO.store(true, std::sync::atomic::Ordering::Release);
        }
        VOLUME_IPC_LATEST_BITS.store(v.to_bits(), std::sync::atomic::Ordering::Release);
        if VOLUME_IPC_IN_FLIGHT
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
        let sp_tok = non_empty_opt(&self.settings.spotify_token);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            struct InFlightReset {
                armed: bool,
            }
            impl Drop for InFlightReset {
                fn drop(&mut self) {
                    if self.armed {
                        VOLUME_IPC_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
                    }
                }
            }
            let mut reset = InFlightReset { armed: true };
            loop {
                let bits =
                    VOLUME_IPC_LATEST_BITS.swap(u64::MAX, std::sync::atomic::Ordering::AcqRel);
                if bits == u64::MAX {
                    reset.armed = false;
                    VOLUME_IPC_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
                    if VOLUME_IPC_LATEST_BITS.load(std::sync::atomic::Ordering::Acquire)
                        != u64::MAX
                        && VOLUME_IPC_IN_FLIGHT
                            .compare_exchange(
                                false,
                                true,
                                std::sync::atomic::Ordering::AcqRel,
                                std::sync::atomic::Ordering::Acquire,
                            )
                            .is_ok()
                    {
                        reset.armed = true;
                        continue;
                    }
                    break;
                }
                let target_v = f64::from_bits(bits).clamp(0.0, 1.0);
                let be = PlaybackBackend::from_u8(
                    VOLUME_IPC_LATEST_BACKEND.load(std::sync::atomic::Ordering::Acquire),
                );
                let should_echo =
                    VOLUME_IPC_LATEST_ECHO.swap(false, std::sync::atomic::Ordering::AcqRel);
                let res = match be {
                    PlaybackBackend::AppleMusicWeb
                    | PlaybackBackend::NetEase
                    | PlaybackBackend::QQMusic
                    | PlaybackBackend::KuGou
                    | PlaybackBackend::Local
                    | PlaybackBackend::Bilibili
                    | PlaybackBackend::CustomSource
                    | PlaybackBackend::ApplePodcasts => {
                        tokio::task::spawn_blocking(move || {
                            native_player::control("volume", Some(target_v))
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                    }
                    PlaybackBackend::Spotify => {
                        spotify_player::control("volume", Some(target_v), sp_tok.as_deref()).await
                    }
                    PlaybackBackend::AppleMusicNative => {
                        tokio::task::spawn_blocking(move || {
                            am_agent::control("volume", Some(target_v))
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                    }
                    PlaybackBackend::ExternalSmtc => continue,
                };
                if should_echo
                    && !is_volume_drag_guarded(hwnd)
                    && VOLUME_IPC_LATEST_BITS.load(std::sync::atomic::Ordering::Acquire)
                        == u64::MAX
                {
                    if let Ok(st) = res {
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                        Self::post_ui_wake(hwnd);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod detail_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod player_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod page_bili_tests;
