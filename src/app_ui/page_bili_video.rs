//! Bilibili Video Playback Page + Real-Time Danmaku Stage (`page_bili_video.rs`).
//!
//! Renders a native two-column windowed HD Bilibili video detail page (pinned 16:9 player with
//! real-time outlined Danmaku, UP card + follow, inline Danmaku input, video stats, 5-action row,
//! inline comments on the left; expandable collection/multi-P list and related videos on the
//! right, strictly ad-free) while preserving the borderless fullscreen cinema player.

use super::page_bili_home::{
    bili_blue_text, bili_border, bili_pill_bg, bili_pill_hover, bili_pink_text, bili_surface,
    bili_text_muted, bili_text_primary, bili_text_secondary, format_bili_count,
    format_bili_duration, format_bili_pubdate, BILI_BLUE, BILI_PINK,
};
use super::page_bili_ui::{
    hud_chip_width, hud_pill_width, land, without_menu_mark, wrap_chips, HudPill, CHIP_H, CHIP_PITCH,
    HUD_FG,
};
use super::*;
use crate::bili_danmaku::{DanmakuConfig, DanmakuItem, DanmakuTimelineCache};
use crate::bili_sponsorblock::{SponsorBlockCategory, SponsorSegment};
use crate::bili_video::{BiliVideoStats, BiliVideoStatus, DecodedVideoFrame};
use crate::bilibili_api::{BiliFeedVideoItem, BiliVideoEpisode, BiliVideoPageInfo};
use crate::i18n::ui_label;
use crate::comments::{
    parse_comment_rich_segments, CommentLinkTarget, CommentPlatform, CommentRichSegment,
    CommentSortTab, CommentTrackQuery, CommentsFetchRequest, SongCommentItem,
};

pub(in crate::app_ui) const BILI_VIDEO_TEX_KEY: &str = "__bili_video_stage__";

/// Intrinsic aspect-ratio class of a Bilibili video controlling its windowed page layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BiliVideoAspectClass {
    /// 16:9, 16:10, and ultrawide (`width / height >= 1.42`).
    #[default]
    Widescreen,
    /// 1:1 and 4:3 (`0.85 <= width / height < 1.42`) — immersive left player + right playlist/related.
    SquareOr4x3,
    /// Vertical 9:16 / 3:4 (`width / height < 0.85`) — 3-column layout (left comments | center video | right playlist/related).
    Portrait,
}

/// Classifies a video's display dimensions into Widescreen (`16:9`/`16:10`),
/// SquareOr4x3 (`1:1`/`4:3`), or Portrait (`9:16`/`3:4`).
pub fn classify_bili_video_aspect(width: u32, height: u32) -> BiliVideoAspectClass {
    if width == 0 || height == 0 {
        return BiliVideoAspectClass::Widescreen;
    }
    let ratio = width as f32 / height as f32;
    if ratio < 0.85 {
        BiliVideoAspectClass::Portrait
    } else if ratio < 1.42 {
        BiliVideoAspectClass::SquareOr4x3
    } else {
        BiliVideoAspectClass::Widescreen
    }
}

/// Computed windowed layout rectangles for any Bilibili video aspect ratio and PiP/dock factor.
#[derive(Clone, Copy, Debug)]
pub struct BiliVideoWindowLayout {
    pub aspect_class: BiliVideoAspectClass,
    pub player_rect: RectF,
    pub base_player_h: f32,
    pub left_scroll_rect: RectF,
    pub right_scroll_rect: Option<RectF>,
    pub portrait_action_dock_rect: Option<RectF>,
    pub portrait_three_col: bool,
    pub portrait_full_bleed: bool,
}

#[derive(Clone, Copy, Debug)]
struct BiliVideoLayoutDetail {
    layout: BiliVideoWindowLayout,
    docked_player_rect: RectF,
    pip_player_rect: RectF,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct BiliCommentsCacheKey {
    comments_epoch: u64,
    len: usize,
    first_id_sig: u64,
    content_sig: u64,
    text_w_q: u32,
    font_size_q: u16,
    lang: u8,
}

struct CachedRichComment {
    /// Height of the whole text, also when only its first lines are shown.
    text_h: f32,
    lines: Option<Vec<RichLayoutLine>>,
    left_meta: String,
    left_meta_w: f32,
    like_txt: String,
}

/// Transient undo toast displayed after automatically or manually skipping a SponsorBlock segment.
#[derive(Clone, Debug)]
pub struct BiliSponsorSkipToast {
    pub uuid: String,
    pub category: SponsorBlockCategory,
    pub from_sec: f64,
    pub to_sec: f64,
    pub created_at: Instant,
}

fn hash_bili_comments_sig(comments: &[SongCommentItem]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0100_0000_01b3);
    };
    let n = comments.len().min(COMMENTS_SHOWN);
    mix(&mut h, n as u64);
    for idx in [0usize, n / 2, n.saturating_sub(1)] {
        if let Some(it) = comments.get(idx) {
            mix(&mut h, it.id.len() as u64);
            for b in it.id.bytes().take(12) {
                mix(&mut h, b as u64);
            }
            mix(&mut h, it.content.len() as u64);
            mix(&mut h, it.liked_count);
            mix(&mut h, it.liked as u64);
            mix(&mut h, it.emotes.len() as u64);
            mix(&mut h, it.jump_links.len() as u64);
        }
    }
    h
}

fn hash_str_sig(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Overdamped scalar spring (`zeta = 1.15`, `omega = 18.0`, clamped `[0.0, 1.0]`) for strictly
/// zero-overshoot docked <-> PiP interpolation even across rapid scroll reversals.
fn step_overdamped_scalar_01(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    omega: f32,
    zeta: f32,
    dt_sec: f32,
) {
    let dt = dt_sec.clamp(0.001, 0.05);
    let tgt = target.clamp(0.0, 1.0);
    if (*pos - tgt).abs() < 0.002 && vel.abs() < 0.01 {
        *pos = tgt;
        *vel = 0.0;
        return;
    }
    let steps = ((dt / 0.004).ceil() as usize).clamp(1, 16);
    let h = dt / (steps as f32);
    let k = omega * omega;
    let c = 2.0 * zeta * omega;
    for _ in 0..steps {
        let err = *pos - tgt;
        let acc = -k * err - c * (*vel);
        *vel += acc * h;
        *pos += (*vel) * h;
        if *pos <= 0.0 {
            *pos = 0.0;
            if *vel < 0.0 {
                *vel = 0.0;
            }
        } else if *pos >= 1.0 {
            *pos = 1.0;
            if *vel > 0.0 {
                *vel = 0.0;
            }
        }
    }
    if (*pos - tgt).abs() < 0.002 && vel.abs() < 0.01 {
        *pos = tgt;
        *vel = 0.0;
    }
}

/// Hard containment invariant ensuring the video player rect never clips outside `bounds`.
fn clamp_rect_inside_bounds(rect: RectF, bounds: RectF) -> (RectF, [bool; 4]) {
    let w = rect.w.max(64.0).min(bounds.w.max(64.0));
    let h = rect.h.max(36.0).min(bounds.h.max(36.0));
    let max_x = (bounds.right() - w).max(bounds.x);
    let max_y = (bounds.bottom() - h).max(bounds.y);
    let x = rect.x.clamp(bounds.x, max_x);
    let y = rect.y.clamp(bounds.y, max_y);
    let clamped = [
        (x - rect.x).abs() > 0.01,
        (y - rect.y).abs() > 0.01,
        (w - rect.w).abs() > 0.01,
        (h - rect.h).abs() > 0.01,
    ];
    (RectF::new(x, y, w, h), clamped)
}

/// Complete UI, Danmaku, metadata, and scroll state for the Bilibili Video Stage.
pub struct BiliVideoStageState {
    pub open: bool,
    pub danmaku_enabled: bool,
    pub danmaku_config: DanmakuConfig,
    pub danmaku_items: Vec<DanmakuItem>,
    pub danmaku_rev: u64,
    pub danmaku_cache: DanmakuTimelineCache,
    pub dm_clock_sec: f64,
    pub danmaku_loading: bool,
    pub danmaku_error: Option<String>,
    pub active_track_id: String,
    pub active_bvid: String,
    pub active_cid: u64,
    pub available_heights: Vec<u32>,
    pub is_favored: bool,
    pub fav_busy: bool,
    pub resolve_epoch: u64,
    pub hud_alpha: f32,
    pub open_t: f32,
    pub stage_rect: RectF,
    pub video_fit_rect: RectF,
    pub pending_release_tex: bool,
    // Two-column windowed HD page state:
    pub page_info: Option<BiliVideoPageInfo>,
    pub page_info_loading: bool,
    pub page_info_error: Option<String>,
    pub desc_expanded: bool,
    pub collection_expanded: bool,
    pub parts_expanded: bool,
    pub liked: bool,
    pub disliked: bool,
    pub like_busy: bool,
    /// `None` until the account's own coins on this video are known.
    pub coined: Option<bool>,
    pub coin_busy: bool,
    pub confirm: Option<BiliVideoConfirm>,
    pub followed_up: bool,
    pub follow_busy: bool,
    pub comments_sort: CommentSortTab,
    pub comments: Vec<SongCommentItem>,
    pub comments_total: Option<u64>,
    pub comments_loading: bool,
    pub comments_error: Option<String>,
    pub comments_epoch: u64,
    pub comments_page: u32,
    pub comments_next_offset: Option<String>,
    pub comments_resolved_oid: Option<String>,
    pub comments_has_more: bool,
    pub comments_loading_more: bool,
    pub comments_more_error: Option<String>,
    pub danmaku_input: String,
    pub danmaku_focused: bool,
    pub danmaku_sending: bool,
    pub danmaku_input_rect: RectF,
    pub dm_settings_tab: u8,
    pub dm_block_input: String,
    pub dm_block_focused: bool,
    pub dm_block_input_rect: RectF,
    pub dm_cloud_sync_busy: bool,
    pub sponsor_segments: Vec<SponsorSegment>,
    pub sponsor_skipped_uuids: std::collections::HashSet<String>,
    pub sponsor_undo_toast: Option<BiliSponsorSkipToast>,
    pub sponsor_prompt_seg: Option<SponsorSegment>,
    pub left_scroll_y: f32,
    pub left_scroll_target_y: f32,
    pub left_scroll_vel_y: f32,
    pub left_max_scroll_y: f32,
    pub left_scroll_rect: RectF,
    pub right_scroll_y: f32,
    pub right_scroll_target_y: f32,
    pub right_scroll_vel_y: f32,
    pub right_max_scroll_y: f32,
    pub right_scroll_rect: RectF,
    pub pip_info_rect: RectF,
    pub pip_info_scroll_y: f32,
    pub pip_info_scroll_target_y: f32,
    pub pip_info_scroll_vel_y: f32,
    pub pip_info_max_scroll_y: f32,
    pub left_scroll_hold_sec: f32,
    pub right_scroll_hold_sec: f32,
    pub left_scroll_active_t: f32,
    pub right_scroll_active_t: f32,
    pub left_scroll_active_target: f32,
    pub right_scroll_active_target: f32,
    pub right_margin_flash_t: f32,
    pub active_popover: Option<BiliVideoPopover>,
    pub popover_anchor: RectF,
    pub popover_rect: RectF,
    pub popover_open_t: f32,
    popover_vel: f32,
    /// Menu being drawn. Outlives `active_popover` while it fades out.
    pub popover_shown: Option<BiliVideoPopover>,
    /// Question being drawn. Outlives `confirm` while it fades out.
    pub confirm_shown: Option<BiliVideoConfirm>,
    /// Where `hud_alpha` is heading.
    pub hud_target: f32,
    /// Ids of long comments shown in full.
    pub expanded_comments: HashSet<String>,
    pub last_nonzero_volume: f64,
    pub volume_bar_rect: RectF,
    pub volume_btn_rect: RectF,
    pub volume_popover_opened_by_hover: bool,
    pub player_rect: RectF,
    pub anim_player_rect: RectF,
    pub anim_player_vel: [f32; 4],
    pub target_player_rect: RectF,
    pub anim_player_rad: f32,
    pub anim_player_seeded: bool,
    pub last_layout_win_size: (f32, f32),
    pub last_known_video_dims: Option<(u32, u32)>,
    pub pip_active: bool,
    pub pip_visual_t: f32,
    pub pip_morph_t: f32,
    pub pip_morph_vel: f32,
    pub aspect_rect_anim_active: bool,
    pub layout_mode_transition_t: f32,
    pub prev_portrait_three_col: bool,
    pub prev_aspect_class: BiliVideoAspectClass,
    pub last_hover_hit_idx: Option<usize>,
    pub(in crate::app_ui) last_main_hover_hit_idx: Option<usize>,
    comments_layout_key: BiliCommentsCacheKey,
    cached_comments: Vec<CachedRichComment>,
    pub rich_comment_layout_builds: u64,
    meta_title_cache_key: (u64, u32),
    meta_title_cached_h: f32,
    meta_desc_cache_key: (u64, u32),
    meta_desc_cached_h: f32,
    pub last_player_activity_at: Instant,
    pub pointer_in_player: bool,
    pub pointer_left_player_at: Option<Instant>,
    pub show_video_stats: bool,
    pub last_switch_seq: u64,
    pub switch_transition_t: f32,
    pub switch_toast: Option<(String, Instant)>,
    pub launch_from_rect: Option<RectF>,
    pub launch_artwork_url: Option<String>,
    pub launch_started_at: Option<Instant>,
    pub launch_duration_sec: f32,
    pub seek_pause_resume_playing: bool,
    pub awaiting_seek_video_ready: bool,
    pub awaiting_seek_target_sec: f64,
    pub awaiting_seek_started_at: Option<Instant>,
    pub internal_seek_pause_guard: bool,
    pub awaiting_startup_video_ready: bool,
    pub awaiting_startup_started_at: Option<Instant>,
    pub startup_resume_playing: bool,
    pub startup_hold_audio_paused: bool,
    pub presented_frame_session_id: u64,
    pub right_key_down_at: Option<Instant>,
    pub right_key_long_press_active: bool,
    pub shortcut_osd: Option<(String, Instant)>,
    /// `0.0` = full video height, `1.0` = half video height (50%) when scrolling down into comments.
    pub comment_scroll_shrink_t: f32,
    pub active_aspect_class: BiliVideoAspectClass,
    /// Vertical offset (DIP) during TikTok/Douyin portrait swipe drag & spring-back / switch impulse.
    pub portrait_swipe_offset_y: f32,
    pub portrait_swipe_vel_y: f32,
    pub portrait_last_wheel_switch_at: Option<Instant>,
    pub portrait_history_stack: Vec<AgentTrackInput>,
    /// Optional deterministic `(width, height)` override used by offline layout & screenshot tests.
    pub video_aspect_override_for_test: Option<(u32, u32)>,
}

impl Default for BiliVideoStageState {
    fn default() -> Self {
        Self {
            open: false,
            danmaku_enabled: true,
            danmaku_config: DanmakuConfig::default(),
            danmaku_items: Vec::new(),
            danmaku_rev: 0,
            danmaku_cache: DanmakuTimelineCache::default(),
            dm_clock_sec: 0.0,
            danmaku_loading: false,
            danmaku_error: None,
            active_track_id: String::new(),
            active_bvid: String::new(),
            active_cid: 0,
            available_heights: Vec::new(),
            is_favored: false,
            fav_busy: false,
            resolve_epoch: 0,
            hud_alpha: 1.0,
            open_t: 0.0,
            stage_rect: RectF::default(),
            video_fit_rect: RectF::default(),
            pending_release_tex: false,
            page_info: None,
            page_info_loading: false,
            page_info_error: None,
            desc_expanded: false,
            collection_expanded: false,
            parts_expanded: false,
            liked: false,
            disliked: false,
            like_busy: false,
            coined: None,
            coin_busy: false,
            confirm: None,
            followed_up: false,
            follow_busy: false,
            comments_sort: CommentSortTab::Hot,
            comments: Vec::new(),
            comments_total: None,
            comments_loading: false,
            comments_error: None,
            comments_epoch: 0,
            comments_page: 1,
            comments_next_offset: None,
            comments_resolved_oid: None,
            comments_has_more: false,
            comments_loading_more: false,
            comments_more_error: None,
            danmaku_input: String::new(),
            danmaku_focused: false,
            danmaku_sending: false,
            danmaku_input_rect: RectF::default(),
            dm_settings_tab: 0,
            dm_block_input: String::new(),
            dm_block_focused: false,
            dm_block_input_rect: RectF::default(),
            dm_cloud_sync_busy: false,
            sponsor_segments: Vec::new(),
            sponsor_skipped_uuids: std::collections::HashSet::new(),
            sponsor_undo_toast: None,
            sponsor_prompt_seg: None,
            left_scroll_y: 0.0,
            left_scroll_target_y: 0.0,
            left_scroll_vel_y: 0.0,
            left_max_scroll_y: 0.0,
            left_scroll_rect: RectF::default(),
            right_scroll_y: 0.0,
            right_scroll_target_y: 0.0,
            right_scroll_vel_y: 0.0,
            right_max_scroll_y: 0.0,
            right_scroll_rect: RectF::default(),
            pip_info_rect: RectF::default(),
            pip_info_scroll_y: 0.0,
            pip_info_scroll_target_y: 0.0,
            pip_info_scroll_vel_y: 0.0,
            pip_info_max_scroll_y: 0.0,
            left_scroll_hold_sec: 0.0,
            right_scroll_hold_sec: 0.0,
            left_scroll_active_t: 0.0,
            right_scroll_active_t: 0.0,
            left_scroll_active_target: 0.0,
            right_scroll_active_target: 0.0,
            right_margin_flash_t: 0.0,
            active_popover: None,
            popover_anchor: RectF::default(),
            popover_rect: RectF::default(),
            popover_open_t: 0.0,
            popover_vel: 0.0,
            popover_shown: None,
            confirm_shown: None,
            hud_target: 1.0,
            expanded_comments: HashSet::new(),
            last_nonzero_volume: 0.85,
            volume_bar_rect: RectF::default(),
            volume_btn_rect: RectF::default(),
            volume_popover_opened_by_hover: false,
            player_rect: RectF::default(),
            anim_player_rect: RectF::default(),
            anim_player_vel: [0.0; 4],
            target_player_rect: RectF::default(),
            anim_player_rad: 0.0,
            anim_player_seeded: false,
            last_layout_win_size: (0.0, 0.0),
            last_known_video_dims: None,
            pip_active: false,
            pip_visual_t: 0.0,
            pip_morph_t: 0.0,
            pip_morph_vel: 0.0,
            aspect_rect_anim_active: false,
            layout_mode_transition_t: 1.0,
            prev_portrait_three_col: false,
            prev_aspect_class: BiliVideoAspectClass::Widescreen,
            last_hover_hit_idx: None,
            last_main_hover_hit_idx: None,
            comments_layout_key: BiliCommentsCacheKey::default(),
            cached_comments: Vec::new(),
            rich_comment_layout_builds: 0,
            meta_title_cache_key: (0, 0),
            meta_title_cached_h: 24.0,
            meta_desc_cache_key: (0, 0),
            meta_desc_cached_h: 20.0,
            last_player_activity_at: Instant::now(),
            pointer_in_player: false,
            pointer_left_player_at: None,
            show_video_stats: false,
            last_switch_seq: 0,
            switch_transition_t: 0.0,
            switch_toast: None,
            launch_from_rect: None,
            launch_artwork_url: None,
            launch_started_at: None,
            launch_duration_sec: 0.34,
            seek_pause_resume_playing: false,
            awaiting_seek_video_ready: false,
            awaiting_seek_target_sec: 0.0,
            awaiting_seek_started_at: None,
            internal_seek_pause_guard: false,
            awaiting_startup_video_ready: false,
            awaiting_startup_started_at: None,
            startup_resume_playing: false,
            startup_hold_audio_paused: false,
            presented_frame_session_id: 0,
            right_key_down_at: None,
            right_key_long_press_active: false,
            shortcut_osd: None,
            comment_scroll_shrink_t: 0.0,
            active_aspect_class: BiliVideoAspectClass::Widescreen,
            portrait_swipe_offset_y: 0.0,
            portrait_swipe_vel_y: 0.0,
            portrait_last_wheel_switch_at: None,
            portrait_history_stack: Vec::new(),
            video_aspect_override_for_test: None,
        }
    }
}

impl BiliVideoStageState {
    pub fn launch_raw_progress(&self, reduce_motion: bool) -> Option<(RectF, f32)> {
        if !self.open || reduce_motion {
            return None;
        }
        let from_r = self.launch_from_rect?;
        let started = self.launch_started_at?;
        let dur = self.launch_duration_sec.max(0.12);
        let raw_t = (started.elapsed().as_secs_f32() / dur).clamp(0.0, 1.0);
        if raw_t >= 0.995 {
            None
        } else {
            Some((from_r, raw_t))
        }
    }

    pub fn is_launch_anim_active(&self) -> bool {
        self.launch_raw_progress(false).is_some()
    }

    pub fn has_active_scroll(&self) -> bool {
        self.open
            && (scroll_is_moving(
                self.left_scroll_y,
                self.left_scroll_vel_y,
                self.left_scroll_target_y,
            ) || scroll_is_moving(
                self.right_scroll_y,
                self.right_scroll_vel_y,
                self.right_scroll_target_y,
            ) || scroll_is_moving(
                self.pip_info_scroll_y,
                self.pip_info_scroll_vel_y,
                self.pip_info_scroll_target_y,
            ) || self.left_scroll_hold_sec > 0.005
                || self.right_scroll_hold_sec > 0.005
                || self.left_scroll_active_t != self.left_scroll_active_target
                || self.right_scroll_active_t != self.right_scroll_active_target
                || self.right_margin_flash_t > 0.005)
    }

    pub fn has_active_player_layout_anim(&self) -> bool {
        if !self.open || !self.anim_player_seeded {
            return false;
        }
        let pip_target = if self.pip_active { 1.0 } else { 0.0 };
        let (at, to, vel) = (self.anim_player_rect, self.target_player_rect, self.anim_player_vel);
        self.aspect_rect_anim_active
            || scroll_is_moving(at.x, vel[0], to.x)
            || scroll_is_moving(at.y, vel[1], to.y)
            || scroll_is_moving(at.w, vel[2], to.w)
            || scroll_is_moving(at.h, vel[3], to.h)
            || (self.pip_morph_t - pip_target).abs() > 0.002
            || self.pip_morph_vel.abs() > 0.01
            || (self.pip_visual_t - pip_target).abs() > 0.005
            || self.layout_mode_transition_t < 0.995
    }

    pub fn is_animating(&self, video_playing: bool, reduce_motion: bool) -> bool {
        if !self.open {
            return false;
        }
        if !reduce_motion {
            if self.is_launch_anim_active() {
                return true;
            }
            if self.open_t < 0.995 {
                return true;
            }
            if self.switch_transition_t > 0.01 {
                return true;
            }
            if self.popover_open_t != if self.active_popover.is_some() { 1.0 } else { 0.0 } {
                return true;
            }
            // Otherwise a bar that starts to fade in as playback is paused stays half visible.
            if self.hud_alpha != self.hud_target {
                return true;
            }
            if self.has_active_scroll() {
                return true;
            }
            if self.has_active_player_layout_anim() {
                return true;
            }
            if self.portrait_swipe_offset_y.abs() > 0.4 || self.portrait_swipe_vel_y.abs() > 2.0 {
                return true;
            }
        }
        if self.switch_toast.is_some()
            || self.shortcut_osd.is_some()
            || self.sponsor_undo_toast.is_some()
            || self.right_key_down_at.is_some()
            || self.right_key_long_press_active
        {
            return true;
        }
        if video_playing {
            return true;
        }
        self.danmaku_loading
            || self.page_info_loading
            || self.comments_loading
            || self.comments_loading_more
            || self.dm_cloud_sync_busy
            || self.awaiting_seek_video_ready
            || self.awaiting_startup_video_ready
    }

    pub fn format_danmaku_count(&self) -> String {
        let n = self.danmaku_items.len();
        if n >= 10_000 {
            format!("{:.1}w 条弹幕", n as f64 / 10_000.0)
        } else {
            format!("{n} 条弹幕")
        }
    }
}

/// Unified auto-hide evaluation for both windowed player box and fullscreen video stage.
/// - Forces `1.0` when paused, seeking/popover open, loading, or under `reduce_motion`.
/// - When cursor leaves the player area while playing, hides after `0.8s`.
/// - When cursor idles inside the player area, hides after `2.5s` (`4.5s` near control chrome).
pub fn eval_bili_video_player_hud_target(
    in_player: bool,
    near_controls: bool,
    idle_in_player_sec: f32,
    left_player_sec: f32,
    is_playing: bool,
    force_visible: bool,
    reduce_motion: bool,
) -> f32 {
    if force_visible || !is_playing || reduce_motion {
        return 1.0;
    }
    if in_player {
        let limit = if near_controls { 4.5 } else { 2.5 };
        if idle_in_player_sec < limit {
            1.0
        } else {
            0.0
        }
    } else if left_player_sec < 0.8 {
        1.0
    } else {
        0.0
    }
}

/// Computes full windowed layout detail (docked rect, floating PiP rect, columns, and exterior
/// portrait action dock) across all three Bilibili aspect-ratio modes:
/// - `Widescreen` (`16:9` / `16:10`): exact-ratio left video + full-height left scroll + floating PiP.
/// - `SquareOr4x3` (`1:1` / `4:3`): exact-ratio edge-to-edge left video + tightened centered 2-column pair + floating PiP.
/// - `Portrait` (`9:16` / `3:4`): uncapped 3-column desktop stage with dedicated 50px exterior action dock.
fn compute_bili_video_layout_detail(
    win_rect: RectF,
    top_h: f32,
    aspect_class: BiliVideoAspectClass,
    video_w: u32,
    video_h: u32,
    shrink_t: f32,
) -> BiliVideoLayoutDetail {
    let body_y = win_rect.y + top_h;
    let body_h = (win_rect.h - top_h).max(180.0);
    let shrink = shrink_t.clamp(0.0, 1.0);

    match aspect_class {
        BiliVideoAspectClass::Portrait => {
            let pad_x = if win_rect.w >= 1440.0 { 24.0 } else { 16.0 };
            let avail_w = (win_rect.w - pad_x * 2.0).max(320.0);
            let avail_h = (body_h - 22.0).max(320.0);
            let nat_ratio = if video_w > 0 && video_h > 0 {
                (video_w as f32 / video_h as f32).clamp(0.42, 0.85)
            } else {
                9.0 / 16.0
            };
            if avail_w >= 960.0 {
                const MIN_LEFT_TOP_CLEAR: f32 = 200.0;
                const MIN_RIGHT_TOP_CLEAR: f32 = 372.0;
                let left_gap = 16.0f32;
                let dock_gap_l = 10.0f32;
                let dock_w = 50.0f32;
                let dock_gap_r = 14.0f32;
                let total_gap = left_gap + dock_gap_l + dock_w + dock_gap_r;
                let min_left_w = 260.0f32;
                let min_right_w = 276.0f32;
                let min_left_total = (pad_x + min_left_w + left_gap).max(MIN_LEFT_TOP_CLEAR);
                let min_right_total = (dock_gap_l + dock_w + dock_gap_r + min_right_w + pad_x)
                    .max(MIN_RIGHT_TOP_CLEAR);
                let ideal_full_w = (win_rect.h * nat_ratio).round();
                let portrait_full_bleed =
                    ideal_full_w <= (win_rect.w - min_left_total - min_right_total);

                let (center_w, player_h, player_y) = if portrait_full_bleed {
                    (ideal_full_w.max(260.0), win_rect.h, win_rect.y)
                } else {
                    let max_center_w =
                        (avail_w - min_left_w - min_right_w - total_gap).max(260.0);
                    let ideal_w = avail_h * nat_ratio;
                    let (cw, ph) = if ideal_w <= max_center_w {
                        (ideal_w.round().max(260.0), avail_h.round())
                    } else {
                        let cw = max_center_w.round();
                        (cw, (cw / nat_ratio).round().clamp(320.0, avail_h))
                    };
                    let py = body_y + 10.0 + ((avail_h - ph) * 0.5).floor();
                    (cw, ph, py)
                };

                let rem_w = (avail_w - center_w - total_gap).max(min_left_w + min_right_w);
                let left_w_pref = (rem_w * 0.49).clamp(min_left_w, 580.0);
                let right_w_pref = (rem_w - left_w_pref).clamp(min_right_w, 580.0);
                let total_w = left_w_pref + center_w + right_w_pref + total_gap;
                let x0_pref = win_rect.x + ((win_rect.w - total_w) * 0.5).max(pad_x);
                let mut player_x = x0_pref + left_w_pref + left_gap;
                if portrait_full_bleed {
                    let min_px = win_rect.x + MIN_LEFT_TOP_CLEAR;
                    let max_px = (win_rect.right() - MIN_RIGHT_TOP_CLEAR - center_w).max(min_px);
                    player_x = player_x.clamp(min_px, max_px);
                }
                let max_left_avail = (player_x - left_gap - (win_rect.x + pad_x)).max(160.0);
                let left_w = left_w_pref.min(max_left_avail);
                let x0 = (player_x - left_gap - left_w).max(win_rect.x + 4.0);
                let player_rect = RectF::new(player_x, player_y, center_w, player_h);
                let dock_y = body_y + 10.0;
                let dock_h = (win_rect.bottom() - dock_y - 10.0).max(120.0);
                let dock_rect = RectF::new(
                    player_rect.right() + dock_gap_l,
                    dock_y,
                    dock_w,
                    dock_h,
                );
                let right_start_x = dock_rect.right() + dock_gap_r;
                let max_right_avail = (win_rect.right() - pad_x - right_start_x).max(160.0);
                let right_w = right_w_pref.min(max_right_avail);
                let left_scroll_rect = RectF::new(
                    x0 - 4.0,
                    body_y + 10.0,
                    left_w + 8.0,
                    (win_rect.bottom() - (body_y + 10.0)).max(120.0),
                );
                let right_scroll_rect = RectF::new(
                    right_start_x - 4.0,
                    body_y + 10.0,
                    right_w + 8.0,
                    (win_rect.bottom() - (body_y + 10.0)).max(120.0),
                );
                return BiliVideoLayoutDetail {
                    layout: BiliVideoWindowLayout {
                        aspect_class,
                        player_rect,
                        base_player_h: player_h,
                        left_scroll_rect,
                        right_scroll_rect: Some(right_scroll_rect),
                        portrait_action_dock_rect: Some(dock_rect),
                        portrait_three_col: true,
                        portrait_full_bleed,
                    },
                    docked_player_rect: player_rect,
                    pip_player_rect: player_rect,
                };
            }
            // Narrow window fallback for portrait videos
            let player_h = (body_h * 0.56).clamp(240.0, 540.0);
            let player_w = (player_h * nat_ratio).round().clamp(200.0, avail_w);
            let origin_x = win_rect.x + pad_x;
            let px = origin_x + (avail_w - player_w) * 0.5;
            let player_rect = RectF::new(px, body_y + 10.0, player_w, player_h);
            let left_scroll_top = player_rect.bottom() + 10.0;
            let left_scroll_rect = RectF::new(
                origin_x - 4.0,
                left_scroll_top,
                avail_w + 8.0,
                (win_rect.bottom() - left_scroll_top).max(60.0),
            );
            BiliVideoLayoutDetail {
                layout: BiliVideoWindowLayout {
                    aspect_class,
                    player_rect,
                    base_player_h: player_h,
                    left_scroll_rect,
                    right_scroll_rect: None,
                    portrait_action_dock_rect: None,
                    portrait_three_col: false,
                    portrait_full_bleed: false,
                },
                docked_player_rect: player_rect,
                pip_player_rect: player_rect,
            }
        }
        BiliVideoAspectClass::SquareOr4x3 | BiliVideoAspectClass::Widescreen => {
            let pad_x = if win_rect.w >= 1440.0 { 28.0 } else { 18.0 };
            let col_gap = if win_rect.w >= 1440.0 { 22.0 } else { 18.0 };
            let container_w = (win_rect.w - pad_x * 2.0).max(320.0).min(1600.0);
            let two_cols = container_w >= 860.0;
            let is_square_4x3 = aspect_class == BiliVideoAspectClass::SquareOr4x3;

            let (avail_left_w, right_w_opt, max_player_h) = if two_cols {
                let right_w = (container_w * if is_square_4x3 { 0.285 } else { 0.275 })
                    .clamp(300.0, 410.0);
                let lw = (container_w - col_gap - right_w)
                    .max(if is_square_4x3 { 460.0 } else { 480.0 });
                let mph = if is_square_4x3 {
                    (body_h * 0.78).clamp(280.0, 760.0)
                } else {
                    (body_h * 0.68).clamp(240.0, 720.0)
                };
                (lw, Some(right_w), mph)
            } else {
                let mph = if is_square_4x3 {
                    (body_h * 0.52).max(220.0)
                } else {
                    (body_h * 0.44).max(200.0)
                };
                (container_w, None, mph)
            };

            let nat_ratio = if is_square_4x3 {
                if video_w > 0 && video_h > 0 {
                    (video_w as f32 / video_h as f32).clamp(0.85, 1.42)
                } else {
                    4.0 / 3.0
                }
            } else if video_w > 0 && video_h > 0 {
                (video_w as f32 / video_h as f32).clamp(1.42, 2.40)
            } else {
                16.0 / 9.0
            };

            let min_ph = if is_square_4x3 { 220.0 } else { 180.0 };
            let ideal_h = avail_left_w / nat_ratio;
            let (base_player_w, base_player_h) = if ideal_h <= max_player_h {
                (avail_left_w.round(), ideal_h.round().max(min_ph))
            } else {
                let ph = max_player_h.round().max(min_ph);
                ((ph * nat_ratio).round().clamp(220.0, avail_left_w), ph)
            };

            let left_col_w = if two_cols {
                base_player_w.max(540.0).min(avail_left_w)
            } else {
                container_w
            };
            let total_w = match right_w_opt {
                Some(rw) => left_col_w + col_gap + rw,
                None => left_col_w,
            };
            let origin_x = win_rect.x + ((win_rect.w - total_w) * 0.5).max(pad_x);
            let player_x = origin_x + ((left_col_w - base_player_w) * 0.5).floor();
            let docked_player_rect = RectF::new(player_x, body_y + 10.0, base_player_w, base_player_h);

            // Exact natural-ratio Floating PiP pinned to top-right of left column, strictly clear
            // of right_scroll_rect (30..34 DIP clearance) and zero black bars.
            let max_pip_w = (left_col_w * 0.38)
                .clamp(200.0, 384.0)
                .min((left_col_w - 24.0).max(160.0));
            let max_pip_h = (body_h * 0.28)
                .clamp(144.0, 224.0)
                .min(base_player_h * 0.56);
            let (pip_w, pip_h) = if max_pip_w / nat_ratio <= max_pip_h {
                let ph = (max_pip_w / nat_ratio).round().max(110.0);
                ((ph * nat_ratio).round().min(max_pip_w), ph)
            } else {
                let ph = max_pip_h.round().max(110.0);
                ((ph * nat_ratio).round().min(max_pip_w), ph)
            };
            let pip_x = origin_x + left_col_w - pip_w - 12.0;
            let pip_y = body_y + 12.0;
            let pip_player_rect = RectF::new(pip_x, pip_y, pip_w, pip_h);

            let player_rect = if shrink <= 0.001 {
                docked_player_rect
            } else if shrink >= 0.999 {
                pip_player_rect
            } else {
                RectF::new(
                    docked_player_rect.x + (pip_player_rect.x - docked_player_rect.x) * shrink,
                    docked_player_rect.y + (pip_player_rect.y - docked_player_rect.y) * shrink,
                    docked_player_rect.w + (pip_player_rect.w - docked_player_rect.w) * shrink,
                    docked_player_rect.h + (pip_player_rect.h - docked_player_rect.h) * shrink,
                )
            };

            let left_scroll_rect = RectF::new(
                origin_x - 4.0,
                body_y + 10.0,
                left_col_w + 8.0,
                (win_rect.bottom() - (body_y + 10.0)).max(120.0),
            );
            let right_scroll_rect = right_w_opt.map(|right_w| {
                RectF::new(
                    origin_x + left_col_w + col_gap - 4.0,
                    body_y + 10.0,
                    right_w + 8.0,
                    (win_rect.bottom() - (body_y + 10.0)).max(120.0),
                )
            });

            BiliVideoLayoutDetail {
                layout: BiliVideoWindowLayout {
                    aspect_class,
                    player_rect,
                    base_player_h,
                    left_scroll_rect,
                    right_scroll_rect,
                    portrait_action_dock_rect: None,
                    portrait_three_col: false,
                    portrait_full_bleed: false,
                },
                docked_player_rect,
                pip_player_rect,
            }
        }
    }
}

/// Computes balanced windowed layout geometry across all three Bilibili aspect-ratio modes:
/// - `Widescreen` (`16:9` / `16:10`): exact-ratio left video + full-height scroll + floating PiP (`shrink_t == 1.0`).
/// - `SquareOr4x3` (`1:1` / `4:3`): exact-ratio edge-to-edge left video + floating PiP (`shrink_t == 1.0`).
/// - `Portrait` (`9:16` / `3:4`): uncapped 3-column desktop stage with dedicated 50px exterior action dock.
pub fn compute_bili_video_layout_for_aspect(
    win_rect: RectF,
    top_h: f32,
    aspect_class: BiliVideoAspectClass,
    video_w: u32,
    video_h: u32,
    shrink_t: f32,
) -> BiliVideoWindowLayout {
    compute_bili_video_layout_detail(win_rect, top_h, aspect_class, video_w, video_h, shrink_t)
        .layout
}

/// Computes balanced, horizontally centered two-column geometry for the windowed Bilibili
/// video detail page so maximizing to ultrawide/1080p/1440p never stretches the right column.
/// Returns `(player_rect, left_scroll_rect, right_scroll_rect_opt)`.
pub fn compute_bili_video_two_column_layout(
    win_rect: RectF,
    top_h: f32,
) -> (RectF, RectF, Option<RectF>) {
    let lay = compute_bili_video_layout_for_aspect(
        win_rect,
        top_h,
        BiliVideoAspectClass::Widescreen,
        16,
        9,
        0.0,
    );
    (lay.player_rect, lay.left_scroll_rect, lay.right_scroll_rect)
}

fn normalize_video_launch_cover_rect(rect: RectF) -> RectF {
    if rect.h > rect.w * 0.68 {
        RectF::new(rect.x, rect.y, rect.w, (rect.w * 9.0 / 16.0).round().max(24.0))
    } else if rect.w > rect.h * 2.2 {
        RectF::new(rect.x, rect.y, (rect.w * 0.38).clamp(136.0, 204.0), rect.h)
    } else {
        rect
    }
}

/// Evaluates auto-hiding HUD opacity target for the Bilibili Video Stage (`0.0` or `1.0`).
pub fn eval_bili_video_hud_target(
    win_h: f32,
    mouse_pos: (f32, f32),
    idle_sec: f32,
    is_playing: bool,
    force_visible: bool,
    reduce_motion: bool,
) -> f32 {
    let in_win = mouse_pos.0 >= 0.0 && mouse_pos.1 >= 0.0;
    let near_chrome =
        in_win && (mouse_pos.1 < 92.0 || mouse_pos.1 > (win_h - 136.0).max(0.0));
    eval_bili_video_player_hud_target(
        in_win,
        near_chrome,
        idle_sec,
        idle_sec,
        is_playing,
        force_visible,
        reduce_motion,
    )
}

/// Chevron that points down, and up once `open_t` reaches 1.
fn draw_fold_chevron(r: &D2DRenderer, cx: f32, cy: f32, open_t: f32, color: Color) {
    let dy = 1.8 * (1.0 - 2.0 * open_t.clamp(0.0, 1.0));
    r.draw_line(cx - 3.4, cy - dy, cx, cy + dy, color, 1.4);
    r.draw_line(cx, cy + dy, cx + 3.4, cy - dy, color, 1.4);
}

/// Swell of an icon that has just been switched on: 0 at both ends of `t`, 1 in the middle.
fn pop_scale(t: f32) -> f32 {
    (t * std::f32::consts::PI).sin().max(0.0)
}

/// Width of the video's info, and its look, for heights measured with it.
fn meta_width_key(w: f32, compact: bool) -> u32 {
    ((w * 2.0).round().max(2.0) as u32) << 1 | u32::from(compact)
}

/// Room for the follow button in either state, so it does not change size when pressed.
fn follow_button_width(r: &mut D2DRenderer, size: f32) -> f32 {
    let mut w = |label: &str| r.measure_single_line_text_width(&ui_label(label), size, 600);
    w("+ 关注").max(w("已关注")).ceil() + 24.0
}

const COMMENT_SIZE: f32 = 13.0;
/// Comments below the video; the rest are in the comments window.
const COMMENTS_SHOWN: usize = 500;
/// Lines of a long comment before it is opened.
const COMMENT_LINES: usize = 6;

/// Sizes of the player's control bar.
struct HudMetrics {
    pad: f32,
    gap: f32,
    btn: f32,
    play: f32,
    icon_inset: f32,
    pill_h: f32,
    text: f32,
}

impl HudMetrics {
    const WINDOW: Self =
        Self { pad: 12.0, gap: 6.0, btn: 26.0, play: 28.0, icon_inset: 6.0, pill_h: 24.0, text: 11.0 };
    /// For a player narrower than 480, such as an upright one.
    const COMPACT: Self =
        Self { pad: 8.0, gap: 5.0, btn: 24.0, play: 26.0, icon_inset: 5.5, pill_h: 24.0, text: 10.6 };
    const FULLSCREEN: Self =
        Self { pad: 18.0, gap: 8.0, btn: 28.0, play: 32.0, icon_inset: 6.5, pill_h: 26.0, text: 11.4 };
}

#[inline]
fn bili_page_canvas(is_light: bool) -> Color {
    if is_light {
        Color::rgb(246, 247, 249)
    } else {
        Color::rgb(17, 18, 22)
    }
}

impl AppUi {
    /// Returns `true` when the currently playing track originates from Bilibili.
    pub fn is_playing_bilibili_track(&self) -> bool {
        if self.smtc.title.trim().is_empty() {
            return false;
        }
        if self.effective_playing_backend() == PlaybackBackend::Bilibili {
            return true;
        }
        self.smtc
            .adam_id
            .as_deref()
            .is_some_and(|id| id.trim().starts_with("bili:"))
    }

    /// Returns `true` when the OS cursor should hide in fullscreen video playback.
    pub fn should_hide_video_cursor(&self) -> bool {
        self.bili_video_stage.open
            && self.is_window_fullscreen
            && self.smtc.status == "Playing"
            && !self.playback_loading
            && self.bili_video_stage.hud_alpha <= 0.02
            && self.bili_video_stage.active_popover.is_none()
            && !self.comments_modal.open
    }

    pub(in crate::app_ui) fn open_bili_video_stage(&mut self) {
        if !self.is_playing_bilibili_track() {
            self.set_banner("当前播放的不是 B 站稿件，无法打开视频画面".to_string(), true);
            return;
        }
        self.context_menu = None;
        self.show_queue_popover = false;
        self.show_more_popover = false;
        if self.minimal_mode {
            self.set_minimal_mode(false);
        }
        if !self.bili_video_stage.open {
            self.bili_video_stage.open_t = if self.settings.reduce_motion { 1.0 } else { 0.0 };
        }
        let now = Instant::now();
        self.bili_video_stage.open = true;
        native_player::set_bili_video_stage_open(true);
        self.sync_bili_danmaku_blocklist_cache();
        self.bili_video_stage.hud_alpha = 1.0;
        self.bili_video_stage.active_popover = None;
        self.bili_video_stage.popover_open_t = 0.0;
        self.bili_video_stage.popover_rect = RectF::default();
        self.bili_video_stage.last_player_activity_at = now;
        self.bili_video_stage.pointer_in_player = true;
        self.bili_video_stage.pointer_left_player_at = None;
        self.bili_video_stage.last_switch_seq = self.bili_video_engine.switch_completed_seq();
        self.bili_video_stage.switch_transition_t = 0.0;
        self.bili_video_stage.switch_toast = None;
        self.bili_video_stage.danmaku_config = self
            .settings
            .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
        self.bili_video_stage.dm_clock_sec = self.smtc.position_sec.max(0.0);
        if self.settings.playback_volume > 0.01 {
            self.bili_video_stage.last_nonzero_volume = self.settings.playback_volume;
        }
        self.bili_video_stage.pending_release_tex = false;
        self.last_mouse_move_at = now;

        let track_id = self.smtc.adam_id.clone().unwrap_or_default();
        if !track_id.is_empty() && track_id != self.bili_video_stage.active_track_id {
            self.dispatch_bili_video_and_danmaku(track_id);
        } else if matches!(
            self.bili_video_engine.status(),
            BiliVideoStatus::Idle | BiliVideoStatus::Unavailable(_)
        ) && !track_id.is_empty()
        {
            self.dispatch_bili_video_and_danmaku(track_id);
        } else if native_player::is_bili_video_hold_audio() {
            if !self.bili_video_stage.is_launch_anim_active()
                && self.bili_video_engine.has_frame()
            {
                self.bili_video_stage.awaiting_startup_video_ready = true;
                self.bili_video_stage.awaiting_startup_started_at = Some(Instant::now());
                self.bili_video_stage.startup_resume_playing = !self.paused_by_user;
                self.bili_video_stage.startup_hold_audio_paused = true;
                self.sync_bili_video_stage_track_and_clock(false);
            } else {
                self.arm_bili_video_startup_wait();
            }
        }
    }

    pub(in crate::app_ui) fn open_bili_video_stage_from(
        &mut self,
        origin_rect: Option<RectF>,
        artwork_url: Option<String>,
    ) {
        let was_open = self.bili_video_stage.open;
        // Set launch zoom state BEFORE opening/dispatching/arming startup wait so
        // `is_launch_anim_active()` is already `true` inside `arm_bili_video_startup_wait`.
        if !self.settings.reduce_motion {
            if let Some(raw_r) = origin_rect.filter(|rc| rc.w > 20.0 && rc.h > 20.0) {
                self.bili_video_stage.launch_from_rect =
                    Some(normalize_video_launch_cover_rect(raw_r));
                self.bili_video_stage.launch_artwork_url = artwork_url;
                self.bili_video_stage.launch_started_at = Some(Instant::now());
                self.bili_video_stage.launch_duration_sec = 0.34;
            } else {
                self.bili_video_stage.launch_from_rect = None;
                self.bili_video_stage.launch_artwork_url = None;
                self.bili_video_stage.launch_started_at = None;
            }
        } else {
            self.bili_video_stage.launch_from_rect = None;
            self.bili_video_stage.launch_artwork_url = None;
            self.bili_video_stage.launch_started_at = None;
        }
        self.open_bili_video_stage();
        if !self.bili_video_stage.open {
            self.bili_video_stage.launch_from_rect = None;
            self.bili_video_stage.launch_artwork_url = None;
            self.bili_video_stage.launch_started_at = None;
        } else if (self.bili_video_stage.is_launch_anim_active()
            || native_player::is_bili_video_hold_audio())
            && !self.bili_video_stage.awaiting_startup_video_ready
        {
            if !self.bili_video_stage.is_launch_anim_active()
                && self.bili_video_engine.has_frame()
            {
                self.bili_video_stage.awaiting_startup_video_ready = true;
                self.bili_video_stage.awaiting_startup_started_at = Some(Instant::now());
                self.bili_video_stage.startup_resume_playing = !self.paused_by_user;
                self.bili_video_stage.startup_hold_audio_paused = true;
                self.sync_bili_video_stage_track_and_clock(false);
            } else {
                self.arm_bili_video_startup_wait();
            }
        }
        if self.bili_video_stage.open && !was_open && !self.bili_video_stage.is_launch_anim_active() {
            self.fade_from_last_frame();
        }
    }

    /// Fades from what is on screen now to the next frame, for a page that opens or closes at once.
    fn fade_from_last_frame(&mut self) {
        if !self.settings.reduce_motion {
            self.theme_crossfade_pending_capture = true;
            self.theme_crossfade_t = 1.0;
        }
    }

    pub(in crate::app_ui) fn close_bili_video_stage(&mut self) {
        self.close_bili_video_stage_ex(true);
    }

    pub(in crate::app_ui) fn close_bili_video_stage_ex(&mut self, stop_audio_in_video_mode: bool) {
        if !self.bili_video_stage.open {
            return;
        }
        let should_stop_audio =
            stop_audio_in_video_mode && self.is_bili_video_mode() && self.is_playing_bilibili_track();
        self.bili_video_stage.open = false;
        native_player::set_bili_video_stage_open(false);
        native_player::set_bili_video_startup_hold(false);
        self.bili_video_stage.danmaku_focused = false;
        self.bili_video_stage.danmaku_input_rect = RectF::default();
        self.bili_video_stage.dm_block_focused = false;
        self.bili_video_stage.dm_block_input_rect = RectF::default();
        self.bili_video_stage.confirm = None;
        self.bili_video_stage.active_popover = None;
        self.bili_video_stage.volume_popover_opened_by_hover = false;
        self.bili_video_stage.popover_open_t = 0.0;
        self.bili_video_stage.popover_rect = RectF::default();
        self.bili_video_stage.volume_bar_rect = RectF::default();
        self.bili_video_stage.volume_btn_rect = RectF::default();
        self.bili_video_stage.player_rect = RectF::default();
        self.bili_video_stage.anim_player_rect = RectF::default();
        self.bili_video_stage.anim_player_vel = [0.0; 4];
        self.bili_video_stage.target_player_rect = RectF::default();
        self.bili_video_stage.anim_player_seeded = false;
        self.bili_video_stage.last_known_video_dims = None;
        self.bili_video_stage.pip_active = false;
        self.bili_video_stage.pip_visual_t = 0.0;
        self.bili_video_stage.pip_morph_t = 0.0;
        self.bili_video_stage.pip_morph_vel = 0.0;
        self.bili_video_stage.pip_info_rect = RectF::default();
        self.bili_video_stage.pip_info_scroll_y = 0.0;
        self.bili_video_stage.pip_info_scroll_target_y = 0.0;
        self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
        self.bili_video_stage.pip_info_max_scroll_y = 0.0;
        self.bili_video_stage.left_scroll_hold_sec = 0.0;
        self.bili_video_stage.right_scroll_hold_sec = 0.0;
        self.bili_video_stage.left_scroll_active_t = 0.0;
        self.bili_video_stage.right_scroll_active_t = 0.0;
        self.bili_video_stage.left_scroll_active_target = 0.0;
        self.bili_video_stage.right_scroll_active_target = 0.0;
        self.bili_video_stage.right_margin_flash_t = 0.0;
        self.bili_video_stage.aspect_rect_anim_active = false;
        self.bili_video_stage.layout_mode_transition_t = 1.0;
        self.bili_video_stage.last_hover_hit_idx = None;
        self.bili_video_stage.cached_comments.clear();
        self.bili_video_stage.comments_layout_key = BiliCommentsCacheKey::default();
        self.bili_video_stage.comments_page = 1;
        self.bili_video_stage.comments_next_offset = None;
        self.bili_video_stage.comments_resolved_oid = None;
        self.bili_video_stage.comments_has_more = false;
        self.bili_video_stage.comments_loading_more = false;
        self.bili_video_stage.comments_more_error = None;
        self.bili_video_stage.sponsor_segments.clear();
        self.bili_video_stage.sponsor_skipped_uuids.clear();
        self.bili_video_stage.sponsor_undo_toast = None;
        self.bili_video_stage.sponsor_prompt_seg = None;
        self.bili_video_stage.pointer_in_player = false;
        self.bili_video_stage.pointer_left_player_at = None;
        self.bili_video_stage.switch_transition_t = 0.0;
        self.bili_video_stage.switch_toast = None;
        self.bili_video_stage.launch_from_rect = None;
        self.bili_video_stage.launch_artwork_url = None;
        self.bili_video_stage.launch_started_at = None;
        self.bili_video_stage.resolve_epoch = self.bili_video_stage.resolve_epoch.wrapping_add(1);
        self.bili_video_stage.comments_epoch = self.bili_video_stage.comments_epoch.wrapping_add(1);
        self.bili_video_stage.active_track_id.clear();
        self.bili_video_stage.presented_frame_session_id = 0;
        self.clear_bili_video_seek_wait();
        self.clear_bili_video_startup_wait();
        self.release_bili_speed_boost();
        self.bili_video_stage.shortcut_osd = None;
        self.bili_video_stage.popover_shown = None;
        self.bili_video_stage.confirm_shown = None;
        self.bili_video_stage.comment_scroll_shrink_t = 0.0;
        self.fade_from_last_frame();
        self.bili_video_stage.portrait_swipe_offset_y = 0.0;
        self.bili_video_stage.portrait_swipe_vel_y = 0.0;
        self.bili_video_stage.portrait_last_wheel_switch_at = None;
        self.bili_video_stage.portrait_history_stack.clear();
        self.bili_video_stage.pending_release_tex = true;
        self.bili_video_engine.set_startup_hold(false);
        self.bili_video_engine.cancel_portrait_preload(true);
        self.bili_video_engine.stop();
        if should_stop_audio {
            self.smtc.status = "Stopped".to_string();
            self.playback_loading = false;
            self.playback_loading_started = None;
            self.optimistic_pause_until =
                Some(Instant::now() + std::time::Duration::from_millis(1200));
            if self.wake_hwnd != 0 {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    if let Ok(Ok(st)) =
                        tokio::task::spawn_blocking(|| native_player::control("stop", None)).await
                    {
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
        }
        self.sync_fullscreen_eligibility();
    }

    pub(in crate::app_ui) fn toggle_bili_video_stage(&mut self) {
        if self.bili_video_stage.open {
            self.close_bili_video_stage_ex(true);
        } else {
            self.open_bili_video_stage();
        }
    }

    pub(in crate::app_ui) fn switch_bili_video_quality_seamless(&mut self) {
        if !self.bili_video_stage.open {
            return;
        }
        let track_id = self.smtc.adam_id.clone().unwrap_or_default();
        if track_id.is_empty() {
            return;
        }
        if self.wake_hwnd == 0 {
            self.bili_video_stage.switch_transition_t =
                if self.settings.reduce_motion { 0.0 } else { 1.0 };
            self.bili_video_stage.switch_toast = Some((
                format!(
                    "已切换至 {}P · {}",
                    self.settings.bili_video_max_height.max(360),
                    self.settings.bili_video_codec_pref.label()
                ),
                Instant::now(),
            ));
            return;
        }
        let epoch = self.bili_video_stage.resolve_epoch;
        let cookie = non_empty_opt(&self.settings.bili_cookie);
        let cdn_pref = self.settings.bili_cdn_pref;
        let max_height = self.settings.bili_video_max_height;
        let codec_pref = self.settings.bili_video_codec_pref;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let meta_res = bilibili_api::resolve_video_and_danmaku_meta_with_opts(
                &track_id,
                None,
                cookie.as_deref(),
                cdn_pref,
                max_height,
                codec_pref,
            )
            .await;
            let _ = tx.send(AsyncMsg::BiliVideoMetaLoaded {
                epoch,
                track_id,
                seamless: true,
                res: meta_res,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn retry_bili_video_stage(&mut self) {
        if !self.bili_video_stage.open {
            return;
        }
        let track_id = self.smtc.adam_id.clone().unwrap_or_default();
        if !track_id.is_empty() {
            self.dispatch_bili_video_and_danmaku(track_id);
        }
    }

    pub(in crate::app_ui) fn dispatch_bili_video_comments(
        &mut self,
        track_id: String,
        sort: CommentSortTab,
    ) {
        self.bili_video_stage.comments_epoch = self.bili_video_stage.comments_epoch.wrapping_add(1);
        let c_epoch = self.bili_video_stage.comments_epoch;
        self.bili_video_stage.comments_sort = sort;
        self.bili_video_stage.comments_page = 1;
        self.bili_video_stage.comments_next_offset = None;
        self.bili_video_stage.comments_resolved_oid = None;
        self.bili_video_stage.comments_has_more = false;
        self.bili_video_stage.comments_loading_more = false;
        self.bili_video_stage.comments_more_error = None;
        if self.wake_hwnd == 0 {
            self.bili_video_stage.comments_loading = false;
            return;
        }
        self.bili_video_stage.comments_loading = true;
        self.bili_video_stage.comments_error = None;
        let query = CommentTrackQuery::from_now_playing(
            &self.smtc.title,
            &self.smtc.artist,
            self.smtc.duration_sec,
            Some(&track_id),
            PlaybackBackend::Bilibili,
        );
        let cookie = non_empty_opt(&self.settings.bili_cookie);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let res = crate::comments::fetch_comments_page(CommentsFetchRequest {
                query,
                platform: CommentPlatform::Bili,
                tab: sort,
                page: 1,
                resolved_song_id: None,
                want_other_total: true,
                ncm_cookie: None,
                bili_cookie: cookie,
                bili_cursor_offset: None,
            })
            .await;
            let _ = tx.send(AsyncMsg::BiliVideoCommentsLoaded {
                epoch: c_epoch,
                sort,
                append: false,
                res,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn dispatch_bili_video_comments_more(&mut self) {
        if !self.bili_video_stage.open
            || self.wake_hwnd == 0
            || self.bili_video_stage.comments_loading
            || self.bili_video_stage.comments_loading_more
            || !self.bili_video_stage.comments_has_more
            || self.bili_video_stage.comments.len() >= 500
        {
            return;
        }
        let c_epoch = self.bili_video_stage.comments_epoch;
        let sort = self.bili_video_stage.comments_sort;
        let next_page = self.bili_video_stage.comments_page.saturating_add(1).max(2);
        let cursor_offset = self.bili_video_stage.comments_next_offset.clone();
        let resolved_song_id = self.bili_video_stage.comments_resolved_oid.clone();
        let track_id = self.bili_video_stage.active_track_id.clone();
        self.bili_video_stage.comments_loading_more = true;
        self.bili_video_stage.comments_more_error = None;
        let query = CommentTrackQuery::from_now_playing(
            &self.smtc.title,
            &self.smtc.artist,
            self.smtc.duration_sec,
            Some(&track_id),
            PlaybackBackend::Bilibili,
        );
        let cookie = non_empty_opt(&self.settings.bili_cookie);
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let res = crate::comments::fetch_comments_page(CommentsFetchRequest {
                query,
                platform: CommentPlatform::Bili,
                tab: sort,
                page: next_page,
                resolved_song_id,
                want_other_total: false,
                ncm_cookie: None,
                bili_cookie: cookie,
                bili_cursor_offset: cursor_offset,
            })
            .await;
            let _ = tx.send(AsyncMsg::BiliVideoCommentsLoaded {
                epoch: c_epoch,
                sort,
                append: true,
                res,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn sync_bili_danmaku_blocklist_cache(&mut self) {
        self.bili_video_stage.danmaku_cache.set_blocklist_rules(
            self.settings.bili_danmaku_blocklist_enabled,
            &self.settings.bili_danmaku_blocklist,
        );
    }

    pub(in crate::app_ui) fn dispatch_bili_cloud_dm_filters_sync(&mut self) {
        if self.bili_video_stage.dm_cloud_sync_busy {
            return;
        }
        if self.settings.bili_cookie.trim().is_empty() {
            self.set_banner("请先登录 B 站".to_string(), true);
            return;
        }
        if self.wake_hwnd == 0 {
            return;
        }
        self.bili_video_stage.dm_cloud_sync_busy = true;
        let cookie = self.settings.bili_cookie.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let res = crate::bilibili_api::fetch_bili_cloud_dm_filters(&cookie).await;
            let _ = tx.send(AsyncMsg::BiliCloudDanmakuFiltersLoaded(res));
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn add_bili_danmaku_block_rule_from_input(&mut self) {
        let raw = self.bili_video_stage.dm_block_input.clone();
        match crate::bili_danmaku::validate_blocklist_rule(&raw) {
            Ok(clean) => {
                if !self.settings.bili_danmaku_blocklist.iter().any(|r| r == &clean) {
                    self.settings.bili_danmaku_blocklist.push(clean);
                    self.settings.bili_danmaku_blocklist_enabled = true;
                    self.save_settings();
                    self.sync_bili_danmaku_blocklist_cache();
                }
                self.bili_video_stage.dm_block_input.clear();
            }
            Err(err) => {
                self.set_banner(err, true);
            }
        }
    }

    pub(in crate::app_ui) fn undo_bili_sponsor_skip(&mut self) {
        if let Some(toast) = self.bili_video_stage.sponsor_undo_toast.take() {
            self.bili_video_stage.sponsor_skipped_uuids.insert(toast.uuid);
            self.bili_video_stage.sponsor_prompt_seg = None;
            let resume = self.smtc.status == "Playing" || !self.paused_by_user;
            self.on_bili_video_seek_commit(toast.from_sec.max(0.0), Some(resume));
        }
    }

    pub(in crate::app_ui) fn accept_bili_sponsor_skip(&mut self) {
        if let Some(seg) = self.bili_video_stage.sponsor_prompt_seg.take() {
            let from_sec = self.smtc.position_sec.max(0.0);
            self.bili_video_stage
                .sponsor_skipped_uuids
                .insert(seg.uuid.clone());
            self.bili_video_stage.sponsor_undo_toast = Some(BiliSponsorSkipToast {
                uuid: seg.uuid,
                category: seg.category,
                from_sec,
                to_sec: seg.end_sec,
                created_at: Instant::now(),
            });
            let resume = self.smtc.status == "Playing" || !self.paused_by_user;
            self.on_bili_video_seek_commit(seg.end_sec, Some(resume));
        }
    }

    pub(in crate::app_ui) fn dispatch_bili_video_and_danmaku(&mut self, track_id: String) {
        let same_track = !track_id.is_empty() && track_id == self.bili_video_stage.active_track_id;
        self.bili_video_stage.resolve_epoch = self.bili_video_stage.resolve_epoch.wrapping_add(1);
        let epoch = self.bili_video_stage.resolve_epoch;
        self.bili_video_stage.active_track_id = track_id.clone();
        self.bili_video_stage.presented_frame_session_id = 0;
        if !same_track {
            self.bili_video_stage.danmaku_items.clear();
            self.bili_video_stage.danmaku_cache.clear();
            self.bili_video_stage.danmaku_rev =
                self.bili_video_stage.danmaku_rev.wrapping_add(1);
            self.bili_video_stage.dm_clock_sec = self.smtc.position_sec.max(0.0);
            self.bili_video_stage.danmaku_error = None;
            self.bili_video_stage.danmaku_loading = true;
            self.bili_video_stage.available_heights.clear();
            self.bili_video_stage.is_favored = false;
            self.bili_video_stage.fav_busy = false;
            self.bili_video_stage.page_info = None;
            self.bili_video_stage.page_info_loading = true;
            self.bili_video_stage.page_info_error = None;
            self.bili_video_stage.desc_expanded = false;
            self.bili_video_stage.collection_expanded = false;
            self.bili_video_stage.parts_expanded = false;
            self.bili_video_stage.liked = false;
            self.bili_video_stage.disliked = false;
            self.bili_video_stage.like_busy = false;
            self.bili_video_stage.coined = None;
            self.bili_video_stage.coin_busy = false;
            self.bili_video_stage.confirm = None;
            self.bili_video_stage.followed_up = false;
            self.bili_video_stage.follow_busy = false;
            self.bili_video_stage.comments.clear();
            self.bili_video_stage.expanded_comments.clear();
            self.bili_video_stage.comments_total = None;
            self.bili_video_stage.comments_error = None;
            self.bili_video_stage.comments_page = 1;
            self.bili_video_stage.comments_next_offset = None;
            self.bili_video_stage.comments_resolved_oid = None;
            self.bili_video_stage.comments_has_more = false;
            self.bili_video_stage.comments_loading_more = false;
            self.bili_video_stage.comments_more_error = None;
            self.bili_video_stage.cached_comments.clear();
            self.bili_video_stage.comments_layout_key = BiliCommentsCacheKey::default();
            self.bili_video_stage.danmaku_focused = false;
            self.bili_video_stage.dm_block_focused = false;
            self.bili_video_stage.dm_block_input_rect = RectF::default();
            self.bili_video_stage.sponsor_segments.clear();
            self.bili_video_stage.sponsor_skipped_uuids.clear();
            self.bili_video_stage.sponsor_undo_toast = None;
            self.bili_video_stage.sponsor_prompt_seg = None;
            self.bili_video_stage.active_popover = None;
            self.bili_video_stage.volume_popover_opened_by_hover = false;
            self.bili_video_stage.popover_open_t = 0.0;
            self.bili_video_stage.popover_rect = RectF::default();
            self.bili_video_stage.left_scroll_y = 0.0;
            self.bili_video_stage.left_scroll_target_y = 0.0;
            self.bili_video_stage.left_scroll_vel_y = 0.0;
            self.bili_video_stage.right_scroll_y = 0.0;
            self.bili_video_stage.right_scroll_target_y = 0.0;
            self.bili_video_stage.right_scroll_vel_y = 0.0;
            self.bili_video_stage.pip_info_rect = RectF::default();
            self.bili_video_stage.pip_info_scroll_y = 0.0;
            self.bili_video_stage.pip_info_scroll_target_y = 0.0;
            self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
            self.bili_video_stage.pip_info_max_scroll_y = 0.0;
            self.bili_video_stage.left_scroll_hold_sec = 0.0;
            self.bili_video_stage.right_scroll_hold_sec = 0.0;
            self.bili_video_stage.right_margin_flash_t = 0.0;
            self.bili_video_stage.pip_active = false;
            self.bili_video_stage.pip_visual_t = 0.0;
            self.bili_video_stage.pip_morph_t = 0.0;
            self.bili_video_stage.pip_morph_vel = 0.0;
            self.bili_video_stage.comment_scroll_shrink_t = 0.0;
            self.bili_video_stage.last_hover_hit_idx = None;
            self.release_bili_speed_boost();
        }
        self.sync_bili_danmaku_blocklist_cache();

        let mut parsed_cid_opt = None;
        if let Ok((bvid, cid_opt)) = bilibili_api::parse_bili_track_id_bvid_cid(&track_id) {
            self.bili_video_stage.active_bvid = bvid;
            self.bili_video_stage.active_cid = cid_opt.unwrap_or(0);
            parsed_cid_opt = cid_opt.filter(|&c| c > 0);
        }

        // Offscreen / unit-test instances never touch the network.
        if self.wake_hwnd == 0 {
            self.bili_video_stage.danmaku_loading = false;
            self.bili_video_stage.page_info_loading = false;
            self.bili_video_stage.comments_loading = false;
            return;
        }

        // Clear any stale frame from the previous video BEFORE arming startup A/V wait so
        // `arm_bili_video_startup_wait` never mistakes the old video's frame for frame 0!
        self.bili_video_engine.set_decode_preferences(
            self.settings.bili_video_hw_accel,
            self.settings.bili_video_codec_pref,
            self.settings.bili_video_max_height,
        );
        self.bili_video_engine.mark_resolving();
        self.arm_bili_video_startup_wait();
        let cookie = non_empty_opt(&self.settings.bili_cookie);
        let cookie_str = cookie.as_deref().unwrap_or("");
        let cdn_pref = self.settings.bili_cdn_pref;
        let max_height = self.settings.bili_video_max_height;
        let codec_pref = self.settings.bili_video_codec_pref;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        let launch_blocking = self.bili_video_stage.is_launch_anim_active();
        let start_playing = self.smtc.status == "Playing"
            && !self.playback_loading
            && !launch_blocking
            && !self.bili_video_stage.awaiting_startup_video_ready;

        // Task A: Try Portrait RAM-seeded preload first; fall back to HTTP PlayURL resolve on miss.
        if let Some(meta) = self.bili_video_engine.try_start_preloaded_stream(
            &self.rt,
            &track_id,
            max_height,
            codec_pref,
            cdn_pref,
            cookie_str,
            self.smtc.position_sec,
            start_playing,
        ) {
            self.bili_video_stage.active_bvid = meta.bvid.clone();
            self.bili_video_stage.active_cid = meta.cid;
            self.bili_video_stage.available_heights = meta.available_heights.clone();
            if meta.width > 0 && meta.height > 0 {
                self.bili_video_stage.last_known_video_dims = Some((meta.width, meta.height));
            }
            if parsed_cid_opt.is_none() && meta.cid > 0 {
                parsed_cid_opt = Some(meta.cid);
            }
            if let Some(ck_fav) = cookie.clone() {
                let tx_f = tx.clone();
                let bv_f = meta.bvid.clone();
                self.rt.spawn(async move {
                    if let Ok(folders) = bilibili_api::check_video_fav_folders(&bv_f, &ck_fav).await
                    {
                        let _ = tx_f.send(AsyncMsg::BiliVideoFavStatusLoaded {
                            bvid: bv_f,
                            favored: folders.iter().any(|f| f.contains_video),
                        });
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
        } else {
            let tx_a = tx.clone();
            let ck_a = cookie.clone();
            let track_a = track_id.clone();
            let had_initial_cid = parsed_cid_opt.is_some();
            self.rt.spawn(async move {
                let meta_res = bilibili_api::resolve_video_and_danmaku_meta_with_opts(
                    &track_a,
                    None,
                    ck_a.as_deref(),
                    cdn_pref,
                    max_height,
                    codec_pref,
                )
                .await;
                let cid_for_dm = meta_res.as_ref().ok().map(|m| m.cid).filter(|&c| c > 0);
                let bvid_for_fav = meta_res.as_ref().ok().map(|m| m.bvid.clone());
                let _ = tx_a.send(AsyncMsg::BiliVideoMetaLoaded {
                    epoch,
                    track_id: track_a,
                    seamless: false,
                    res: meta_res,
                });
                Self::post_ui_wake(hwnd);

                if let (Some(bv), Some(ck)) = (bvid_for_fav, ck_a.as_deref()) {
                    if let Ok(folders) = bilibili_api::check_video_fav_folders(&bv, ck).await {
                        let _ = tx_a.send(AsyncMsg::BiliVideoFavStatusLoaded {
                            bvid: bv,
                            favored: folders.iter().any(|f| f.contains_video),
                        });
                        Self::post_ui_wake(hwnd);
                    }
                }

                if !had_initial_cid {
                    if let Some(cid) = cid_for_dm {
                        let dm_res =
                            crate::bili_danmaku::fetch_danmaku_for_cid(cid, ck_a.as_deref()).await;
                        let _ = tx_a.send(AsyncMsg::BiliDanmakuLoaded {
                            epoch,
                            cid,
                            res: dm_res,
                        });
                        Self::post_ui_wake(hwnd);
                    }
                }
            });
        }

        // Task B: Parallel Danmaku fetch when cid was already present in track_id.
        if let Some(cid) = parsed_cid_opt {
            let tx_b = tx.clone();
            let ck_b = cookie.clone();
            self.rt.spawn(async move {
                let dm_res =
                    crate::bili_danmaku::fetch_danmaku_for_cid(cid, ck_b.as_deref()).await;
                let _ = tx_b.send(AsyncMsg::BiliDanmakuLoaded {
                    epoch,
                    cid,
                    res: dm_res,
                });
                Self::post_ui_wake(hwnd);
            });
        }

        // Task C: Parallel rich video page info (stats, UP info, collection/pages, ad-free related).
        let tx_c = tx;
        let ck_c = cookie;
        let track_c = track_id.clone();
        let bvid_hint = self.bili_video_stage.active_bvid.clone();
        self.rt.spawn(async move {
            let res =
                bilibili_api::fetch_video_page_info(&track_c, parsed_cid_opt, ck_c.as_deref()).await;
            let resolved_bv = res
                .as_ref()
                .map(|p| p.bvid.clone())
                .unwrap_or(bvid_hint);
            let _ = tx_c.send(AsyncMsg::BiliVideoPageInfoLoaded {
                epoch,
                bvid: resolved_bv,
                res,
            });
            Self::post_ui_wake(hwnd);
        });

        // Task D: Parallel inline Bilibili comments.
        let sort = self.bili_video_stage.comments_sort;
        self.dispatch_bili_video_comments(track_id, sort);

        // Task E: Parallel SponsorBlock (空降助手) segment lookup (zero Bilibili cookies sent).
        if self.settings.bili_sponsorblock_enabled && !self.bili_video_stage.active_bvid.is_empty() {
            let tx_e = self.tx.clone();
            let sb_bvid = self.bili_video_stage.active_bvid.clone();
            let sb_cid = parsed_cid_opt;
            let sb_cid_val = sb_cid.unwrap_or(0);
            self.rt.spawn(async move {
                if let Ok(segments) = crate::bili_sponsorblock::fetch_sponsor_segments(
                    &sb_bvid,
                    sb_cid,
                    &SponsorBlockCategory::ALL,
                )
                .await
                {
                    let _ = tx_e.send(AsyncMsg::BiliSponsorSegmentsLoaded {
                        epoch,
                        bvid: sb_bvid,
                        cid: sb_cid_val,
                        segments,
                    });
                    Self::post_ui_wake(hwnd);
                }
            });
        }
    }

    pub(in crate::app_ui) fn clear_bili_video_seek_wait(&mut self) {
        self.bili_video_stage.seek_pause_resume_playing = false;
        self.bili_video_stage.awaiting_seek_video_ready = false;
        self.bili_video_stage.awaiting_seek_target_sec = 0.0;
        self.bili_video_stage.awaiting_seek_started_at = None;
    }

    pub(in crate::app_ui) fn clear_bili_video_startup_wait(&mut self) {
        self.bili_video_stage.awaiting_startup_video_ready = false;
        self.bili_video_stage.awaiting_startup_started_at = None;
        self.bili_video_stage.startup_resume_playing = false;
        self.bili_video_stage.startup_hold_audio_paused = false;
        self.bili_video_engine.set_startup_hold(false);
    }

    pub(in crate::app_ui) fn show_bili_shortcut_osd(&mut self, msg: impl Into<String>) {
        self.bili_video_stage.shortcut_osd = Some((msg.into(), Instant::now()));
    }

    pub(in crate::app_ui) fn release_bili_speed_boost(&mut self) {
        self.bili_video_stage.right_key_down_at = None;
        if self.bili_video_stage.right_key_long_press_active {
            self.bili_video_stage.right_key_long_press_active = false;
            native_player::set_playback_rate(1.0);
        }
    }

    fn resolve_and_cache_bili_video_dimensions(&mut self) -> (u32, u32) {
        if let Some((w, h)) = self.bili_video_stage.video_aspect_override_for_test {
            if w > 0 && h > 0 {
                self.bili_video_stage.last_known_video_dims = Some((w, h));
                return (w, h);
            }
        }
        let (w, h) = self.bili_video_engine.video_dims();
        if w > 0 && h > 0 {
            self.bili_video_stage.last_known_video_dims = Some((w, h));
            return (w, h);
        }
        if let Some(ref info) = self.bili_video_stage.page_info {
            if info.video_width > 0 && info.video_height > 0 {
                self.bili_video_stage.last_known_video_dims =
                    Some((info.video_width, info.video_height));
                return (info.video_width, info.video_height);
            }
        }
        self.bili_video_stage.last_known_video_dims.unwrap_or((16, 9))
    }

    /// Circular avatar draw for Bilibili Video Stage guarded by `!r.has_artwork` to avoid
    /// redundant per-frame `request_artwork_sized` churn and bypassing `i18n` for initials.
    fn draw_bili_stage_avatar_circle(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        url: Option<&str>,
        fallback_name: &str,
        fallback_bg: Color,
        target_px: u32,
    ) {
        let radius = rect.w.min(rect.h) * 0.5;
        let mut drew = false;
        if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
            if !r.has_artwork(u, false) {
                self.request_artwork_sized(r, u, false, target_px);
            }
            drew = r.draw_rounded_artwork(u, false, rect, radius, 1.0);
        }
        if !drew {
            r.fill_circle(rect.center_x(), rect.center_y(), radius, fallback_bg);
            let trimmed = fallback_name.trim();
            let init = trimmed
                .chars()
                .next()
                .map(|c| &trimmed[..c.len_utf8()])
                .unwrap_or("B");
            r.draw_text_raw(
                init,
                rect,
                (radius * 0.86).clamp(10.0, 18.0),
                700,
                Color::rgb(255, 255, 255),
                TextAlign::Center,
                true,
                false,
            );
        }
    }

    fn current_bili_track_snapshot(&self) -> Option<AgentTrackInput> {
        let id = self
            .smtc
            .adam_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let bv = &self.bili_video_stage.active_bvid;
                if bv.is_empty() {
                    None
                } else if self.bili_video_stage.active_cid > 0 {
                    Some(format!("bili:{bv}:{}", self.bili_video_stage.active_cid))
                } else {
                    Some(format!("bili:{bv}"))
                }
            })?;
        Some(AgentTrackInput {
            id,
            catalog_id: (!self.bili_video_stage.active_bvid.is_empty())
                .then(|| self.bili_video_stage.active_bvid.clone()),
            kind: Some("bili-video".to_string()),
            name: self.smtc.title.clone(),
            artist_name: self.smtc.artist.clone(),
            album_name: self.smtc.album.clone(),
            duration_sec: self.smtc.duration_sec,
            artwork_url: self.smtc.artwork_url.clone(),
            audio_traits: Vec::new(),
        })
    }

    /// TikTok/Douyin-style vertical step for Portrait Bilibili videos (`delta > 0` next, `delta < 0` prev).
    pub(in crate::app_ui) fn step_bili_portrait_video(&mut self, delta: i32) {
        if !self.bili_video_stage.open || delta == 0 {
            return;
        }
        let reduce_motion = self.settings.reduce_motion;
        if delta < 0 {
            if let Some(prev_track) = self.bili_video_stage.portrait_history_stack.pop() {
                if !reduce_motion {
                    self.bili_video_stage.portrait_swipe_offset_y = -92.0;
                    self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                }
                self.last_clicked_hit_rect = None;
                self.execute_action(UiAction::PlayBiliVideo {
                    track: prev_track,
                    open_stage: true,
                });
                self.show_bili_shortcut_osd("上一个视频");
                return;
            }
            // Fall back to previous part/collection episode or queue PrevTrack.
            if let Some(prev_ep) = self.find_adjacent_bili_episode(-1) {
                if !reduce_motion {
                    self.bili_video_stage.portrait_swipe_offset_y = -92.0;
                    self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                }
                self.last_clicked_hit_rect = None;
                self.execute_action(UiAction::PlayBiliVideo {
                    track: prev_ep,
                    open_stage: true,
                });
                self.show_bili_shortcut_osd("上一个视频");
                return;
            }
            self.execute_action(UiAction::PrevTrack);
            self.show_bili_shortcut_osd("上一个视频");
            return;
        }

        // Next video: prefer next part/collection episode -> related video -> queue NextTrack.
        let next_candidate = self.find_adjacent_bili_episode(1).or_else(|| {
            let cur_bv = self.bili_video_stage.active_bvid.as_str();
            let recent: Vec<&str> = self
                .bili_video_stage
                .portrait_history_stack
                .iter()
                .rev()
                .take(6)
                .filter_map(|t| t.catalog_id.as_deref())
                .collect();
            self.bili_video_stage.page_info.as_ref().and_then(|info| {
                info.related_videos
                    .iter()
                    .find(|v| v.bvid != cur_bv && !recent.contains(&v.bvid.as_str()))
                    .or_else(|| info.related_videos.iter().find(|v| v.bvid != cur_bv))
                    .map(|v| v.track_input.clone())
            })
        });
        if let Some(next_track) = next_candidate {
            if let Some(cur_snap) = self.current_bili_track_snapshot() {
                if self
                    .bili_video_stage
                    .portrait_history_stack
                    .last()
                    .is_none_or(|t| t.id != cur_snap.id)
                {
                    if self.bili_video_stage.portrait_history_stack.len() >= 40 {
                        self.bili_video_stage.portrait_history_stack.remove(0);
                    }
                    self.bili_video_stage.portrait_history_stack.push(cur_snap);
                }
            }
            if !reduce_motion {
                self.bili_video_stage.portrait_swipe_offset_y = 92.0;
                self.bili_video_stage.portrait_swipe_vel_y = 0.0;
            }
            self.last_clicked_hit_rect = None;
            self.execute_action(UiAction::PlayBiliVideo {
                track: next_track,
                open_stage: true,
            });
            self.show_bili_shortcut_osd("下一个视频");
        } else {
            self.execute_action(UiAction::NextTrack);
            self.show_bili_shortcut_osd("下一个视频");
        }
    }

    /// Non-mutating mirror of `step_bili_portrait_video` returning the adjacent Portrait track
    /// (`delta > 0` next, `delta < 0` prev) for background swipe preloading.
    pub(in crate::app_ui) fn peek_bili_portrait_adjacent(
        &self,
        delta: i32,
    ) -> Option<AgentTrackInput> {
        if !self.bili_video_stage.open || delta == 0 {
            return None;
        }
        if delta < 0 {
            if let Some(prev_track) = self.bili_video_stage.portrait_history_stack.last() {
                return Some(prev_track.clone());
            }
            return self.find_adjacent_bili_episode(-1);
        }
        self.find_adjacent_bili_episode(1).or_else(|| {
            let cur_bv = self.bili_video_stage.active_bvid.as_str();
            let recent: Vec<&str> = self
                .bili_video_stage
                .portrait_history_stack
                .iter()
                .rev()
                .take(6)
                .filter_map(|t| t.catalog_id.as_deref())
                .collect();
            self.bili_video_stage.page_info.as_ref().and_then(|info| {
                info.related_videos
                    .iter()
                    .find(|v| v.bvid != cur_bv && !recent.contains(&v.bvid.as_str()))
                    .or_else(|| info.related_videos.iter().find(|v| v.bvid != cur_bv))
                    .map(|v| v.track_input.clone())
            })
        })
    }

    /// Schedules bounded background preloading of the next Portrait video only after the active
    /// Portrait video has finished cover zoom, startup hold, and decoded its first frame.
    pub(in crate::app_ui) fn maybe_schedule_portrait_preload(&mut self) {
        if !self.bili_video_stage.open
            || self.bili_video_stage.active_aspect_class != BiliVideoAspectClass::Portrait
            || self.wake_hwnd == 0
            || self.bili_video_stage.awaiting_startup_video_ready
            || self.bili_video_stage.is_launch_anim_active()
            || !self.bili_video_engine.has_frame()
        {
            return;
        }
        if matches!(self.active_drag, Some(ActiveDrag::BiliPortraitSwipe { .. }))
            || self.bili_video_stage.portrait_swipe_offset_y.abs() > 2.0
        {
            return;
        }
        let Some(next_track) = self.peek_bili_portrait_adjacent(1) else {
            return;
        };
        if next_track.id.is_empty() || next_track.id == self.bili_video_stage.active_track_id {
            return;
        }
        let Ok((bvid, cid)) = bilibili_api::parse_bili_track_id_bvid_cid(&next_track.id) else {
            return;
        };
        if bvid.is_empty() {
            return;
        }
        let cookie = self.settings.bili_cookie.trim().to_string();
        self.bili_video_engine.schedule_portrait_preload(
            &self.rt,
            next_track.id,
            bvid,
            cid.filter(|&c| c > 0),
            cookie,
            self.settings.bili_video_max_height,
            self.settings.bili_video_codec_pref,
            self.settings.bili_cdn_pref,
            self.settings.bili_quality,
            self.settings.bili_prefer_dolby,
            self.settings.bili_video_hw_accel,
        );
    }

    fn find_adjacent_bili_episode(&self, delta: i32) -> Option<AgentTrackInput> {
        let info = self.bili_video_stage.page_info.as_ref()?;
        let bvid = self.bili_video_stage.active_bvid.as_str();
        let cid = match self.bili_video_stage.active_cid {
            0 => info.cid,
            c => c,
        };
        if info.parts.len() > 1 {
            if let Some(idx) = info.parts.iter().position(|p| p.bvid == bvid && p.cid == cid) {
                let target = idx as isize + delta as isize;
                if target >= 0 && (target as usize) < info.parts.len() {
                    return Some(info.parts[target as usize].track_input.clone());
                }
            }
        }
        if info.collection_episodes.len() > 1 {
            if let Some(idx) = info
                .collection_episodes
                .iter()
                .position(|ep| ep.bvid == bvid && ep.cid == cid)
                .or_else(|| info.collection_episodes.iter().position(|ep| ep.bvid == bvid))
            {
                let target = idx as isize + delta as isize;
                if target >= 0 && (target as usize) < info.collection_episodes.len() {
                    return Some(info.collection_episodes[target as usize].track_input.clone());
                }
            }
        }
        None
    }

    pub(in crate::app_ui) fn step_bili_video_hold_shortcuts(&mut self) {
        const LONG_PRESS_THRESHOLD_MS: u128 = 280;
        const BOOST_RATE: f64 = 2.0;
        if !self.bili_video_stage.open {
            self.release_bili_speed_boost();
            return;
        }
        if let Some(down_at) = self.bili_video_stage.right_key_down_at {
            if !self.bili_video_stage.right_key_long_press_active
                && down_at.elapsed().as_millis() >= LONG_PRESS_THRESHOLD_MS
            {
                self.bili_video_stage.right_key_long_press_active = true;
                native_player::set_playback_rate(BOOST_RATE);
                if self.smtc.status != "Playing" && !self.playback_loading {
                    self.execute_action(UiAction::TogglePlayPause);
                }
            }
        }
    }

    /// Arms a startup A/V readiness gate when opening a new Bilibili video so audio never races
    /// ahead while the first video frame is still resolving/decoding or during cover zoom.
    pub(in crate::app_ui) fn arm_bili_video_startup_wait(&mut self) {
        if !self.bili_video_stage.open || !self.is_playing_bilibili_track() {
            return;
        }
        let launch_blocking = self.bili_video_stage.is_launch_anim_active();
        if !launch_blocking
            && (self.bili_video_engine.has_frame()
                || matches!(self.bili_video_engine.status(), BiliVideoStatus::Unavailable(_)))
        {
            native_player::set_bili_video_startup_hold(false);
            self.clear_bili_video_startup_wait();
            return;
        }
        self.bili_video_stage.presented_frame_session_id = 0;
        native_player::set_bili_video_startup_hold(true);
        self.bili_video_engine.set_startup_hold(true);
        self.bili_video_stage.awaiting_startup_video_ready = true;
        self.bili_video_stage.awaiting_startup_started_at = Some(Instant::now());
        self.bili_video_stage.startup_resume_playing = !self.paused_by_user;
        self.bili_video_stage.startup_hold_audio_paused = true;
        if self.smtc.status == "Playing" {
            let _ = crate::native_player::pause_for_video_sync_if_playing();
            self.smtc.status = "Paused".to_string();
            self.smtc_anchor_calibrated = false;
            if self.wake_hwnd == 0 && self.smtc.position_sec < 2.5 {
                self.smtc.position_sec = 0.0;
                self.playhead_anchor_sec = 0.0;
                self.playhead_anchor_inst = Instant::now();
            }
        }
    }

    pub(in crate::app_ui) fn on_bili_video_seek_drag_begin(&mut self) {
        if !self.bili_video_stage.open || !self.is_playing_bilibili_track() {
            return;
        }
        let was_playing = self.smtc.status == "Playing"
            || self.playback_loading
            || self.bili_video_stage.seek_pause_resume_playing;
        self.bili_video_stage.seek_pause_resume_playing = was_playing;
        if was_playing && self.bili_video_engine.is_loading_or_seeking() {
            let saved_pos = self.smtc.position_sec.max(0.0);
            let _ = crate::native_player::pause_for_video_sync_if_playing();
            self.smtc.status = "Paused".to_string();
            self.smtc_anchor_calibrated = false;
            self.smtc.position_sec = saved_pos;
            self.playhead_anchor_sec = saved_pos;
            self.playhead_anchor_inst = Instant::now();
        }
    }

    pub(in crate::app_ui) fn on_bili_video_seek_commit(
        &mut self,
        sec: f64,
        was_playing_override: Option<bool>,
    ) {
        if !self.bili_video_stage.open || !self.is_playing_bilibili_track() {
            self.control_player("seek", Some(sec));
            return;
        }
        let should_resume = was_playing_override.unwrap_or_else(|| {
            self.bili_video_stage.seek_pause_resume_playing
                || self.smtc.status == "Playing"
                || self.playback_loading
        });
        let clamped = sec.max(0.0);
        // Pause synchronously BEFORE seeking when playing and video will require keyframe catch-up
        // so 0 audio frames leak ahead at the seek destination.
        let pre_paused = (self.smtc.status == "Playing" || self.playback_loading)
            && (self.bili_video_engine.is_loading_or_seeking()
                || (clamped - self.smtc.position_sec).abs() > 0.35);
        if pre_paused {
            let _ = crate::native_player::pause_for_video_sync_if_playing();
            self.smtc.status = "Paused".to_string();
            self.smtc_anchor_calibrated = false;
        }
        self.control_player("seek", Some(clamped));
        self.sync_bili_video_stage_track_and_clock(true);
        if self.bili_video_engine.is_loading_or_seeking() {
            self.bili_video_stage.awaiting_seek_video_ready = true;
            self.bili_video_stage.awaiting_seek_target_sec = clamped;
            self.bili_video_stage.awaiting_seek_started_at = Some(Instant::now());
            self.bili_video_stage.seek_pause_resume_playing = should_resume;
            if !pre_paused && (self.smtc.status == "Playing" || self.playback_loading) {
                let _ = crate::native_player::pause_for_video_sync_if_playing();
                self.smtc.status = "Paused".to_string();
                self.smtc_anchor_calibrated = false;
            }
            self.smtc.position_sec = clamped;
            self.playhead_anchor_sec = clamped;
            self.playhead_anchor_inst = Instant::now();
            self.sync_bili_video_stage_track_and_clock(false);
            self.step_bili_video_hold_shortcuts();
            if self
                .bili_video_stage
                .shortcut_osd
                .as_ref()
                .is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= 1.35)
            {
                self.bili_video_stage.shortcut_osd = None;
            }
        } else {
            if pre_paused && should_resume {
                self.bili_video_stage.internal_seek_pause_guard = true;
                self.control_player("play", None);
                self.bili_video_stage.internal_seek_pause_guard = false;
                if self.wake_hwnd == 0 {
                    self.smtc.status = "Playing".to_string();
                }
            }
            self.clear_bili_video_seek_wait();
        }
    }

    /// Keeps the Bilibili video decoder strictly synchronized with the master audio clock and
    /// automatically switches or shuts down when the underlying playing track changes.
    pub(in crate::app_ui) fn sync_bili_video_stage_track_and_clock(&mut self, seeked: bool) {
        if !self.bili_video_stage.open {
            return;
        }
        if !self.is_playing_bilibili_track() {
            self.close_bili_video_stage_ex(false);
            return;
        }
        let cur_tid = self.smtc.adam_id.clone().unwrap_or_default();
        let is_same_bili_track = if cur_tid == self.bili_video_stage.active_track_id {
            true
        } else if let Ok((bv, cid_opt)) = bilibili_api::parse_bili_track_id_bvid_cid(&cur_tid) {
            !bv.is_empty()
                && bv == self.bili_video_stage.active_bvid
                && match (cid_opt.filter(|&c| c > 0), self.bili_video_stage.active_cid) {
                    (Some(c1), c2) if c2 > 0 => c1 == c2,
                    _ => false,
                }
        } else {
            false
        };
        if !cur_tid.is_empty() && !is_same_bili_track {
            self.clear_bili_video_seek_wait();
            self.clear_bili_video_startup_wait();
            self.dispatch_bili_video_and_danmaku(cur_tid);
        }

        let launch_blocking = self.bili_video_stage.is_launch_anim_active();
        if launch_blocking {
            native_player::set_bili_video_startup_hold(true);
            self.bili_video_engine.set_startup_hold(true);
            if !self.bili_video_stage.awaiting_startup_video_ready {
                self.bili_video_stage.awaiting_startup_video_ready = true;
                self.bili_video_stage.awaiting_startup_started_at = Some(Instant::now());
                self.bili_video_stage.startup_resume_playing = !self.paused_by_user;
                self.bili_video_stage.startup_hold_audio_paused = true;
            }
            if self.smtc.status == "Playing" {
                let _ = crate::native_player::pause_for_video_sync_if_playing();
                self.smtc.status = "Paused".to_string();
                self.smtc_anchor_calibrated = false;
            }
        }

        if self.bili_video_stage.awaiting_startup_video_ready && !launch_blocking {
            let startup_timeout_sec = if self.bili_video_engine.is_actively_probing_or_buffering() {
                18.0
            } else {
                8.0
            };
            let timed_out = self
                .bili_video_stage
                .awaiting_startup_started_at
                .is_some_and(|t| t.elapsed().as_secs_f32() >= startup_timeout_sec);
            let failed =
                matches!(self.bili_video_engine.status(), BiliVideoStatus::Unavailable(_));
            let has_frame = self.bili_video_engine.has_frame();
            let active_sid = self.bili_video_engine.active_session_id();
            let base_video_ready = self.bili_video_engine.is_seek_settled()
                || (has_frame && self.smtc.position_sec < 3.0);
            let video_ready = if self.wake_hwnd != 0 {
                base_video_ready
                    && has_frame
                    && (active_sid == 0
                        || self.bili_video_stage.presented_frame_session_id == active_sid)
            } else {
                base_video_ready
            };
            let audio_preroll_ready =
                self.wake_hwnd == 0 || native_player::is_audio_preroll_ready();
            if (video_ready && audio_preroll_ready) || failed || timed_out {
                let resume = std::mem::take(&mut self.bili_video_stage.startup_resume_playing);
                let held = self.bili_video_stage.startup_hold_audio_paused;
                self.clear_bili_video_startup_wait();
                if resume && !self.paused_by_user {
                    let live_pos = if self.wake_hwnd != 0 {
                        let live = crate::native_player::live_audio_clock();
                        if live.active {
                            live.position_sec.max(self.smtc.position_sec)
                        } else {
                            self.smtc.position_sec
                        }
                    } else {
                        self.smtc.position_sec
                    };
                    let rewind_to_zero = live_pos > 0.05 && live_pos < 3.0;
                    if self.wake_hwnd != 0
                        && native_player::release_bili_startup_hold_and_play(rewind_to_zero)
                    {
                        self.optimistic_pause_until = None;
                        self.playback_loading = false;
                        self.playback_loading_started = None;
                        self.smtc.status = "Playing".to_string();
                        if rewind_to_zero {
                            self.smtc.position_sec = 0.0;
                        }
                        self.playhead_anchor_sec = if rewind_to_zero {
                            0.0
                        } else {
                            self.smtc.position_sec
                        };
                        self.playhead_anchor_inst = Instant::now();
                        self.smtc_anchor_calibrated = false;
                    } else {
                        native_player::set_bili_video_startup_hold(false);
                        let audio_ready = !self.playback_loading
                            || native_player::is_worker_ready()
                            || self.wake_hwnd == 0;
                        if audio_ready && (held || self.smtc.status != "Playing") {
                            if rewind_to_zero {
                                self.bili_video_stage.internal_seek_pause_guard = true;
                                self.control_player("seek", Some(0.0));
                                self.bili_video_stage.internal_seek_pause_guard = false;
                            }
                            self.bili_video_stage.internal_seek_pause_guard = true;
                            self.control_player("play", None);
                            self.bili_video_stage.internal_seek_pause_guard = false;
                            if self.wake_hwnd == 0 {
                                self.smtc.status = "Playing".to_string();
                                self.playhead_anchor_sec = self.smtc.position_sec.max(0.0);
                                self.playhead_anchor_inst = Instant::now();
                            }
                        }
                    }
                } else {
                    native_player::set_bili_video_startup_hold(false);
                }
                self.maybe_schedule_portrait_preload();
            } else if self.smtc.status == "Playing" {
                // Audio started playing before the first video frame decoded: halt synchronously
                // so frame 0 and audio onset launch in lockstep!
                self.bili_video_stage.startup_resume_playing = !self.paused_by_user;
                self.bili_video_stage.startup_hold_audio_paused = true;
                native_player::set_bili_video_startup_hold(true);
                self.bili_video_engine.set_startup_hold(true);
                let _ = crate::native_player::pause_for_video_sync_if_playing();
                self.smtc.status = "Paused".to_string();
                self.smtc_anchor_calibrated = false;
                if self.wake_hwnd == 0 && self.smtc.position_sec < 2.5 {
                    self.smtc.position_sec = 0.0;
                    self.playhead_anchor_sec = 0.0;
                    self.playhead_anchor_inst = Instant::now();
                }
            }
        }
        let dragging_seek = matches!(self.active_drag, Some(ActiveDrag::MiniPlayerSeek(_)));
        if self.bili_video_stage.awaiting_seek_video_ready && !dragging_seek {
            let timed_out = self
                .bili_video_stage
                .awaiting_seek_started_at
                .is_some_and(|t| t.elapsed().as_secs_f32() >= 12.0);
            let failed = matches!(self.bili_video_engine.status(), BiliVideoStatus::Unavailable(_));
            if self.bili_video_engine.is_seek_settled() || failed || timed_out {
                let resume = std::mem::take(&mut self.bili_video_stage.seek_pause_resume_playing);
                self.bili_video_stage.awaiting_seek_video_ready = false;
                self.bili_video_stage.awaiting_seek_started_at = None;
                if resume {
                    self.bili_video_stage.internal_seek_pause_guard = true;
                    self.control_player("play", None);
                    self.bili_video_stage.internal_seek_pause_guard = false;
                    if self.wake_hwnd == 0 {
                        self.smtc.status = "Playing".to_string();
                        self.playhead_anchor_sec = self.smtc.position_sec.max(0.0);
                        self.playhead_anchor_inst = Instant::now();
                    }
                }
            }
        }
        let is_playing = self.smtc.status == "Playing"
            && !self.playback_loading
            && !launch_blocking
            && !self.bili_video_stage.awaiting_startup_video_ready;
        let raw_pos = self.smtc.position_sec.max(0.0);
        if seeked || !is_playing || (raw_pos - self.bili_video_stage.dm_clock_sec).abs() >= 0.25 {
            self.bili_video_stage.dm_clock_sec = raw_pos;
        } else if raw_pos >= self.bili_video_stage.dm_clock_sec {
            self.bili_video_stage.dm_clock_sec = raw_pos;
        }

        // SponsorBlock (空降助手) toast expiry & live segment evaluation
        if self
            .bili_video_stage
            .sponsor_undo_toast
            .as_ref()
            .is_some_and(|t| t.created_at.elapsed().as_secs_f32() >= 6.0)
        {
            self.bili_video_stage.sponsor_undo_toast = None;
        }
        if !self.settings.bili_sponsorblock_enabled {
            self.bili_video_stage.sponsor_prompt_seg = None;
        } else {
            if let Some(ref prompt) = self.bili_video_stage.sponsor_prompt_seg {
                if !self.settings.bili_sponsorblock_category_enabled(prompt.category)
                    || self.bili_video_stage.sponsor_skipped_uuids.contains(&prompt.uuid)
                    || raw_pos < prompt.start_sec - 0.5
                    || raw_pos >= prompt.end_sec - 0.2
                {
                    self.bili_video_stage.sponsor_prompt_seg = None;
                }
            }
            if is_playing
                && !seeked
                && !self.bili_video_stage.awaiting_startup_video_ready
                && !self.bili_video_stage.awaiting_seek_video_ready
                && !dragging_seek
                && !self.bili_video_stage.sponsor_segments.is_empty()
            {
                let matched_seg = self
                    .bili_video_stage
                    .sponsor_segments
                    .iter()
                    .find(|seg| {
                        self.settings.bili_sponsorblock_category_enabled(seg.category)
                            && raw_pos >= seg.start_sec
                            && raw_pos < seg.end_sec - 0.5
                            && !self.bili_video_stage.sponsor_skipped_uuids.contains(&seg.uuid)
                    })
                    .cloned();
                if let Some(seg) = matched_seg {
                    if self.settings.bili_sponsorblock_auto_skip {
                        self.bili_video_stage
                            .sponsor_skipped_uuids
                            .insert(seg.uuid.clone());
                        self.bili_video_stage.sponsor_prompt_seg = None;
                        self.bili_video_stage.sponsor_undo_toast = Some(BiliSponsorSkipToast {
                            uuid: seg.uuid,
                            category: seg.category,
                            from_sec: raw_pos,
                            to_sec: seg.end_sec,
                            created_at: Instant::now(),
                        });
                        self.on_bili_video_seek_commit(seg.end_sec, Some(true));
                        return;
                    } else if self
                        .bili_video_stage
                        .sponsor_prompt_seg
                        .as_ref()
                        .is_none_or(|p| p.uuid != seg.uuid)
                    {
                        self.bili_video_stage.sponsor_prompt_seg = Some(seg);
                    }
                }
            }
        }

        self.bili_video_engine
            .sync_audio_clock(self.smtc.position_sec, is_playing, seeked);
    }

    /// Renders a sleek glass `视频` toggle pill directly to the left of the Lyrics view's
    /// bottom-right 4-icon cluster (`lyrics_br_pill_rect`) when playing a Bilibili track.
    pub(in crate::app_ui) fn draw_bili_video_lyrics_pill(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        corner_alpha: f32,
        glass_off: bool,
    ) {
        if !self.is_playing_bilibili_track() || corner_alpha <= 0.02 {
            return;
        }
        let br_pill = crate::lyrics_view::lyrics_br_pill_rect(win_rect);
        let pill_w = 72.0f32;
        let pill_h = br_pill.h;
        let pill = RectF::new(br_pill.x - pill_w - 10.0, br_pill.y, pill_w, pill_h);
        let (mx, my) = self.mouse_pos;
        let hov = pill.contains(mx, my);
        let active = self.bili_video_stage.open;

        let pushed = if corner_alpha < 0.995 {
            r.push_opacity_layer(pill.inset(-10.0, -10.0), corner_alpha)
        } else {
            false
        };

        let tint = if active {
            Color::rgba(251, 114, 153, 0.36)
        } else if hov {
            Color::rgba(40, 44, 54, 0.34)
        } else {
            Color::rgba(22, 24, 30, 0.22)
        };
        r.draw_liquid_glass_ex(
            pill,
            pill_h * 0.5,
            14.0,
            tint,
            Theme::GLASS_RIM_LIGHT,
            1.0,
            0.24,
            0.0,
            glass_off,
        );
        let icon_r = RectF::new(pill.x + 12.0, pill.center_y() - 6.5, 13.0, 13.0);
        let fg = if active || hov {
            Color::rgb(255, 255, 255)
        } else {
            Color::rgba(255, 255, 255, 0.84)
        };
        r.draw_icon(SfIcon::Play, icon_r, fg);
        r.draw_text(
            "视频",
            RectF::new(
                icon_r.right() + 3.0,
                pill.y,
                pill.right() - icon_r.right() - 10.0,
                pill.h,
            ),
            12.8,
            600,
            fg,
            TextAlign::Center,
            true,
            false,
        );
        if pushed {
            r.pop_layer();
        }
        if corner_alpha > 0.20 {
            self.hit_regions.push(HitRegion {
                rect: pill,
                action: UiAction::ToggleBiliVideoStage,
            });
        }
    }

    /// Renders the Bilibili Video Stage (fullscreen cinema mode OR two-column windowed HD page).
    pub(in crate::app_ui) fn draw_bili_video_stage(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let prev_player_rect = self.bili_video_stage.player_rect;
        self.bili_video_stage.danmaku_input_rect = RectF::default();
        self.bili_video_stage.dm_block_input_rect = RectF::default();
        self.bili_video_stage.volume_bar_rect = RectF::default();
        self.bili_video_stage.volume_btn_rect = RectF::default();
        self.bili_video_stage.player_rect = RectF::default();
        self.bili_video_stage.pip_info_rect = RectF::default();
        if !self.bili_video_stage.open {
            self.bili_video_stage.left_scroll_rect = RectF::default();
            self.bili_video_stage.right_scroll_rect = RectF::default();
            self.bili_video_stage.pip_info_rect = RectF::default();
            self.bili_video_stage.popover_rect = RectF::default();
            self.bili_video_stage.active_popover = None;
            self.bili_video_stage.volume_popover_opened_by_hover = false;
            self.bili_video_stage.popover_open_t = 0.0;
            if self.bili_video_stage.pending_release_tex {
                r.release_video_frame_texture(BILI_VIDEO_TEX_KEY);
                self.bili_video_stage.pending_release_tex = false;
            }
            return;
        }
        // Expire cover zoom BEFORE syncing playback clock so startup hold releases on the exact
        // zoom-completion frame (`raw_t >= 0.995`) with zero extra frame lag!
        let reduce_motion = self.settings.reduce_motion;
        let launch_frame = if let Some((from_r, raw_t)) =
            self.bili_video_stage.launch_raw_progress(reduce_motion)
        {
            // The cover gives way to the player instead of vanishing at the end.
            Some((from_r, raw_t, pace::settle(raw_t), 1.0 - smoothstep(0.72, 1.0, raw_t)))
        } else {
            self.bili_video_stage.launch_from_rect = None;
            self.bili_video_stage.launch_artwork_url = None;
            self.bili_video_stage.launch_started_at = None;
            None
        };
        self.sync_bili_video_stage_track_and_clock(false);
        self.step_bili_video_hold_shortcuts();
        if self
            .bili_video_stage
            .shortcut_osd
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= 1.35)
        {
            self.bili_video_stage.shortcut_osd = None;
        }

        let now = Instant::now();
        let real_dt = self.frame_dt.clamp(0.001, 0.05);
        let dt = (self.frame_dt * clamp_animation_speed(self.settings.animation_speed)).clamp(0.001, 0.05);
        self.bili_video_stage.left_scroll_hold_sec =
            (self.bili_video_stage.left_scroll_hold_sec - real_dt).max(0.0);
        self.bili_video_stage.right_scroll_hold_sec =
            (self.bili_video_stage.right_scroll_hold_sec - real_dt).max(0.0);
        self.bili_video_stage.right_margin_flash_t =
            (self.bili_video_stage.right_margin_flash_t - real_dt / 0.65).max(0.0);
        let is_playing = self.smtc.status == "Playing" && !self.playback_loading;
        let (status, frame_opt, switching_lbl, _has_frame, _loading_or_seeking) =
            self.bili_video_engine.ui_frame_snapshot();
        let active_area = if self.is_window_fullscreen {
            win_rect
        } else {
            prev_player_rect
        };
        let in_player = self.mouse_pos.0 >= 0.0
            && self.mouse_pos.1 >= 0.0
            && if active_area.w > 1.0 {
                active_area.contains(self.mouse_pos.0, self.mouse_pos.1)
            } else {
                self.bili_video_stage.pointer_in_player
            };
        let near_controls = if !in_player {
            false
        } else if self.is_window_fullscreen {
            self.mouse_pos.1 < 76.0 || self.mouse_pos.1 > (win_rect.bottom() - 84.0).max(0.0)
        } else {
            self.mouse_pos.1 >= active_area.bottom() - 64.0
        };
        let idle_in_player_sec = self
            .bili_video_stage
            .last_player_activity_at
            .elapsed()
            .as_secs_f32();
        let left_player_sec = self
            .bili_video_stage
            .pointer_left_player_at
            .map(|t| t.elapsed().as_secs_f32())
            .unwrap_or(if in_player { 0.0 } else { 999.0 });
        let cur_sw_seq = self.bili_video_engine.switch_completed_seq();
        if cur_sw_seq != self.bili_video_stage.last_switch_seq {
            let had_prev = self.bili_video_stage.last_switch_seq != 0;
            self.bili_video_stage.last_switch_seq = cur_sw_seq;
            if had_prev {
                let st = self.bili_video_engine.stats();
                self.bili_video_stage.switch_transition_t = if reduce_motion { 0.0 } else { 1.0 };
                let side = bilibili_api::video_short_side(st.width, st.height);
                let q_lbl = if side == 2160 {
                    "4K".to_string()
                } else if side > 0 {
                    format!("{side}P")
                } else {
                    "新画质".to_string()
                };
                self.bili_video_stage.switch_toast = Some((
                    format!("已切换至 {q_lbl} · {}", st.codec.short_label()),
                    now,
                ));
            }
        }
        if reduce_motion {
            self.bili_video_stage.switch_transition_t = 0.0;
        } else if self.bili_video_stage.switch_transition_t > 0.0 {
            self.bili_video_stage.switch_transition_t =
                (self.bili_video_stage.switch_transition_t - dt / 0.35).max(0.0);
        }
        if self
            .bili_video_stage
            .switch_toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= 2.2)
        {
            self.bili_video_stage.switch_toast = None;
        }
        let force_hud = self.mouse_down
            || self.comments_modal.open
            || self.bili_video_stage.active_popover.is_some()
            || self.bili_video_stage.awaiting_seek_video_ready
            || self.bili_video_stage.awaiting_startup_video_ready
            || switching_lbl.is_some()
            || matches!(
                status,
                BiliVideoStatus::Resolving
                    | BiliVideoStatus::Buffering { .. }
                    | BiliVideoStatus::Unavailable(_)
            );
        let hud_target = eval_bili_video_player_hud_target(
            in_player,
            near_controls,
            idle_in_player_sec,
            left_player_sec,
            is_playing,
            force_hud,
            reduce_motion,
        );
        let pop_target = if self.bili_video_stage.active_popover.is_some() {
            1.0f32
        } else {
            0.0f32
        };

        let (vw, vh) = self.resolve_and_cache_bili_video_dimensions();
        let cur_aspect = classify_bili_video_aspect(vw, vh);
        let top_h = 44.0f32;
        let layout_detail =
            compute_bili_video_layout_detail(win_rect, top_h, cur_aspect, vw, vh, 0.0);

        let dragging_portrait = matches!(self.active_drag, Some(ActiveDrag::BiliPortraitSwipe { .. }));
        self.bili_video_stage.hud_target = hud_target;
        if reduce_motion {
            self.bili_video_stage.open_t = 1.0;
            self.bili_video_stage.hud_alpha = hud_target;
            self.bili_video_stage.popover_open_t = pop_target;
            self.bili_video_stage.popover_vel = 0.0;
            if !dragging_portrait {
                self.bili_video_stage.portrait_swipe_offset_y = 0.0;
                self.bili_video_stage.portrait_swipe_vel_y = 0.0;
            }
            self.bili_video_stage.left_scroll_y = self.bili_video_stage.left_scroll_target_y;
            self.bili_video_stage.left_scroll_vel_y = 0.0;
            self.bili_video_stage.right_scroll_y = self.bili_video_stage.right_scroll_target_y;
            self.bili_video_stage.right_scroll_vel_y = 0.0;
            self.bili_video_stage.pip_info_scroll_y =
                self.bili_video_stage.pip_info_scroll_target_y;
            self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
        } else {
            self.bili_video_stage.open_t = (self.bili_video_stage.open_t + dt / 0.22).min(1.0);
            let k = 1.0 - (-10.0 * dt).exp();
            self.bili_video_stage.hud_alpha += (hud_target - self.bili_video_stage.hud_alpha) * k;
            if (self.bili_video_stage.hud_alpha - hud_target).abs() < 0.01 {
                self.bili_video_stage.hud_alpha = hud_target;
            }
            pace::glide(
                &mut self.bili_video_stage.popover_open_t,
                &mut self.bili_video_stage.popover_vel,
                pop_target,
                dt,
                if pop_target > 0.0 { pace::MENU_IN } else { pace::MENU_OUT },
                0.004,
            );
            if !dragging_portrait {
                let was_swiping = self.bili_video_stage.portrait_swipe_offset_y.abs() > 0.35
                    || self.bili_video_stage.portrait_swipe_vel_y.abs() > 1.5;
                step_scroll(
                    &mut self.bili_video_stage.portrait_swipe_offset_y,
                    &mut self.bili_video_stage.portrait_swipe_vel_y,
                    0.0,
                    dt,
                    SCROLL_OMEGA,
                );
                if self.bili_video_stage.portrait_swipe_offset_y.abs() < 0.35
                    && self.bili_video_stage.portrait_swipe_vel_y.abs() < 1.5
                {
                    self.bili_video_stage.portrait_swipe_offset_y = 0.0;
                    self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                    if was_swiping {
                        self.maybe_schedule_portrait_preload();
                    }
                }
            }
            let omega = self.wheel.omega();
            self.bili_video_stage.left_scroll_target_y = self
                .bili_video_stage
                .left_scroll_target_y
                .clamp(0.0, self.bili_video_stage.left_max_scroll_y.max(0.0));
            self.bili_video_stage.right_scroll_target_y = self
                .bili_video_stage
                .right_scroll_target_y
                .clamp(0.0, self.bili_video_stage.right_max_scroll_y.max(0.0));
            self.bili_video_stage.pip_info_scroll_target_y = self
                .bili_video_stage
                .pip_info_scroll_target_y
                .clamp(0.0, self.bili_video_stage.pip_info_max_scroll_y.max(0.0));
            step_scroll(
                &mut self.bili_video_stage.left_scroll_y,
                &mut self.bili_video_stage.left_scroll_vel_y,
                self.bili_video_stage.left_scroll_target_y,
                dt,
                omega,
            );
            step_scroll(
                &mut self.bili_video_stage.right_scroll_y,
                &mut self.bili_video_stage.right_scroll_vel_y,
                self.bili_video_stage.right_scroll_target_y,
                dt,
                omega,
            );
            step_scroll(
                &mut self.bili_video_stage.pip_info_scroll_y,
                &mut self.bili_video_stage.pip_info_scroll_vel_y,
                self.bili_video_stage.pip_info_scroll_target_y,
                dt,
                omega,
            );
        }

        // Hysteresis latch for Floating PiP on comment scroll (Widescreen & Square/4:3).
        let allow_pip = !self.is_window_fullscreen && cur_aspect != BiliVideoAspectClass::Portrait;
        if allow_pip {
            let pip_enter_y = (layout_detail.layout.base_player_h * 0.16).clamp(56.0, 96.0);
            let pip_exit_y = (pip_enter_y * 0.45).max(24.0);
            let can_enter_pip = self.bili_video_stage.left_max_scroll_y >= pip_enter_y + 40.0
                || !self.bili_video_stage.comments.is_empty();
            if !self.bili_video_stage.pip_active {
                if can_enter_pip
                    && self.bili_video_stage.left_scroll_y >= pip_enter_y
                    && self.bili_video_stage.left_scroll_target_y >= pip_enter_y
                {
                    self.bili_video_stage.pip_active = true;
                    self.bili_video_stage.pip_info_scroll_y = 0.0;
                    self.bili_video_stage.pip_info_scroll_target_y = 0.0;
                    self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
                }
            } else if self.bili_video_stage.left_scroll_y <= pip_exit_y
                || self.bili_video_stage.left_scroll_target_y <= pip_exit_y
            {
                self.bili_video_stage.pip_active = false;
                self.bili_video_stage.pip_info_scroll_y = 0.0;
                self.bili_video_stage.pip_info_scroll_target_y = 0.0;
                self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
            }
        } else {
            self.bili_video_stage.pip_active = false;
        }

        let body_y = win_rect.y + top_h;
        let safe_body = RectF::new(
            win_rect.x + 6.0,
            body_y + 6.0,
            (win_rect.w - 12.0).max(64.0),
            (win_rect.h - top_h - 12.0).max(64.0),
        );
        let sticky_docked_y =
            (body_y + 10.0 - self.bili_video_stage.left_scroll_y * 0.15).max(body_y + 6.0);
        let (clamped_docked_rect, _) = clamp_rect_inside_bounds(
            RectF::new(
                layout_detail.docked_player_rect.x,
                sticky_docked_y,
                layout_detail.docked_player_rect.w,
                layout_detail.docked_player_rect.h,
            ),
            safe_body,
        );
        let (clamped_pip_rect, _) = clamp_rect_inside_bounds(layout_detail.pip_player_rect, safe_body);

        let target_player_rect = if self.is_window_fullscreen {
            win_rect
        } else if cur_aspect == BiliVideoAspectClass::Portrait {
            layout_detail.docked_player_rect
        } else if self.bili_video_stage.pip_active {
            clamped_pip_rect
        } else {
            clamped_docked_rect
        };

        let was_seeded = self.bili_video_stage.anim_player_seeded;
        let prev_aspect = self.bili_video_stage.prev_aspect_class;
        let prev_three_col = self.bili_video_stage.prev_portrait_three_col;
        let (last_w, last_h) = self.bili_video_stage.last_layout_win_size;
        let win_resized = (win_rect.w - last_w).abs() > 0.5 || (win_rect.h - last_h).abs() > 0.5;
        let pip_target = if self.bili_video_stage.pip_active {
            1.0f32
        } else {
            0.0f32
        };
        let rad_target = 0.0f32;
        let launch_active = launch_frame.is_some();
        let three_col_now = !self.is_window_fullscreen && layout_detail.layout.portrait_three_col;
        let three_col_flipped = was_seeded && (three_col_now != prev_three_col);
        let aspect_switched = was_seeded && (prev_aspect != cur_aspect || three_col_flipped);
        if prev_aspect == BiliVideoAspectClass::Portrait
            && cur_aspect != BiliVideoAspectClass::Portrait
        {
            self.bili_video_engine.cancel_portrait_preload(true);
        }

        let must_snap = reduce_motion
            || !was_seeded
            || launch_active
            || win_resized
            || self.is_window_fullscreen;

        self.bili_video_stage.target_player_rect = target_player_rect;
        self.bili_video_stage.last_layout_win_size = (win_rect.w, win_rect.h);
        self.bili_video_stage.active_aspect_class = cur_aspect;
        self.bili_video_stage.prev_aspect_class = cur_aspect;
        self.bili_video_stage.prev_portrait_three_col = three_col_now;

        if must_snap {
            self.bili_video_stage.anim_player_rect = target_player_rect;
            self.bili_video_stage.anim_player_vel = [0.0; 4];
            self.bili_video_stage.anim_player_rad = rad_target;
            self.bili_video_stage.anim_player_seeded = true;
            self.bili_video_stage.pip_morph_t = pip_target;
            self.bili_video_stage.pip_morph_vel = 0.0;
            self.bili_video_stage.pip_visual_t = pip_target;
            self.bili_video_stage.aspect_rect_anim_active = false;
            self.bili_video_stage.layout_mode_transition_t = 1.0;
        } else {
            if three_col_flipped {
                self.bili_video_stage.layout_mode_transition_t = 0.0;
            }
            if aspect_switched {
                self.bili_video_stage.aspect_rect_anim_active = true;
            }
            // Overdamped zero-overshoot scalar for docked <-> PiP morphing (`zeta = 1.15, omega = 18.0`).
            step_overdamped_scalar_01(
                &mut self.bili_video_stage.pip_morph_t,
                &mut self.bili_video_stage.pip_morph_vel,
                pip_target,
                18.0,
                1.15,
                dt,
            );
            let mt = self.bili_video_stage.pip_morph_t.clamp(0.0, 1.0);
            self.bili_video_stage.pip_visual_t = mt;

            if self.bili_video_stage.aspect_rect_anim_active
                || cur_aspect == BiliVideoAspectClass::Portrait
            {
                // Keep smooth critically-damped 4-axis rect spring exclusively for aspect-ratio switches.
                const PLAYER_SPRING_OMEGA: f32 = 16.5;
                let mut x = self.bili_video_stage.anim_player_rect.x;
                let mut y = self.bili_video_stage.anim_player_rect.y;
                let mut w = self.bili_video_stage.anim_player_rect.w;
                let mut h = self.bili_video_stage.anim_player_rect.h;
                let mut vel = self.bili_video_stage.anim_player_vel;
                step_scroll(&mut x, &mut vel[0], target_player_rect.x, dt, PLAYER_SPRING_OMEGA);
                step_scroll(&mut y, &mut vel[1], target_player_rect.y, dt, PLAYER_SPRING_OMEGA);
                step_scroll(&mut w, &mut vel[2], target_player_rect.w, dt, PLAYER_SPRING_OMEGA);
                step_scroll(&mut h, &mut vel[3], target_player_rect.h, dt, PLAYER_SPRING_OMEGA);
                let mut next_r = RectF::new(x, y, w.max(64.0), h.max(64.0));
                if cur_aspect != BiliVideoAspectClass::Portrait {
                    let (clamped_r, clamped_axes) = clamp_rect_inside_bounds(next_r, safe_body);
                    next_r = clamped_r;
                    for i in 0..4 {
                        if clamped_axes[i] {
                            vel[i] = 0.0;
                        }
                    }
                }
                self.bili_video_stage.anim_player_rect = next_r;
                self.bili_video_stage.anim_player_vel = vel;
                let settled = (next_r.x - target_player_rect.x).abs() < 0.35
                    && (next_r.y - target_player_rect.y).abs() < 0.35
                    && (next_r.w - target_player_rect.w).abs() < 0.35
                    && (next_r.h - target_player_rect.h).abs() < 0.35
                    && vel.iter().all(|v| v.abs() < 1.5);
                if settled {
                    self.bili_video_stage.aspect_rect_anim_active = false;
                    self.bili_video_stage.anim_player_vel = [0.0; 4];
                }
                let kp_rad = 1.0 - (-16.0 * dt).exp();
                self.bili_video_stage.anim_player_rad +=
                    (rad_target - self.bili_video_stage.anim_player_rad) * kp_rad;
                if (self.bili_video_stage.anim_player_rad - rad_target).abs() < 0.05 {
                    self.bili_video_stage.anim_player_rad = rad_target;
                }
            } else {
                // Exact zero-overshoot convex interpolation between clamped docked & PiP rects.
                let interp = RectF::new(
                    clamped_docked_rect.x + (clamped_pip_rect.x - clamped_docked_rect.x) * mt,
                    clamped_docked_rect.y + (clamped_pip_rect.y - clamped_docked_rect.y) * mt,
                    clamped_docked_rect.w + (clamped_pip_rect.w - clamped_docked_rect.w) * mt,
                    clamped_docked_rect.h + (clamped_pip_rect.h - clamped_docked_rect.h) * mt,
                );
                let (clamped_r, _) = clamp_rect_inside_bounds(interp, safe_body);
                self.bili_video_stage.anim_player_rect = clamped_r;
                self.bili_video_stage.anim_player_vel = [0.0; 4];
                self.bili_video_stage.anim_player_rad = 0.0;
            }
            if self.bili_video_stage.layout_mode_transition_t < 1.0 {
                self.bili_video_stage.layout_mode_transition_t =
                    (self.bili_video_stage.layout_mode_transition_t + dt / 0.22).min(1.0);
            }
        }
        self.bili_video_stage.comment_scroll_shrink_t = self.bili_video_stage.pip_visual_t;

        self.bili_video_stage.stage_rect = win_rect;

        // Swallow background clicks behind the video stage.
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::SwallowClick,
        });

        let glass_off = self.glass_off();

        if let Some((from_r, raw_t, ease, cover_a)) = launch_frame {
            let bg_a = smoothstep(0.0, 0.72, ease);
            let chrome_a = smoothstep(0.22, 1.0, ease);
            r.fill_rect(win_rect, bili_page_canvas(false).with_alpha(bg_a));
            let pushed_chrome = chrome_a < 0.995 && r.push_opacity_layer(win_rect, chrome_a);
            // Keep the target video canvas clean and dark underneath the expanding cover so
            // preloaded/fast-decoded frames and player chrome never peek out mid-transition.
            let saved_hud_a = self.bili_video_stage.hud_alpha;
            self.bili_video_stage.hud_alpha = 0.0;
            if self.is_window_fullscreen {
                self.bili_video_stage.left_scroll_rect = RectF::default();
                self.bili_video_stage.right_scroll_rect = RectF::default();
                self.draw_bili_video_cinema_fullscreen(
                    r,
                    win_rect,
                    &BiliVideoStatus::Idle,
                    None,
                    None,
                    false,
                    true,
                );
            } else {
                self.draw_bili_video_windowed_two_column(
                    r,
                    win_rect,
                    layout_detail,
                    &BiliVideoStatus::Idle,
                    None,
                    None,
                    false,
                    true,
                );
            }
            self.bili_video_stage.hud_alpha = saved_hud_a;
            if pushed_chrome {
                r.pop_layer();
            }

            let target_r = if self.is_window_fullscreen {
                win_rect
            } else {
                layout_detail.docked_player_rect
            };
            let cur_r = RectF::new(
                from_r.x + (target_r.x - from_r.x) * ease,
                from_r.y + (target_r.y - from_r.y) * ease,
                from_r.w + (target_r.w - from_r.w) * ease,
                from_r.h + (target_r.h - from_r.h) * ease,
            );
            let cur_rad = 0.0f32;
            r.draw_soft_cover_shadow(cur_r, cur_rad, 10.0, 14.0, 0.28 * (1.0 - ease * 0.5) * cover_a);
            let art_u = self
                .bili_video_stage
                .launch_artwork_url
                .clone()
                .or_else(|| self.smtc.artwork_url.clone());
            let mut drew_cov = false;
            if let Some(ref u) = art_u {
                let trimmed = u.trim();
                if !trimmed.is_empty() {
                    if !r.has_artwork(trimmed, true) {
                        self.request_artwork_sized(r, trimmed, true, 720);
                    }
                    drew_cov = r.draw_rounded_artwork(trimmed, true, cur_r, cur_rad, cover_a);
                }
            }
            if !drew_cov {
                r.fill_rounded_rect(cur_r, cur_rad, Color::rgb(18, 20, 26).with_alpha(cover_a));
                r.draw_icon(
                    SfIcon::BiliTv,
                    RectF::new(cur_r.center_x() - 22.0, cur_r.center_y() - 22.0, 44.0, 44.0),
                    Color::rgba(255, 255, 255, 0.35 * cover_a),
                );
            }
            // Smoothly fade in the dark buffering veil + 3-dot loader from click instant (`raw_t = 0`).
            // The loader stays while the cover goes: the player shows the same one.
            let load_fade = smoothstep(0.0, 0.48, raw_t);
            if load_fade > 0.01 {
                r.fill_rect(cur_r, Color::rgba(8, 10, 14, 0.42 * load_fade * cover_a));
                let cx = cur_r.center_x();
                let cy = cur_r.center_y();
                let dot_cy = if cur_r.w >= 140.0 { cy - 12.0 } else { cy };
                let dot_gap = 14.0f32;
                let dot_r = 3.8f32;
                for i in 0..3 {
                    let phase = self.spinner_phase * 4.4 - (i as f32) * 0.95;
                    let wave = phase.sin();
                    let dy = -wave.max(0.0) * 6.5;
                    let alpha = (0.45 + 0.55 * (wave * 0.5 + 0.5)).clamp(0.35, 1.0) * load_fade;
                    let dx = cx + (i as f32 - 1.0) * dot_gap;
                    r.fill_circle(dx, dot_cy + dy, dot_r, Color::rgba(245, 246, 250, alpha));
                }
                if cur_r.w >= 140.0 {
                    r.draw_text(
                        "正在缓冲",
                        RectF::new(cur_r.x + 12.0, cy + 6.0, (cur_r.w - 24.0).max(40.0), 24.0),
                        14.0,
                        500,
                        Color::rgba(245, 246, 250, 0.90 * load_fade),
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
            }
            r.stroke_rounded_rect(cur_r, cur_rad, Color::rgba(255, 255, 255, 0.16 * cover_a), 1.0);
            return;
        }

        if self.is_window_fullscreen {
            self.bili_video_stage.left_scroll_rect = RectF::default();
            self.bili_video_stage.right_scroll_rect = RectF::default();
            // No scroll bars here: one caught half faded would ask for frames forever.
            self.bili_video_stage.left_scroll_active_t = 0.0;
            self.bili_video_stage.left_scroll_active_target = 0.0;
            self.bili_video_stage.right_scroll_active_t = 0.0;
            self.bili_video_stage.right_scroll_active_target = 0.0;
            self.draw_bili_video_cinema_fullscreen(
                r,
                win_rect,
                &status,
                frame_opt.as_ref(),
                switching_lbl.as_deref(),
                is_playing,
                false,
            );
        } else {
            self.draw_bili_video_windowed_two_column(
                r,
                win_rect,
                layout_detail,
                &status,
                frame_opt.as_ref(),
                switching_lbl.as_deref(),
                is_playing,
                false,
            );
        }

        if self.bili_video_stage.awaiting_startup_video_ready
            && self.wake_hwnd != 0
            && !self.bili_video_stage.is_launch_anim_active()
            && self.bili_video_stage.presented_frame_session_id != 0
        {
            self.sync_bili_video_stage_track_and_clock(false);
        }

        self.draw_bili_video_popover(r, win_rect, glass_off);
        self.draw_bili_video_confirm(r, win_rect);
    }

    fn draw_bili_video_confirm(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let open = self.bili_video_stage.confirm.is_some();
        let t = self.eval_bili_slide(
            fnv1a_hover_key("bv_confirm", "open"),
            if open { 1.0 } else { 0.0 },
            0.01,
        );
        if open && self.bili_video_stage.confirm_shown != self.bili_video_stage.confirm {
            self.bili_video_stage.confirm_shown = self.bili_video_stage.confirm.clone();
        } else if t <= 0.0 {
            self.bili_video_stage.confirm_shown = None;
        }
        let (title, body, detail, accept) = match self.bili_video_stage.confirm_shown.as_ref() {
            None => return,
            Some(BiliVideoConfirm::Coin) => (
                "投出 1 枚硬币？",
                "硬币投出后无法撤回。".to_string(),
                String::new(),
                "投币",
            ),
            Some(BiliVideoConfirm::RemoveFavorites(folders)) => (
                "从所有收藏夹移除？",
                format!("当前视频在 {} 个收藏夹中，将全部移除：", folders.len()),
                folders.iter().map(|(_, t)| format!("「{t}」")).collect::<String>(),
                "全部移除",
            ),
        };

        let first_hit = self.hit_regions.len();
        r.fill_rect(win_rect, Theme::scrim(0.60 * t));
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::CancelBiliVideoConfirm,
        });
        let mw = 380.0f32.min(win_rect.w - 32.0);
        let mh = if detail.is_empty() { 152.0 } else { 196.0 };
        let modal = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5 + 12.0 * (1.0 - t),
            mw,
            mh,
        );
        let pushed = t < 0.995 && r.push_opacity_layer(modal.inset(-24.0, -24.0), t);
        self.hit_regions.push(HitRegion {
            rect: modal,
            action: UiAction::SwallowClick,
        });
        r.draw_liquid_glass_ex(
            modal,
            20.0,
            22.0,
            Color::rgba(24, 26, 34, 0.86),
            Theme::glass_rim_light(),
            1.0,
            1.0,
            0.0,
            self.glass_off(),
        );

        let px = modal.x + 24.0;
        let pw = modal.w - 48.0;
        r.draw_text(
            title,
            RectF::new(px, modal.y + 20.0, pw, 26.0),
            18.0,
            700,
            Color::rgb(245, 245, 247),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &body,
            RectF::new(px, modal.y + 54.0, pw, 20.0),
            13.4,
            400,
            Color::rgba(235, 235, 245, 0.72),
            TextAlign::Left,
            true,
            false,
        );
        if !detail.is_empty() {
            let detail_r = RectF::new(px, modal.y + 78.0, pw, 44.0);
            r.draw_text_wrapped_ellipsis(
                &detail,
                detail_r,
                13.4,
                500,
                Color::rgb(245, 245, 247),
                TextAlign::Left,
            );
        }

        let btn_y = modal.bottom() - 52.0;
        let accept_btn = RectF::new(modal.right() - 24.0 - 108.0, btn_y, 108.0, 34.0);
        let cancel_btn = RectF::new(accept_btn.x - 10.0 - 88.0, btn_y, 88.0, 34.0);
        for (btn, label, variant, action) in [
            (
                cancel_btn,
                "取消",
                GlassBtnVariant::Regular,
                UiAction::CancelBiliVideoConfirm,
            ),
            (
                accept_btn,
                accept,
                GlassBtnVariant::Tinted(BILI_PINK),
                UiAction::AcceptBiliVideoConfirm,
            ),
        ] {
            let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                btn,
                10.0,
                variant,
                hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_text(
                label,
                btn,
                13.0,
                600,
                Color::rgb(245, 245, 247),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion { rect: btn, action });
        }
        if pushed {
            r.pop_layer();
        }
        if !open {
            // Already answered: what is still fading no longer takes clicks.
            self.hit_regions.truncate(first_hit);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_frame_and_danmaku(
        &mut self,
        r: &mut D2DRenderer,
        video_bounds: RectF,
        dm_clip_rect: RectF,
        dm_layout_rect: RectF,
        stable_font_h: f32,
        defer_dm_rebuild: bool,
        corner_r: f32,
        status: &BiliVideoStatus,
        frame_opt: Option<&DecodedVideoFrame>,
        switching_lbl: Option<&str>,
        skip_danmaku: bool,
        glass_off: bool,
    ) -> (RectF, Vec<(RectF, UiAction)>) {
        let reduce_motion = self.settings.reduce_motion;
        let aspect_mode = self.settings.bili_video_aspect_mode;
        let draw_bounds = match aspect_mode {
            BiliVideoAspectMode::Default | BiliVideoAspectMode::Fill => video_bounds,
            BiliVideoAspectMode::Ratio16x9 => {
                let s = (video_bounds.w / 16.0).min(video_bounds.h / 9.0);
                let fw = (16.0 * s).max(64.0);
                let fh = (9.0 * s).max(36.0);
                RectF::new(
                    video_bounds.x + (video_bounds.w - fw) * 0.5,
                    video_bounds.y + (video_bounds.h - fh) * 0.5,
                    fw,
                    fh,
                )
            }
            BiliVideoAspectMode::Ratio4x3 => {
                let s = (video_bounds.w / 4.0).min(video_bounds.h / 3.0);
                let fw = (4.0 * s).max(64.0);
                let fh = (3.0 * s).max(48.0);
                RectF::new(
                    video_bounds.x + (video_bounds.w - fw) * 0.5,
                    video_bounds.y + (video_bounds.h - fh) * 0.5,
                    fw,
                    fh,
                )
            }
        };
        let use_cover = match aspect_mode {
            BiliVideoAspectMode::Fill => true,
            BiliVideoAspectMode::Default => !self.is_window_fullscreen,
            BiliVideoAspectMode::Ratio16x9 | BiliVideoAspectMode::Ratio4x3 => false,
        };
        let mut fit_rect = draw_bounds;

        if let Some(frame) = frame_opt {
            let drawn_opt = if let Some(ref dxgi_tex) = frame.dxgi_texture {
                r.draw_dxgi_video_frame_ex(
                    BILI_VIDEO_TEX_KEY,
                    frame.width,
                    frame.height,
                    frame.frame_seq,
                    dxgi_tex,
                    draw_bounds,
                    corner_r,
                    1.0,
                    use_cover,
                )
            } else {
                None
            }
            .or_else(|| {
                r.draw_bgra_video_frame_ex(
                    BILI_VIDEO_TEX_KEY,
                    frame.width,
                    frame.height,
                    frame.frame_seq,
                    &frame.bgra,
                    draw_bounds,
                    corner_r,
                    1.0,
                    use_cover,
                )
            });
            if let Some(drawn_rect) = drawn_opt {
                fit_rect = drawn_rect;
                self.bili_video_stage.presented_frame_session_id =
                    self.bili_video_engine.active_session_id();
            }
        } else {
            r.fill_rounded_rect(fit_rect, corner_r, Color::rgb(14, 16, 22));
            if let Some(ref art_u) = self.smtc.artwork_url.clone() {
                let trimmed = art_u.trim();
                if !trimmed.is_empty() {
                    if !r.has_artwork(trimmed, true) {
                        self.request_artwork_sized(r, trimmed, true, 720);
                    }
                    let _ = r.draw_rounded_artwork(trimmed, true, fit_rect, corner_r, 0.28);
                }
            }
            r.fill_rounded_rect(fit_rect, corner_r, Color::rgba(8, 10, 14, 0.52));
            self.draw_bili_video_state_center(r, fit_rect, status, glass_off);
        }

        // Seamless resolution/codec switch dissolve veil + indicator pills
        let sw_t = self.bili_video_stage.switch_transition_t.clamp(0.0, 1.0);
        if sw_t > 0.01 {
            r.fill_rounded_rect(fit_rect, corner_r, Color::rgba(255, 255, 255, 0.16 * sw_t));
            r.stroke_rounded_rect(fit_rect, corner_r, BILI_PINK.with_alpha(0.55 * sw_t), 2.0);
        }

        self.bili_video_stage.video_fit_rect = fit_rect;

        // Real-time Direct2D Danmaku Sprite-Batch Overlay clipped to `dm_clip_rect`.
        // Skipped inside `launch_frame` (`skip_danmaku == true`) so `SetTarget` never runs under
        // an active opacity layer.
        if !skip_danmaku
            && self.bili_video_stage.danmaku_enabled
            && !self.bili_video_stage.danmaku_items.is_empty()
            && dm_clip_rect.w > 20.0
            && dm_clip_rect.h > 20.0
        {
            self.sync_bili_danmaku_blocklist_cache();
            let cfg = self
                .settings
                .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
            self.bili_video_stage.danmaku_config = cfg;
            let dm_pos = self.bili_video_stage.dm_clock_sec;
            let rev = self.bili_video_stage.danmaku_rev;
            let placed = self.bili_video_stage.danmaku_cache.layout_frame_into_scratch(
                &self.bili_video_stage.danmaku_items,
                rev,
                cfg,
                dm_pos,
                video_bounds,
                dm_layout_rect,
                stable_font_h,
                defer_dm_rebuild,
                reduce_motion,
                |txt, fs| r.measure_single_line_text_width(txt, fs, 700),
            );
            if !placed.is_empty() {
                r.draw_danmaku_batch(dm_clip_rect, placed);
            }
        }

        // Transient seamless-switch progress/completion pill
        let bar_clearance = if self.is_window_fullscreen { 72.0 } else { 58.0 };
        if let Some(lbl) = switching_lbl {
            let pw = (r.measure_single_line_text_width(lbl, 11.4, 600) + 42.0).clamp(132.0, 260.0);
            let pr = RectF::new(
                fit_rect.x + 14.0,
                (fit_rect.bottom() - bar_clearance - 28.0).max(fit_rect.y + 12.0),
                pw,
                28.0,
            );
            r.fill_rounded_rect(pr, 14.0, Color::rgba(14, 16, 22, 0.84));
            r.stroke_rounded_rect(pr, 14.0, BILI_BLUE.with_alpha(0.55), 0.9);
            r.draw_loading_spinner(pr.x + 15.0, pr.center_y(), 6.0, self.spinner_phase, BILI_BLUE);
            r.draw_text(
                lbl,
                RectF::new(pr.x + 28.0, pr.y, pr.w - 36.0, pr.h),
                11.4,
                600,
                Color::rgb(245, 246, 250),
                TextAlign::Left,
                true,
                false,
            );
        } else if self.bili_video_stage.awaiting_seek_video_ready && frame_opt.is_some() {
            let lbl = "正在缓冲画面...";
            let pw = (r.measure_single_line_text_width(lbl, 11.4, 600) + 42.0).clamp(132.0, 220.0);
            let pr = RectF::new(
                fit_rect.x + 14.0,
                (fit_rect.bottom() - bar_clearance - 28.0).max(fit_rect.y + 12.0),
                pw,
                28.0,
            );
            r.fill_rounded_rect(pr, 14.0, Color::rgba(14, 16, 22, 0.84));
            r.stroke_rounded_rect(pr, 14.0, BILI_PINK.with_alpha(0.55), 0.9);
            r.draw_loading_spinner(pr.x + 15.0, pr.center_y(), 6.0, self.spinner_phase, BILI_PINK);
            r.draw_text(
                lbl,
                RectF::new(pr.x + 28.0, pr.y, pr.w - 36.0, pr.h),
                11.4,
                600,
                Color::rgb(245, 246, 250),
                TextAlign::Left,
                true,
                false,
            );
        } else if let Some((ref msg, at)) = self.bili_video_stage.switch_toast {
            let el = at.elapsed().as_secs_f32();
            let a = if el < 1.6 {
                1.0
            } else {
                ((2.2 - el) / 0.6).clamp(0.0, 1.0)
            };
            if a > 0.02 {
                let pw = (r.measure_single_line_text_width(msg, 11.4, 600) + 28.0).clamp(112.0, 240.0);
                let pr = RectF::new(
                    fit_rect.x + 14.0,
                    (fit_rect.bottom() - bar_clearance - 28.0).max(fit_rect.y + 12.0),
                    pw,
                    28.0,
                );
                r.fill_rounded_rect(pr, 14.0, Color::rgba(14, 16, 22, 0.82 * a));
                r.stroke_rounded_rect(pr, 14.0, BILI_PINK.with_alpha(0.52 * a), 0.9);
                r.draw_text(
                    msg,
                    pr,
                    11.4,
                    600,
                    Color::rgba(245, 246, 250, a),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
        }

        // Long-press Right Arrow 2.0x speed boost pill (Bilibili Web style top-center capsule)
        if self.bili_video_stage.right_key_long_press_active {
            let lbl = "▸▸ 倍速播放中 2.0x";
            let pw = (r.measure_single_line_text_width(lbl, 12.2, 700) + 30.0).clamp(146.0, 220.0);
            let pr = RectF::new(
                fit_rect.center_x() - pw * 0.5,
                fit_rect.y + if self.is_window_fullscreen { 68.0 } else { 14.0 },
                pw,
                30.0,
            );
            r.fill_rounded_rect(pr, 15.0, Color::rgba(14, 16, 22, 0.84));
            r.stroke_rounded_rect(pr, 15.0, BILI_PINK.with_alpha(0.68), 1.0);
            r.draw_text(
                lbl,
                pr,
                12.2,
                700,
                Color::rgb(255, 255, 255),
                TextAlign::Center,
                true,
                false,
            );
        }
        // Repeated keys replace the text without the bubble blinking.
        let osd = self.bili_video_stage.shortcut_osd.clone();
        let osd_on = osd.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs_f32() < 0.95);
        let a = self.eval_hover_alpha(fnv1a_hover_key("bv_osd", ""), osd_on);
        if let Some((msg, _)) = osd.filter(|_| a > 0.02 && !self.bili_video_stage.right_key_long_press_active) {
            let msg = i18n::translate_ui_text(&msg);
            let pw = (r.measure_single_line_text_width(&msg, 12.6, 600) + 32.0)
                .clamp(92.0, (fit_rect.w - 24.0).max(92.0));
            let pr = RectF::new(
                fit_rect.center_x() - pw * 0.5,
                fit_rect.y + if self.is_window_fullscreen { 68.0 } else { 14.0 } - 6.0 * (1.0 - a),
                pw,
                32.0,
            );
            r.fill_rounded_rect(pr, 16.0, Color::rgba(14, 16, 22, 0.80 * a));
            r.stroke_rounded_rect(pr, 16.0, Color::rgba(255, 255, 255, 0.16 * a), 0.9);
            r.draw_text_raw(
                &msg,
                pr,
                12.6,
                600,
                Color::rgba(248, 249, 252, a),
                TextAlign::Center,
                true,
                false,
            );
        }

        // SponsorBlock (空降助手) bottom-right undo toast / manual skip prompt pill
        let mut sponsor_hits: Vec<(RectF, UiAction)> = Vec::new();
        if !skip_danmaku && fit_rect.w >= 260.0 && fit_rect.h >= 120.0 {
            let (mx, my) = self.mouse_pos;
            let pill_y = (fit_rect.bottom() - bar_clearance - 30.0).max(fit_rect.y + 12.0);
            if let Some(toast) = self.bili_video_stage.sponsor_undo_toast.clone() {
                let el = toast.created_at.elapsed().as_secs_f32();
                let a = if el < 5.4 {
                    1.0
                } else {
                    ((6.0 - el) / 0.6).clamp(0.0, 1.0)
                };
                if a > 0.02 {
                    let lbl = ui_label(toast.category.skipped_toast_label());
                    let pw = (r.measure_single_line_text_width(&lbl, 11.4, 600) + 36.0)
                        .clamp(138.0, (fit_rect.w - 28.0).max(138.0));
                    let pr = RectF::new(fit_rect.right() - pw - 14.0, pill_y, pw, 28.0);
                    let hov = pr.contains(mx, my);
                    let cat_col = toast.category.bar_color();
                    r.fill_rounded_rect(
                        pr,
                        14.0,
                        Color::rgba(14, 16, 22, (if hov { 0.94 } else { 0.84 }) * a),
                    );
                    r.stroke_rounded_rect(
                        pr,
                        14.0,
                        cat_col.with_alpha((if hov { 0.85 } else { 0.56 }) * a),
                        1.0,
                    );
                    r.fill_circle(pr.x + 14.0, pr.center_y(), 4.0, cat_col.with_alpha(a));
                    r.draw_text_raw(
                        &lbl,
                        RectF::new(pr.x + 24.0, pr.y, pr.w - 32.0, pr.h),
                        11.4,
                        600,
                        Color::rgba(246, 248, 252, a),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if let Some(cr) = intersect_rect(pr, dm_clip_rect) {
                        sponsor_hits.push((cr, UiAction::UndoBiliSponsorSkip));
                    }
                }
            } else if let Some(seg) = self.bili_video_stage.sponsor_prompt_seg.clone() {
                let cat_col = seg.category.bar_color();
                let skip_lbl = format!("{} {}", ui_label("跳过"), ui_label(seg.category.label()));
                let dismiss_lbl = ui_label("忽略");
                let skip_w = (r.measure_single_line_text_width(&skip_lbl, 11.4, 600) + 34.0)
                    .clamp(92.0, 200.0);
                let dismiss_w = (r.measure_single_line_text_width(&dismiss_lbl, 11.0, 500) + 18.0)
                    .clamp(42.0, 76.0);
                let total_w = (skip_w + dismiss_w + 8.0).min((fit_rect.w - 28.0).max(140.0));
                let outer = RectF::new(fit_rect.right() - total_w - 14.0, pill_y, total_w, 30.0);
                let skip_r = RectF::new(
                    outer.x + 2.0,
                    outer.y + 2.0,
                    (outer.w - dismiss_w - 6.0).max(70.0),
                    outer.h - 4.0,
                );
                let dismiss_r = RectF::new(
                    skip_r.right() + 2.0,
                    outer.y + 2.0,
                    (outer.right() - skip_r.right() - 4.0).max(34.0),
                    outer.h - 4.0,
                );
                r.fill_rounded_rect(outer, 15.0, Color::rgba(14, 16, 22, 0.88));
                r.stroke_rounded_rect(outer, 15.0, cat_col.with_alpha(0.65), 1.0);
                if skip_r.contains(mx, my) {
                    r.fill_rounded_rect(skip_r, 13.0, cat_col.with_alpha(0.24));
                }
                r.fill_circle(skip_r.x + 12.0, skip_r.center_y(), 4.0, cat_col);
                r.draw_text_raw(
                    &skip_lbl,
                    RectF::new(skip_r.x + 22.0, skip_r.y, (skip_r.w - 26.0).max(20.0), skip_r.h),
                    11.4,
                    600,
                    Color::rgb(248, 250, 252),
                    TextAlign::Left,
                    true,
                    false,
                );
                if dismiss_r.contains(mx, my) {
                    r.fill_rounded_rect(dismiss_r, 13.0, Color::rgba(255, 255, 255, 0.14));
                }
                r.draw_text_raw(
                    &dismiss_lbl,
                    dismiss_r,
                    11.0,
                    500,
                    Color::rgba(235, 238, 245, 0.78),
                    TextAlign::Center,
                    true,
                    false,
                );
                if let Some(cr) = intersect_rect(skip_r, dm_clip_rect) {
                    sponsor_hits.push((cr, UiAction::AcceptBiliSponsorSkip));
                }
                if let Some(cr) = intersect_rect(dismiss_r, dm_clip_rect) {
                    sponsor_hits.push((cr, UiAction::DismissBiliSponsorPrompt));
                }
            }
        }

        // Bilibili-style live Video Stats HUD ("视频统计信息")
        if self.bili_video_stage.show_video_stats {
            let stats = self.bili_video_engine.stats();
            let top_off = if self.is_window_fullscreen && self.bili_video_stage.hud_alpha > 0.02 {
                72.0
            } else {
                14.0
            };
            self.draw_bili_video_stats_overlay(r, fit_rect, top_off, &stats);
        }

        (fit_rect, sponsor_hits)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_cinema_fullscreen(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        status: &BiliVideoStatus,
        frame_opt: Option<&DecodedVideoFrame>,
        switching_lbl: Option<&str>,
        is_playing: bool,
        skip_bg_fill: bool,
    ) {
        let glass_off = self.glass_off();
        let (mx, my) = self.mouse_pos;
        let mouse_down = self.mouse_down;
        let hud_a = self.bili_video_stage.hud_alpha.clamp(0.0, 1.0);

        if !skip_bg_fill {
            r.fill_rect(win_rect, Color::rgb(6, 7, 10));
        }
        let (fit_rect, sponsor_hits) = self.draw_bili_video_frame_and_danmaku(
            r,
            win_rect,
            win_rect,
            win_rect,
            win_rect.h,
            false,
            0.0,
            status,
            frame_opt,
            switching_lbl,
            skip_bg_fill,
            glass_off,
        );

        let click_reserve = if hud_a > 0.02 { 56.0 } else { 0.0 };
        self.hit_regions.push(HitRegion {
            rect: RectF::new(
                fit_rect.x,
                fit_rect.y,
                fit_rect.w,
                (fit_rect.h - click_reserve).max(40.0),
            ),
            action: UiAction::TogglePlayPause,
        });
        for (rect, action) in sponsor_hits {
            self.hit_regions.push(HitRegion { rect, action });
        }

        if hud_a > 0.02 {
            self.draw_bili_video_top_bar(r, win_rect, status, hud_a, mx, my, mouse_down, glass_off);
            self.draw_bili_video_bottom_hud(r, win_rect, hud_a, is_playing);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_windowed_two_column(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        detail: BiliVideoLayoutDetail,
        status: &BiliVideoStatus,
        frame_opt: Option<&DecodedVideoFrame>,
        switching_lbl: Option<&str>,
        is_playing: bool,
        skip_bg_fill: bool,
    ) {
        let is_light = Theme::is_light();
        let glass_off = self.glass_off();
        let reduce_motion = self.settings.reduce_motion;
        let (mx, my) = self.mouse_pos;

        if !skip_bg_fill {
            r.fill_rect(win_rect, bili_page_canvas(is_light));
        }

        let top_h = 44.0f32;
        let body_rect = RectF::new(
            win_rect.x,
            win_rect.y + top_h,
            win_rect.w,
            (win_rect.h - top_h).max(40.0),
        );
        let layout = detail.layout;
        let aspect_class = layout.aspect_class;
        let left_scroll_rect = layout.left_scroll_rect;
        let right_scroll_rect_opt = layout.right_scroll_rect;
        let dock_rect_opt = layout.portrait_action_dock_rect;
        let two_cols = right_scroll_rect_opt.is_some();

        let pip_t = self.bili_video_stage.pip_visual_t.clamp(0.0, 1.0);
        let swipe_y = if aspect_class == BiliVideoAspectClass::Portrait {
            self.bili_video_stage.portrait_swipe_offset_y
        } else {
            0.0
        };
        let anim_r = self.bili_video_stage.anim_player_rect;
        let drawn_player_r = RectF::new(anim_r.x, anim_r.y + swipe_y, anim_r.w, anim_r.h);
        let player_rad = 0.0f32;
        let portrait_full_bleed = layout.portrait_full_bleed && !self.is_window_fullscreen;

        // 1. Sleek bottom ambient light strip behind the video viewport (fades cleanly to
        // 0 as video transitions into floating PiP; drawn before any clips/layers).
        if !skip_bg_fill && pip_t < 0.98 {
            let glow_strength = (if is_light { 0.24 } else { 0.68 }) * (1.0 - pip_t);
            if glow_strength > 0.01 {
                let art_u = self.smtc.artwork_url.clone();
                r.draw_video_bottom_ambient_glow(
                    BILI_VIDEO_TEX_KEY,
                    art_u.as_deref(),
                    drawn_player_r,
                    glow_strength,
                    reduce_motion,
                );
            }
        }

        // Compute full-window left/right half-zone hover + scroll feedback activity.
        let in_stage_body = !self.is_window_fullscreen
            && mx >= 0.0
            && my >= top_h
            && !drawn_player_r.contains(mx, my);
        let in_right_half = if !in_stage_body {
            false
        } else if let Some(rr) = right_scroll_rect_opt {
            if aspect_class == BiliVideoAspectClass::Portrait {
                mx >= drawn_player_r.right()
            } else {
                mx >= (left_scroll_rect.right() + rr.x) * 0.5
            }
        } else {
            false
        };
        let in_left_half = in_stage_body && !in_right_half;
        let left_scrolling_hot = if self.bili_video_stage.left_scroll_vel_y.abs() > 2.0 {
            1.0f32
        } else {
            (self.bili_video_stage.left_scroll_hold_sec / 1.05).clamp(0.0, 1.0)
        };
        let right_scrolling_hot = if self.bili_video_stage.right_scroll_vel_y.abs() > 2.0 {
            1.0f32
        } else {
            (self.bili_video_stage.right_scroll_hold_sec / 1.05).clamp(0.0, 1.0)
        };
        let left_active_target = if in_left_half || left_scrolling_hot > 0.01 {
            1.0
        } else {
            0.0
        };
        let right_active_target = if in_right_half || right_scrolling_hot > 0.01 {
            1.0
        } else {
            0.0
        };
        self.bili_video_stage.left_scroll_active_target = left_active_target;
        self.bili_video_stage.right_scroll_active_target = right_active_target;
        let sb_dt = self.frame_dt.clamp(0.001, 0.05);
        if reduce_motion {
            self.bili_video_stage.left_scroll_active_t = left_active_target;
            self.bili_video_stage.right_scroll_active_t = right_active_target;
        } else {
            let k_sb = 1.0 - (-16.0 * sb_dt).exp();
            self.bili_video_stage.left_scroll_active_t +=
                (left_active_target - self.bili_video_stage.left_scroll_active_t) * k_sb;
            if (self.bili_video_stage.left_scroll_active_t - left_active_target).abs() < 0.01 {
                self.bili_video_stage.left_scroll_active_t = left_active_target;
            }
            self.bili_video_stage.right_scroll_active_t +=
                (right_active_target - self.bili_video_stage.right_scroll_active_t) * k_sb;
            if (self.bili_video_stage.right_scroll_active_t - right_active_target).abs() < 0.01 {
                self.bili_video_stage.right_scroll_active_t = right_active_target;
            }
        }

        // Lent to the draw calls below and put back at the end, so a 500-episode collection is not
        // copied every frame.
        let mut page_info = self.bili_video_stage.page_info.take();
        let comments_snap = std::mem::take(&mut self.bili_video_stage.comments);

        // 2. Side columns & exterior portrait dock (drawn BEFORE the player so floating PiP floats
        // cleanly above scrolling comments and always wins hit-testing!).
        let mode_a = self.bili_video_stage.layout_mode_transition_t.clamp(0.0, 1.0);
        let pushed_cols = mode_a < 0.995 && r.push_opacity_layer(body_rect, mode_a);

        let left_x = left_scroll_rect.x + 4.0;
        let left_w = (left_scroll_rect.w - 8.0).max(200.0);
        self.bili_video_stage.left_scroll_rect = left_scroll_rect;

        // Discrete PiP comment-lane compression (switches once on `pip_active` latch = 0 steady-state
        // scroll rebuilds!). Moves video metadata, description, and 5 actions below shrunk PiP.
        let pip_enter_y = (layout.base_player_h * 0.16).clamp(56.0, 96.0);
        let pip_w = detail.pip_player_rect.w;
        let pip_panel_w = pip_w.max(248.0).min((left_w - 340.0 - 28.0).max(pip_w));
        let pip_lane_w = left_w - pip_panel_w - 28.0;
        let pip_lane_active = two_cols
            && aspect_class != BiliVideoAspectClass::Portrait
            && self.bili_video_stage.pip_active
            && pip_lane_w >= 340.0;

        let (left_content_h, left_sb_scroll_y, left_sb_max_y, left_sb_rect) = if pip_lane_active {
            let left_lane_clip =
                RectF::new(left_scroll_rect.x, left_scroll_rect.y, pip_lane_w + 8.0, left_scroll_rect.h);
            r.push_clip(left_lane_clip);
            let pip_doc_top = left_scroll_rect.y + 8.0
                - (self.bili_video_stage.left_scroll_y - pip_enter_y).max(0.0);
            let mut cy = pip_doc_top;
            if cy + 32.0 >= left_lane_clip.y - 24.0 && cy <= left_lane_clip.bottom() + 24.0 {
                self.draw_bili_danmaku_input(
                    r,
                    RectF::new(left_x, cy, pip_lane_w, 30.0),
                    left_lane_clip,
                    11.8,
                    is_light,
                );
            }
            cy += 40.0;
            cy = self.draw_bili_comments_section(
                r,
                left_x,
                cy,
                pip_lane_w,
                left_lane_clip,
                page_info.as_ref(),
                &comments_snap,
                is_light,
            );
            r.pop_clip();

            let content_h = (cy - pip_doc_top + 24.0).max(0.0);
            let comments_overflow = (content_h - left_scroll_rect.h).max(0.0);
            self.bili_video_stage.left_max_scroll_y =
                (pip_enter_y + comments_overflow).max(pip_enter_y + 40.0);
            self.bili_video_stage.left_scroll_target_y = self
                .bili_video_stage
                .left_scroll_target_y
                .clamp(0.0, self.bili_video_stage.left_max_scroll_y);
            self.bili_video_stage.left_scroll_y = self
                .bili_video_stage
                .left_scroll_y
                .clamp(0.0, self.bili_video_stage.left_max_scroll_y);

            let pip_panel_x = (detail.pip_player_rect.right() - pip_panel_w)
                .max(left_x + pip_lane_w + 16.0);
            let pip_info_y = detail.pip_player_rect.bottom() + 12.0;
            let pip_info_h = (win_rect.bottom() - 12.0 - pip_info_y).max(0.0);
            let pip_info_rect = RectF::new(pip_panel_x, pip_info_y, pip_panel_w, pip_info_h);
            if pip_info_rect.h >= 80.0 {
                self.bili_video_stage.pip_info_rect = pip_info_rect;
                let pip_panel_a = if reduce_motion {
                    1.0
                } else {
                    smoothstep(0.25, 1.0, pip_t)
                };
                if pip_panel_a > 0.02 {
                    let pushed_panel = !pushed_cols
                        && pip_panel_a < 0.995
                        && r.push_opacity_layer(pip_info_rect, pip_panel_a);
                    let inner_clip = pip_info_rect;
                    r.push_clip(inner_clip);
                    let p_start_y =
                        pip_info_rect.y + 4.0 - self.bili_video_stage.pip_info_scroll_y;
                    let register_pip_hits = self.bili_video_stage.pip_morph_t >= 0.5;
                    let p_end_y = self.draw_bili_video_meta_block(
                        r,
                        pip_info_rect.x,
                        p_start_y,
                        pip_info_rect.w.max(160.0),
                        inner_clip,
                        page_info.as_ref(),
                        is_light,
                        true,
                        register_pip_hits,
                    );
                    r.pop_clip();
                    let pip_info_content_h = (p_end_y - p_start_y + 16.0).max(0.0);
                    self.bili_video_stage.pip_info_max_scroll_y =
                        (pip_info_content_h - pip_info_rect.h).max(0.0);
                    self.bili_video_stage.pip_info_scroll_target_y = self
                        .bili_video_stage
                        .pip_info_scroll_target_y
                        .clamp(0.0, self.bili_video_stage.pip_info_max_scroll_y);
                    self.bili_video_stage.pip_info_scroll_y = self
                        .bili_video_stage
                        .pip_info_scroll_y
                        .clamp(0.0, self.bili_video_stage.pip_info_max_scroll_y);
                    let moving = self.bili_video_stage.pip_info_scroll_vel_y.abs() > 2.0;
                    let pip_sb_active = self.eval_hover_alpha(
                        fnv1a_hover_key("bv_page", "info_bar"),
                        moving || pip_info_rect.contains(mx, my),
                    );
                    let pip_sb_hot =
                        self.eval_hover_alpha(fnv1a_hover_key("bv_page", "info_bar_hot"), moving);
                    draw_bili_column_scrollbar(
                        r,
                        pip_info_rect,
                        self.bili_video_stage.pip_info_scroll_y,
                        self.bili_video_stage.pip_info_max_scroll_y,
                        pip_info_content_h,
                        pip_sb_active,
                        pip_sb_hot,
                        is_light,
                    );
                    if pushed_panel {
                        r.pop_layer();
                    }
                }
            } else {
                self.bili_video_stage.pip_info_rect = RectF::default();
                self.bili_video_stage.pip_info_max_scroll_y = 0.0;
            }
            (
                content_h,
                (self.bili_video_stage.left_scroll_y - pip_enter_y).max(0.0),
                comments_overflow,
                left_lane_clip,
            )
        } else {
            self.bili_video_stage.pip_info_rect = RectF::default();
            self.bili_video_stage.pip_info_max_scroll_y = 0.0;
            r.push_clip(left_scroll_rect);
            let (doc_origin_y, start_y) = if layout.portrait_three_col
                || aspect_class == BiliVideoAspectClass::Portrait
            {
                let sy = left_scroll_rect.y + 4.0 - self.bili_video_stage.left_scroll_y;
                (sy, sy)
            } else {
                let doc_y = left_scroll_rect.y - self.bili_video_stage.left_scroll_y;
                (doc_y, doc_y + layout.base_player_h + 14.0)
            };
            let mut cy = if layout.portrait_three_col {
                self.draw_bili_portrait_left_comments_column(
                    r,
                    left_x,
                    start_y,
                    left_w,
                    left_scroll_rect,
                    page_info.as_ref(),
                    &comments_snap,
                    is_light,
                )
            } else {
                let mut my_y = self.draw_bili_video_meta_block(
                    r,
                    left_x,
                    start_y,
                    left_w,
                    left_scroll_rect,
                    page_info.as_ref(),
                    is_light,
                    false,
                    true,
                );
                if my_y >= left_scroll_rect.y - 24.0 && my_y <= left_scroll_rect.bottom() + 24.0 {
                    r.draw_line(left_x, my_y, left_x + left_w, my_y, bili_border(is_light), 1.0);
                }
                my_y += 12.0;
                self.draw_bili_comments_section(
                    r,
                    left_x,
                    my_y,
                    left_w,
                    left_scroll_rect,
                    page_info.as_ref(),
                    &comments_snap,
                    is_light,
                )
            };
            if !two_cols {
                self.bili_video_stage.right_scroll_rect = RectF::default();
                self.bili_video_stage.right_max_scroll_y = 0.0;
                cy += 12.0;
                cy = self.draw_bili_video_right_column_contents(
                    r,
                    left_x,
                    cy,
                    left_w,
                    left_scroll_rect,
                    page_info.as_ref(),
                    is_light,
                );
            }
            r.pop_clip();

            let content_h = (cy - doc_origin_y + 24.0).max(0.0);
            self.bili_video_stage.left_max_scroll_y =
                (content_h - left_scroll_rect.h).max(0.0);
            self.bili_video_stage.left_scroll_target_y = self
                .bili_video_stage
                .left_scroll_target_y
                .clamp(0.0, self.bili_video_stage.left_max_scroll_y);
            self.bili_video_stage.left_scroll_y = self
                .bili_video_stage
                .left_scroll_y
                .clamp(0.0, self.bili_video_stage.left_max_scroll_y);
            (
                content_h,
                self.bili_video_stage.left_scroll_y,
                self.bili_video_stage.left_max_scroll_y,
                left_scroll_rect,
            )
        };
        draw_bili_column_scrollbar(
            r,
            left_sb_rect,
            left_sb_scroll_y,
            left_sb_max_y,
            left_content_h,
            self.bili_video_stage.left_scroll_active_t,
            left_scrolling_hot,
            is_light,
        );

        // Right Independently Scrollable Column (Collection/Parts playlist + Related videos)
        let mut right_content_h = 0.0f32;
        if let Some(right_scroll_rect) = right_scroll_rect_opt {
            let right_x = right_scroll_rect.x + 4.0;
            let right_w = (right_scroll_rect.w - 8.0).max(240.0);
            self.bili_video_stage.right_scroll_rect = right_scroll_rect;

            r.push_clip(right_scroll_rect);
            let r_start_y = right_scroll_rect.y - self.bili_video_stage.right_scroll_y;
            let r_end_y = self.draw_bili_video_right_column_contents(
                r,
                right_x,
                r_start_y,
                right_w,
                right_scroll_rect,
                page_info.as_ref(),
                is_light,
            );
            r.pop_clip();

            right_content_h = r_end_y - r_start_y + 24.0;
            self.bili_video_stage.right_max_scroll_y =
                (right_content_h - right_scroll_rect.h).max(0.0);
            self.bili_video_stage.right_scroll_target_y = self
                .bili_video_stage
                .right_scroll_target_y
                .clamp(0.0, self.bili_video_stage.right_max_scroll_y);
            self.bili_video_stage.right_scroll_y = self
                .bili_video_stage
                .right_scroll_y
                .clamp(0.0, self.bili_video_stage.right_max_scroll_y);
            draw_bili_column_scrollbar(
                r,
                right_scroll_rect,
                self.bili_video_stage.right_scroll_y,
                self.bili_video_stage.right_max_scroll_y,
                right_content_h,
                self.bili_video_stage.right_scroll_active_t,
                right_scrolling_hot,
                is_light,
            );
        }

        // Subtle luminous edge scroll indicator when wheeling inside the right outer blank margin.
        if self.bili_video_stage.right_margin_flash_t > 0.01 {
            if let Some(rr) = right_scroll_rect_opt {
                let right_margin_w = win_rect.right() - rr.right();
                if right_margin_w >= 12.0 {
                    draw_bili_margin_edge_indicator(
                        r,
                        win_rect.right() - 8.5,
                        body_rect.y + 18.0,
                        (body_rect.h - 36.0).max(40.0),
                        self.bili_video_stage.right_scroll_y,
                        self.bili_video_stage.right_max_scroll_y,
                        rr.h,
                        right_content_h,
                        self.bili_video_stage.right_margin_flash_t,
                    );
                }
            } else {
                let right_margin_w = win_rect.right() - left_scroll_rect.right();
                if right_margin_w >= 12.0 {
                    draw_bili_margin_edge_indicator(
                        r,
                        win_rect.right() - 8.5,
                        body_rect.y + 18.0,
                        (body_rect.h - 36.0).max(40.0),
                        left_sb_scroll_y,
                        left_sb_max_y,
                        left_scroll_rect.h,
                        left_content_h,
                        self.bili_video_stage.right_margin_flash_t,
                    );
                }
            }
        }

        // Exterior Portrait 50px Action Dock (outside video frame so subtitles are never overlapped)
        if let Some(dock_r) = dock_rect_opt {
            self.draw_bili_portrait_action_dock(r, dock_r, page_info.as_ref(), is_light, mx, my);
        }

        if pushed_cols {
            r.pop_layer();
        }

        // 2.5 For full-bleed Portrait (`y = 0..win_h`), draw the split top-bar side strips BEFORE
        // the center video so the portrait frame extends seamlessly from top to bottom edge!
        if portrait_full_bleed {
            // It shows the title, so it needs the page info back for a moment.
            std::mem::swap(&mut self.bili_video_stage.page_info, &mut page_info);
            self.draw_bili_video_windowed_top_bar(
                r,
                win_rect,
                top_h,
                status,
                Some((drawn_player_r.x, drawn_player_r.right())),
            );
            std::mem::swap(&mut self.bili_video_stage.page_info, &mut page_info);
        }

        // 3. Video Player surface (docked, gliding, or floating PiP). Drawn with ZERO active
        // clips/layers on the DC stack so `draw_danmaku_batch` sprite baking is 100% safe!
        self.bili_video_stage.player_rect = drawn_player_r;
        if pip_t > 0.02 {
            r.draw_soft_cover_shadow(
                drawn_player_r,
                player_rad,
                8.0 * pip_t,
                16.0 * pip_t,
                0.34 * pip_t,
            );
        }
        r.fill_rounded_rect(drawn_player_r, player_rad, Color::rgb(10, 12, 16));
        let video_clip_bounds = if portrait_full_bleed {
            win_rect
        } else {
            body_rect
        };
        let dm_clip_rect =
            intersect_rect(drawn_player_r, video_clip_bounds).unwrap_or(RectF::default());
        let defer_dm_rebuild = self.bili_video_stage.has_active_player_layout_anim();
        let dm_layout_rect = self.bili_video_stage.target_player_rect;
        let (fit_rect, sponsor_hits) = self.draw_bili_video_frame_and_danmaku(
            r,
            drawn_player_r,
            dm_clip_rect,
            dm_layout_rect,
            layout.base_player_h,
            defer_dm_rebuild,
            player_rad,
            status,
            frame_opt,
            switching_lbl,
            skip_bg_fill,
            glass_off,
        );
        let border_col = if pip_t > 0.02 {
            if is_light {
                Color::rgba(15, 23, 42, 0.16 + 0.08 * pip_t)
            } else {
                Color::rgba(255, 255, 255, 0.14 + 0.10 * pip_t)
            }
        } else {
            bili_border(is_light)
        };
        r.stroke_rounded_rect(drawn_player_r, player_rad, border_col, 1.0);

        let player_bar_a = self.bili_video_stage.hud_alpha.clamp(0.0, 1.0);

        if pip_t > 0.5 && aspect_class != BiliVideoAspectClass::Portrait {
            self.draw_bili_pip_overlay_chrome(r, drawn_player_r, player_bar_a, is_playing);
            for (rect, action) in sponsor_hits {
                self.hit_regions.push(HitRegion { rect, action });
            }
        } else {
            let bar_h = 46.0f32;
            let mut mute_badge = None;
            if self.bili_player_volume() <= 0.005 {
                let label = ui_label("当前已静音 · 点击恢复");
                let badge_w = r.measure_single_line_text_width(&label, 10.8, 500).ceil() + 20.0;
                let mute_r = RectF::new(
                    drawn_player_r.x + 12.0,
                    drawn_player_r.bottom() - bar_h * player_bar_a - 34.0,
                    badge_w.max(128.0),
                    26.0,
                );
                let hov_t = self.eval_hover_alpha(
                    fnv1a_hover_key("bv_hud", "mute_badge"),
                    mute_r.contains(mx, my),
                );
                r.fill_rounded_rect(mute_r, 6.0, Color::rgba(14, 16, 22, 0.78 + 0.12 * hov_t));
                r.stroke_rounded_rect(
                    mute_r,
                    6.0,
                    Color::rgba(255, 255, 255, 0.14 + 0.14 * hov_t),
                    0.8,
                );
                r.draw_text_raw(
                    &label,
                    mute_r,
                    10.8,
                    500,
                    Color::rgba(245, 245, 247, 0.94),
                    TextAlign::Center,
                    true,
                    false,
                );
                mute_badge = Some(mute_r);
            }

            let click_reserve = if player_bar_a > 0.02 { bar_h } else { 0.0 };
            let video_click_r = RectF::new(
                fit_rect.x,
                fit_rect.y,
                fit_rect.w,
                (fit_rect.h - click_reserve).max(40.0),
            );
            // Swallow clicks over the player frame before interactive child buttons so comments
            // underneath during a transition never receive stray clicks.
            if aspect_class != BiliVideoAspectClass::Portrait {
                if let Some(cr) = intersect_rect(video_click_r, video_clip_bounds) {
                    self.hit_regions.push(HitRegion {
                        rect: cr,
                        action: UiAction::TogglePlayPause,
                    });
                }
            }
            if let Some(rect) = mute_badge.and_then(|rc| intersect_rect(rc, video_clip_bounds)) {
                self.hit_regions.push(HitRegion {
                    rect,
                    action: UiAction::ToggleBiliMute,
                });
            }
            for (rect, action) in sponsor_hits {
                self.hit_regions.push(HitRegion { rect, action });
            }

            if aspect_class == BiliVideoAspectClass::Portrait {
                self.draw_bili_portrait_stage_chrome(
                    r,
                    drawn_player_r,
                    bar_h,
                    player_bar_a,
                    dock_rect_opt.is_some(),
                    page_info.as_ref(),
                    mx,
                    my,
                );
            }

            if player_bar_a > 0.02 {
                let bar_r = RectF::new(
                    drawn_player_r.x,
                    drawn_player_r.bottom() - bar_h,
                    drawn_player_r.w,
                    bar_h,
                );
                if bar_r.bottom() > video_clip_bounds.y + 4.0 {
                    // As high as the time bubble of the seek bar.
                    let pushed = player_bar_a < 0.995
                        && r.push_opacity_layer(
                            RectF::new(bar_r.x, bar_r.y - 40.0, bar_r.w, bar_r.h + 40.0),
                            player_bar_a,
                        );
                    self.draw_bili_video_embedded_bar(r, bar_r, player_bar_a, is_playing);
                    if pushed {
                        r.pop_layer();
                    }
                }
            }
        }

        // 4. Slim 44px Top Header Bar drawn LAST among base layers (when not full-bleed Portrait)
        // so upward-scrolling docked players and swiped narrow portrait videos tuck cleanly beneath!
        // It shows the title, so the page info goes back first.
        self.bili_video_stage.page_info = page_info;
        self.bili_video_stage.comments = comments_snap;
        if !portrait_full_bleed {
            self.draw_bili_video_windowed_top_bar(r, win_rect, top_h, status, None);
        }

        // Infinite-scroll auto-fetch when scrolled within 320 DIP of the bottom of the comments column.
        if self.bili_video_stage.comments_has_more
            && !self.bili_video_stage.comments_loading
            && !self.bili_video_stage.comments_loading_more
            && self.bili_video_stage.comments_more_error.is_none()
            && !self.bili_video_stage.comments.is_empty()
            && self.bili_video_stage.left_max_scroll_y > 0.0
            && (self.bili_video_stage.left_max_scroll_y
                - self.bili_video_stage.left_scroll_target_y)
                <= 320.0
        {
            self.dispatch_bili_video_comments_more();
        }
    }

    /// Compact floating Picture-in-Picture chrome (expand-to-dock button + slim 34px bar).
    fn draw_bili_pip_overlay_chrome(
        &mut self,
        r: &mut D2DRenderer,
        player_r: RectF,
        hud_a: f32,
        is_playing: bool,
    ) {
        let (mx, my) = self.mouse_pos;
        self.hit_regions.push(HitRegion {
            rect: player_r,
            action: UiAction::SwallowClick,
        });
        let bar_h = 34.0f32;
        let click_reserve = if hud_a > 0.02 { bar_h } else { 0.0 };
        self.hit_regions.push(HitRegion {
            rect: RectF::new(
                player_r.x,
                player_r.y,
                player_r.w,
                (player_r.h - click_reserve).max(24.0),
            ),
            action: UiAction::TogglePlayPause,
        });

        // Top-right 26x26 expand-to-dock button (subtle when idle, full opacity on hover/HUD)
        let exp_r = RectF::new(player_r.right() - 34.0, player_r.y + 8.0, 26.0, 26.0);
        let exp_t = self.eval_hover_alpha(fnv1a_hover_key("bv_pip", "expand"), exp_r.contains(mx, my));
        let exp_a = 0.42 + 0.58 * hud_a.max(exp_t);
        r.fill_circle(
            exp_r.center_x(),
            exp_r.center_y(),
            13.0,
            Color::rgba(14, 16, 22, (0.72 + 0.18 * exp_t) * exp_a),
        );
        r.stroke_circle(
            exp_r.center_x(),
            exp_r.center_y(),
            13.0,
            Color::rgba(255, 255, 255, (0.18 + 0.16 * exp_t) * exp_a),
            0.9,
        );
        r.draw_icon(SfIcon::ExpandWindow, exp_r.inset(6.5, 6.5), HUD_FG.with_alpha(exp_a));
        self.hit_regions.push(HitRegion {
            rect: exp_r,
            action: UiAction::ExpandBiliPiP,
        });

        if hud_a <= 0.02 {
            return;
        }
        let bar_r = RectF::new(player_r.x, player_r.bottom() - bar_h, player_r.w, bar_h);
        // As high as the time bubble of the seek bar.
        let pushed = hud_a < 0.995
            && r.push_opacity_layer(
                RectF::new(bar_r.x, bar_r.y - 40.0, bar_r.w, bar_r.h + 40.0),
                hud_a,
            );
        r.fill_linear_gradient_rect(
            RectF::new(bar_r.x, bar_r.y - 10.0, bar_r.w, bar_r.h + 10.0),
            0.0,
            bar_r.x,
            bar_r.y - 10.0,
            bar_r.x,
            bar_r.bottom(),
            Color::rgba(8, 10, 14, 0.0),
            Color::rgba(8, 10, 14, 0.88),
        );
        self.hit_regions.push(HitRegion {
            rect: bar_r,
            action: UiAction::SwallowClick,
        });

        // Before the buttons, which lie close below and keep their whole area.
        let seek = RectF::new(bar_r.x + 8.0, bar_r.y + 3.0, (bar_r.w - 16.0).max(40.0), 3.0);
        self.draw_bili_seek_bar(r, seek, player_r);

        let cy = bar_r.y + 20.0;
        let btn = |x: f32| RectF::new(x, cy - 11.0, 22.0, 22.0);
        let play_r = btn(bar_r.x + 8.0);
        let play_icon = if is_playing { SfIcon::Pause } else { SfIcon::Play };
        self.draw_bili_hud_button(r, play_r, "pip_play", play_icon, 5.0, None, UiAction::TogglePlayPause);
        r.draw_mono_text(
            &format_bili_duration(self.smtc.position_sec),
            RectF::new(play_r.right() + 5.0, cy - 7.0, 52.0, 14.0),
            10.4,
            500,
            Color::rgba(240, 242, 248, 0.88),
            TextAlign::Left,
            true,
        );

        let fs_r = btn(bar_r.right() - 30.0);
        let fs_icon = SfIcon::FullscreenEnter;
        self.draw_bili_hud_button(r, fs_r, "pip_fullscreen", fs_icon, 5.0, None, UiAction::ToggleFullscreen);
        self.draw_bili_volume_menu_button(r, btn(fs_r.x - 26.0), "pip_volume", 5.0);
        if pushed {
            r.pop_layer();
        }
    }

    /// Dedicated 50px exterior vertical action dock placed directly right of the Portrait video
    /// frame so Up/Down/Like/Coin/Star/Share NEVER overlap burned-in subtitles or captions.
    fn draw_bili_portrait_action_dock(
        &mut self,
        r: &mut D2DRenderer,
        dock_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        mx: f32,
        my: f32,
    ) {
        let btn_sz = 38.0f32;
        let rail_x = dock_r.center_x() - btn_sz * 0.5;
        let total_h = (btn_sz + 8.0) * 2.0 + 10.0 + (btn_sz + 20.0) * 4.0;
        let mut rail_y = (dock_r.bottom() - total_h - 14.0).max(dock_r.y + 12.0);

        for (icon, step) in [(SfIcon::ChevronUp, -1i32), (SfIcon::ChevronDown, 1i32)] {
            let br = RectF::new(rail_x, rail_y, btn_sz, btn_sz);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("bv_dock", "") ^ icon as u64,
                br.contains(mx, my),
            );
            r.fill_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                bili_pill_bg(is_light).lerp(bili_pill_hover(is_light), hov_t),
            );
            r.stroke_circle(br.center_x(), br.center_y(), btn_sz * 0.5, bili_border(is_light), 0.9);
            r.draw_icon(icon, br.inset(11.0, 11.0), bili_text_primary(is_light));
            self.hit_regions.push(HitRegion {
                rect: br,
                action: UiAction::BiliPortraitStepVideo(step),
            });
            rail_y += btn_sz + 8.0;
        }
        rail_y += 10.0;

        let like_lbl = info_opt
            .map(|p| p.like)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "点赞".to_string());
        let coin_lbl = info_opt
            .map(|p| p.coin)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "投币".to_string());
        let fav_lbl = info_opt
            .map(|p| p.favorite)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "收藏".to_string());
        let share_lbl = info_opt
            .map(|p| p.share)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "分享".to_string());

        let rail_items: [(Option<SfIcon>, &str, &str, bool, UiAction); 4] = [
            (
                Some(if self.bili_video_stage.liked {
                    SfIcon::ThumbUpFilled
                } else {
                    SfIcon::ThumbUp
                }),
                "",
                &like_lbl,
                self.bili_video_stage.liked,
                UiAction::ToggleBiliVideoLike,
            ),
            (
                None,
                "币",
                &coin_lbl,
                self.bili_video_stage.coined == Some(true),
                UiAction::CoinBiliVideo,
            ),
            (
                Some(SfIcon::Star),
                "",
                &fav_lbl,
                self.bili_video_stage.is_favored,
                UiAction::ToggleBiliVideoFavorite,
            ),
            (
                Some(SfIcon::Share),
                "",
                &share_lbl,
                false,
                UiAction::ShareBiliVideo,
            ),
        ];

        for (idx, (icon_opt, glyph, lbl, active, act)) in rail_items.into_iter().enumerate() {
            if rail_y + btn_sz + 14.0 > dock_r.bottom() + 4.0 {
                break;
            }
            let br = RectF::new(rail_x, rail_y, btn_sz, btn_sz);
            let id = fnv1a_hover_key("bv_dock", "act") ^ (idx as u64 + 1);
            let hov_t = self.eval_hover_alpha(id, br.contains(mx, my));
            let on_t = self.eval_bili_slide(!id, if active { 1.0 } else { 0.0 }, 0.01);
            r.fill_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                bili_pill_bg(is_light)
                    .lerp(bili_pill_hover(is_light), hov_t)
                    .lerp(BILI_PINK.with_alpha(if is_light { 0.16 } else { 0.28 }), on_t),
            );
            r.stroke_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                bili_border(is_light).lerp(BILI_PINK.with_alpha(0.42), on_t),
                0.9,
            );
            let fg = bili_text_primary(is_light).lerp(bili_pink_text(is_light), on_t);
            if let Some(ic) = icon_opt {
                let inset = 10.0 - if active { pop_scale(on_t) * 3.0 } else { 0.0 };
                r.draw_icon(ic, br.inset(inset, inset), fg);
            } else {
                r.draw_text(
                    &ui_label(glyph),
                    br,
                    14.0,
                    700,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            r.draw_text(
                &ui_label(lbl),
                RectF::new(dock_r.x - 4.0, br.bottom() + 2.0, dock_r.w + 8.0, 15.0),
                10.4,
                if active { 600 } else { 500 },
                bili_text_secondary(is_light).lerp(bili_pink_text(is_light), on_t),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: RectF::new(dock_r.x, br.y, dock_r.w, btn_sz + 16.0),
                action: act,
            });
            rail_y += btn_sz + 20.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_portrait_stage_chrome(
        &mut self,
        r: &mut D2DRenderer,
        player_r: RectF,
        bar_h: f32,
        player_bar_a: f32,
        has_exterior_dock: bool,
        info_opt: Option<&BiliVideoPageInfo>,
        mx: f32,
        my: f32,
    ) {
        // 1. Top-right wheel-mode toggle pill (`滑动切视频` / `滚轮调音量`), faded with `player_bar_a`
        // so it disappears cleanly during playback and never overlaps top scrolling danmaku.
        let vol_mode = self.settings.bili_portrait_scroll_volume;
        let mode_lbl = if vol_mode { "滚轮调音量" } else { "滑动切视频" };
        let pill_w =
            (r.measure_single_line_text_width(&ui_label(mode_lbl), 11.4, 600) + 26.0).clamp(90.0, 170.0);
        let pill_r = RectF::new(player_r.right() - pill_w - 12.0, player_r.y + 12.0, pill_w, 26.0);
        if player_bar_a > 0.02 {
            let pill_hov = player_bar_a > 0.25 && pill_r.contains(mx, my);
            r.fill_rounded_rect(
                pill_r,
                13.0,
                if vol_mode {
                    BILI_BLUE.with_alpha((if pill_hov { 0.42 } else { 0.30 }) * player_bar_a)
                } else {
                    Color::rgba(14, 16, 22, (if pill_hov { 0.84 } else { 0.68 }) * player_bar_a)
                },
            );
            r.stroke_rounded_rect(
                pill_r,
                13.0,
                if vol_mode {
                    BILI_BLUE.with_alpha(0.65 * player_bar_a)
                } else {
                    Color::rgba(255, 255, 255, 0.20 * player_bar_a)
                },
                0.9,
            );
            r.draw_text(
                mode_lbl,
                pill_r,
                11.4,
                600,
                Color::rgba(248, 249, 252, player_bar_a),
                TextAlign::Center,
                true,
                false,
            );
            if player_bar_a > 0.25 {
                self.hit_regions.push(HitRegion {
                    rect: pill_r,
                    action: UiAction::ToggleBiliPortraitScrollMode,
                });
            }
        }

        let eff_bar_h = bar_h * player_bar_a;

        // 2. Vertical drag threshold hint pill (TikTok / Douyin feel)
        if let Some(ActiveDrag::BiliPortraitSwipe { start_y, cur_y, dragged }) = self.active_drag {
            if dragged {
                let dy = cur_y - start_y;
                if dy.abs() > 16.0 {
                    let ready = dy.abs() >= 68.0;
                    let hint = if dy > 0.0 {
                        "松开切换上一个"
                    } else {
                        "松开切换下一个"
                    };
                    let hw = (r.measure_single_line_text_width(&ui_label(hint), 12.0, 600) + 28.0)
                        .clamp(112.0, 220.0);
                    let hy = if dy > 0.0 {
                        player_r.y + 48.0
                    } else {
                        player_r.bottom() - eff_bar_h - 46.0
                    };
                    let hr = RectF::new(player_r.center_x() - hw * 0.5, hy, hw, 28.0);
                    r.fill_rounded_rect(
                        hr,
                        14.0,
                        if ready {
                            BILI_PINK.with_alpha(0.88)
                        } else {
                            Color::rgba(14, 16, 22, 0.78)
                        },
                    );
                    r.draw_text(
                        hint,
                        hr,
                        12.0,
                        600,
                        Color::rgb(255, 255, 255),
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
            }
        }

        // 3. Bottom-left UP author & title overlay smoothly tracking `bar_h * player_bar_a`
        let rail_x = player_r.right() - 50.0;
        let up_name = info_opt
            .map(|p| p.owner_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.smtc.artist.clone());
        let up_mid = info_opt.map(|p| p.owner_mid).unwrap_or(0);
        let up_face = info_opt.and_then(|p| p.owner_face.as_deref());
        let title_str = info_opt
            .map(|p| p.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.smtc.title)
            .to_string();
        let cap_x = player_r.x + 14.0;
        let cap_w = if has_exterior_dock {
            (player_r.w - 28.0).max(120.0)
        } else {
            (rail_x - cap_x - 10.0).max(120.0)
        };
        let cap_bot = player_r.bottom() - eff_bar_h - 10.0;

        // Subtle legibility scrim behind caption
        r.fill_linear_gradient_rect(
            RectF::new(player_r.x, cap_bot - 96.0, player_r.w, 106.0),
            0.0,
            player_r.x,
            cap_bot - 96.0,
            player_r.x,
            cap_bot + 10.0,
            Color::rgba(8, 10, 14, 0.0),
            Color::rgba(8, 10, 14, 0.62),
        );

        let title_h = r
            .measure_wrapped_text_height_raw(&title_str, cap_w, 12.8, 500)
            .clamp(18.0, 36.0);
        let title_y = cap_bot - title_h;
        r.draw_text_wrapped_ellipsis(
            &title_str,
            RectF::new(cap_x, title_y, cap_w, title_h),
            12.8,
            500,
            Color::rgba(250, 250, 252, 0.94),
            TextAlign::Left,
        );

        let av_y = title_y - 34.0;
        let av_r = RectF::new(cap_x, av_y, 26.0, 26.0);
        self.draw_bili_stage_avatar_circle(r, av_r, up_face, &up_name, BILI_PINK, 96);
        let name_x = av_r.right() + 8.0;
        let follow_w = follow_button_width(r, 10.8).max(56.0);
        let name_w = (cap_w - 34.0 - follow_w - 8.0).max(48.0);
        r.draw_text_raw(
            &format!("@{up_name}"),
            RectF::new(name_x, av_y + 3.0, name_w, 20.0),
            13.0,
            700,
            Color::rgb(255, 255, 255),
            TextAlign::Left,
            true,
            false,
        );
        if up_mid > 0 {
            self.hit_regions.push(HitRegion {
                rect: RectF::new(cap_x, av_y, name_x + name_w - cap_x, 26.0),
                action: UiAction::Navigate(PageRoute::ContainerDetail {
                    kind: "bili-up".to_string(),
                    id: up_mid.to_string(),
                    title_hint: up_name.clone(),
                }),
            });
            let fr = RectF::new(name_x + name_w + 6.0, av_y + 2.0, follow_w, 22.0);
            self.draw_bili_follow_button(
                r,
                fr,
                Some(fr.inset(-2.0, -3.0)),
                10.8,
                (Color::rgba(255, 255, 255, 0.20), Color::rgba(255, 255, 255, 0.78)),
            );
        }

        if has_exterior_dock {
            return;
        }

        // 4. Narrow-window fallback interior action rail (only when `< 960px` has no exterior dock)
        let btn_sz = 36.0f32;
        let mut rail_y = (player_r.bottom() - eff_bar_h - 318.0).max(pill_r.bottom() + 10.0);

        for (icon, step) in [(SfIcon::ChevronUp, -1i32), (SfIcon::ChevronDown, 1i32)] {
            let br = RectF::new(rail_x, rail_y, btn_sz, btn_sz);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("bv_rail", "") ^ icon as u64,
                br.contains(mx, my),
            );
            r.fill_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                Color::rgba(14, 16, 22, 0.58 + 0.24 * hov_t),
            );
            r.stroke_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                Color::rgba(255, 255, 255, 0.16),
                0.8,
            );
            r.draw_icon(icon, br.inset(10.5, 10.5), Color::rgb(248, 249, 252));
            self.hit_regions.push(HitRegion {
                rect: br,
                action: UiAction::BiliPortraitStepVideo(step),
            });
            rail_y += btn_sz + 8.0;
        }
        rail_y += 6.0;

        let like_lbl = info_opt
            .map(|p| p.like)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "点赞".to_string());
        let coin_lbl = info_opt
            .map(|p| p.coin)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "投币".to_string());
        let fav_lbl = info_opt
            .map(|p| p.favorite)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "收藏".to_string());
        let share_lbl = info_opt
            .map(|p| p.share)
            .filter(|&n| n > 0)
            .map(format_bili_count)
            .unwrap_or_else(|| "分享".to_string());

        let rail_items: [(Option<SfIcon>, &str, &str, bool, UiAction); 4] = [
            (
                Some(if self.bili_video_stage.liked {
                    SfIcon::ThumbUpFilled
                } else {
                    SfIcon::ThumbUp
                }),
                "",
                &like_lbl,
                self.bili_video_stage.liked,
                UiAction::ToggleBiliVideoLike,
            ),
            (
                None,
                "币",
                &coin_lbl,
                self.bili_video_stage.coined == Some(true),
                UiAction::CoinBiliVideo,
            ),
            (
                Some(SfIcon::Star),
                "",
                &fav_lbl,
                self.bili_video_stage.is_favored,
                UiAction::ToggleBiliVideoFavorite,
            ),
            (
                Some(SfIcon::Share),
                "",
                &share_lbl,
                false,
                UiAction::ShareBiliVideo,
            ),
        ];

        for (idx, (icon_opt, glyph, lbl, active, act)) in rail_items.into_iter().enumerate() {
            if rail_y + 46.0 > player_r.bottom() - eff_bar_h - 4.0 {
                break;
            }
            let br = RectF::new(rail_x, rail_y, btn_sz, btn_sz);
            let id = fnv1a_hover_key("bv_rail", "act") ^ (idx as u64 + 1);
            let hov_t = self.eval_hover_alpha(id, br.contains(mx, my));
            let on_t = self.eval_bili_slide(!id, if active { 1.0 } else { 0.0 }, 0.01);
            r.fill_circle(
                br.center_x(),
                br.center_y(),
                btn_sz * 0.5,
                Color::rgba(14, 16, 22, 0.58 + 0.24 * hov_t).lerp(BILI_PINK.with_alpha(0.36), on_t),
            );
            let fg = Color::rgb(248, 249, 252).lerp(BILI_PINK, on_t);
            if let Some(ic) = icon_opt {
                let inset = 9.5 - if active { pop_scale(on_t) * 3.0 } else { 0.0 };
                r.draw_icon(ic, br.inset(inset, inset), fg);
            } else {
                r.draw_text(
                    &ui_label(glyph),
                    br,
                    13.5,
                    700,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            r.draw_text(
                &ui_label(lbl),
                RectF::new(rail_x - 8.0, br.bottom() + 1.0, btn_sz + 16.0, 14.0),
                10.2,
                600,
                Color::rgba(255, 255, 255, 0.94),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: RectF::new(rail_x - 4.0, br.y, btn_sz + 8.0, btn_sz + 14.0),
                action: act,
            });
            rail_y += btn_sz + 17.0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_portrait_left_comments_column(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        comments: &[SongCommentItem],
        is_light: bool,
    ) -> f32 {
        // Compact inline Danmaku input bar at top of left column
        self.draw_bili_danmaku_input(r, RectF::new(x0, y, w, 30.0), clip_r, 11.8, is_light);
        y += 40.0;

        self.draw_bili_comments_section(r, x0, y, w, clip_r, info_opt, comments, is_light)
    }

    /// Field for a new danmaku with its send button.
    fn draw_bili_danmaku_input(
        &mut self,
        r: &mut D2DRenderer,
        bar_r: RectF,
        clip_r: RectF,
        size: f32,
        is_light: bool,
    ) {
        let sending = self.bili_video_stage.danmaku_sending;
        let send = ui_label("发送");
        let send_w = (r.measure_single_line_text_width(&send, size - 0.4, 600) + 26.0).max(52.0);
        let rad = bar_r.h * 0.5;
        let input_r = RectF::new(bar_r.x, bar_r.y, (bar_r.w - send_w - 6.0).max(80.0), bar_r.h);
        let send_r = RectF::new(input_r.right() + 6.0, bar_r.y, send_w, bar_r.h);
        let focused = self.bili_video_stage.danmaku_focused;
        let focus_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page", "danmaku_focus"),
            if focused { 1.0 } else { 0.0 },
            0.01,
        );
        r.fill_rounded_rect(input_r, rad, bili_pill_bg(is_light));
        r.stroke_rounded_rect(
            input_r,
            rad,
            bili_border(is_light).lerp(BILI_PINK, focus_t),
            1.0 + 0.4 * focus_t,
        );
        let text_r = input_r.inset(12.0, 0.0);
        r.push_clip(text_r);
        let empty = self.bili_video_stage.danmaku_input.is_empty();
        if focused {
            self.draw_focused_text_field(
                r,
                TextFieldId::Danmaku,
                text_r,
                FieldTextStyle {
                    size,
                    weight: 400,
                    color: bili_text_primary(is_light),
                    accent: BILI_PINK,
                    mono: false,
                },
            );
        } else if !empty {
            r.draw_text_raw(
                &self.bili_video_stage.danmaku_input,
                text_r,
                size,
                400,
                bili_text_primary(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
        if empty {
            r.draw_text(
                "点我发弹幕",
                text_r,
                size,
                400,
                bili_text_muted(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.pop_clip();
        if let Some(rect) = intersect_rect(input_r, clip_r) {
            self.bili_video_stage.danmaku_input_rect = rect;
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::FocusBiliDanmakuInput,
            });
        }

        // Pink as soon as there is something to send.
        let ready = !self.bili_video_stage.danmaku_input.trim().is_empty() && !sending;
        let ready_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page", "danmaku_ready"),
            if ready { 1.0 } else { 0.0 },
            0.01,
        );
        let hit = intersect_rect(send_r, clip_r);
        let hov = hit.is_some_and(|h| h.contains(self.mouse_pos.0, self.mouse_pos.1));
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_page", "danmaku_send"), hov);
        let bg = bili_pill_bg(is_light)
            .lerp(bili_pill_hover(is_light), hov_t)
            .lerp(BILI_PINK.lerp(Color::rgb(255, 255, 255), 0.12 * hov_t), ready_t);
        r.fill_rounded_rect(send_r, rad, bg);
        if sending {
            r.draw_loading_spinner(send_r.center_x(), send_r.center_y(), 6.5, self.spinner_phase, BILI_PINK);
        } else {
            r.draw_text_raw(
                &send,
                send_r,
                size - 0.4,
                600,
                bili_text_secondary(is_light).lerp(Color::rgb(255, 255, 255), ready_t),
                TextAlign::Center,
                true,
                false,
            );
        }
        if let Some(rect) = hit {
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::SubmitBiliDanmaku,
            });
        }
    }

    /// Follow button of the uploader. It fills with pink while they are not followed yet.
    fn draw_bili_follow_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        hit: Option<RectF>,
        size: f32,
        (followed_bg, followed_fg): (Color, Color),
    ) {
        let on = self.bili_video_stage.followed_up;
        let on_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page", "follow_on"),
            if on { 1.0 } else { 0.0 },
            0.01,
        );
        let hov = hit.is_some_and(|h| h.contains(self.mouse_pos.0, self.mouse_pos.1));
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_page", "follow"), hov);
        let white = Color::rgb(255, 255, 255);
        let bg = BILI_PINK.lerp(followed_bg, on_t).lerp(white, 0.14 * hov_t);
        r.fill_rounded_rect(rect, rect.h * 0.5, bg);
        r.draw_text(
            &ui_label(if on { "已关注" } else { "+ 关注" }),
            rect.inset(3.0, 0.0),
            size,
            600,
            white.lerp(followed_fg, on_t),
            TextAlign::Center,
            true,
            false,
        );
        if let Some(rect) = hit {
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::ToggleBiliFollowUp,
            });
        }
    }

    fn draw_bili_video_windowed_top_bar(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        top_h: f32,
        status: &BiliVideoStatus,
        video_cutout: Option<(f32, f32)>,
    ) {
        let is_light = Theme::is_light();
        let (mx, my) = self.mouse_pos;
        let top_rect = RectF::new(win_rect.x, win_rect.y, win_rect.w, top_h);
        if let Some((raw_vx0, raw_vx1)) = video_cutout {
            let vx0 = raw_vx0.clamp(win_rect.x, win_rect.right());
            let vx1 = raw_vx1.clamp(vx0, win_rect.right());
            if vx0 > win_rect.x + 1.0 {
                let left_bar = RectF::new(win_rect.x, win_rect.y, vx0 - win_rect.x, top_h);
                r.fill_rect(left_bar, bili_surface(is_light));
                r.draw_line(
                    left_bar.x,
                    left_bar.bottom(),
                    left_bar.right(),
                    left_bar.bottom(),
                    bili_border(is_light),
                    1.0,
                );
            }
            if win_rect.right() > vx1 + 1.0 {
                let right_bar = RectF::new(vx1, win_rect.y, win_rect.right() - vx1, top_h);
                r.fill_rect(right_bar, bili_surface(is_light));
                r.draw_line(
                    right_bar.x,
                    right_bar.bottom(),
                    right_bar.right(),
                    right_bar.bottom(),
                    bili_border(is_light),
                    1.0,
                );
            }
        } else {
            r.fill_rect(top_rect, bili_surface(is_light));
            r.draw_line(
                top_rect.x,
                top_rect.bottom(),
                top_rect.right(),
                top_rect.bottom(),
                bili_border(is_light),
                1.0,
            );
        }

        let back = ui_label("返回");
        let back_w = (r.measure_single_line_text_width(&back, 12.5, 600) + 42.0).max(72.0);
        let back_r = RectF::new(win_rect.x + 16.0, win_rect.y + 8.0, back_w, 28.0);
        self.draw_bili_page_pill(
            r,
            back_r,
            top_rect,
            "back",
            Some(SfIcon::ChevronLeft),
            &back,
            12.5,
            false,
            UiAction::CloseBiliVideoStage,
        );

        // Right cluster (Window Min/Max/Close + Fullscreen + 纯音频 + 弹幕 + Quality badge)
        let mut rx = win_rect.right() - 14.0;
        let wbtn_sz = 28.0f32;
        for (icon, action) in [
            (SfIcon::WinClose, UiAction::WindowClose),
            (
                if self.is_window_maximized {
                    SfIcon::WinRestore
                } else {
                    SfIcon::WinMaximize
                },
                UiAction::WindowToggleMaximize,
            ),
            (SfIcon::WinMinimize, UiAction::WindowMinimize),
        ] {
            let br = RectF::new(rx - wbtn_sz, win_rect.y + 8.0, wbtn_sz, wbtn_sz);
            let closes = matches!(action, UiAction::WindowClose);
            let t = self.eval_hover_alpha(
                fnv1a_hover_key("bv_win", "") ^ icon as u64,
                br.contains(mx, my),
            );
            if t > 0.01 {
                let bg = if closes {
                    Color::rgba(232, 17, 35, 0.88)
                } else {
                    bili_pill_hover(is_light)
                };
                r.fill_circle(br.center_x(), br.center_y(), wbtn_sz * 0.5, bg.with_alpha(bg.a * t));
            }
            let fg = bili_text_primary(is_light);
            let fg = if closes { fg.lerp(Color::rgb(255, 255, 255), t) } else { fg };
            r.draw_icon(icon, br.inset(8.5, 8.5), fg);
            self.hit_regions.push(HitRegion { rect: br, action });
            rx = br.x - 4.0;
        }
        rx -= 6.0;

        let fs_r = RectF::new(rx - 28.0, win_rect.y + 8.0, 28.0, 28.0);
        self.draw_bili_page_pill(
            r,
            fs_r,
            top_rect,
            "fullscreen",
            Some(SfIcon::FullscreenEnter),
            "",
            12.0,
            false,
            UiAction::ToggleFullscreen,
        );
        rx = fs_r.x - 8.0;

        let right_min_x = video_cutout
            .map(|(_, vx1)| vx1.clamp(win_rect.x, win_rect.right()) + 8.0)
            .unwrap_or(back_r.right() + 220.0);
        let dm_on = self.bili_video_stage.danmaku_enabled;
        for (key, label, on, action) in [
            ("audio", "纯音频", false, UiAction::SwitchBiliVideoToLyrics),
            (
                "danmaku",
                if dm_on { "弹幕 开" } else { "弹幕 关" },
                dm_on,
                UiAction::ToggleBiliDanmaku,
            ),
        ] {
            let label = ui_label(label);
            let w = (r.measure_single_line_text_width(&label, 11.8, 600) + 24.0).max(62.0);
            let rect = RectF::new(rx - w, win_rect.y + 9.0, w, 26.0);
            // The video covers what reaches below it.
            if video_cutout.is_some() && rect.x < right_min_x {
                break;
            }
            self.draw_bili_page_pill(r, rect, top_rect, key, None, &label, 11.8, on, action);
            rx = rect.x - 8.0;
        }

        let right_space = video_cutout
            .map(|(_, vx1)| (win_rect.right() - vx1.clamp(win_rect.x, win_rect.right())).max(0.0))
            .unwrap_or(win_rect.w);

        if let BiliVideoStatus::Playing {
            width,
            height,
            codec,
            backend,
            fallback_note,
            ..
        } = status
        {
            if *height > 0 {
                let side = bilibili_api::video_short_side(*width, *height);
                let compact_q = if side == 2160 {
                    "4K".to_string()
                } else {
                    format!("{side}P")
                };
                let full_q =
                    format!("{side}P · {} · {}", codec.short_label(), backend.badge_label());
                let prefer_compact = video_cutout.is_some() && right_space < 448.0;
                let (q_txt, q_w) = if prefer_compact {
                    let w = (r.measure_single_line_text_width(&compact_q, 11.2, 600) + 16.0)
                        .clamp(46.0, 72.0);
                    (compact_q, w)
                } else {
                    let fw = (r.measure_single_line_text_width(&full_q, 11.2, 600) + 18.0)
                        .clamp(90.0, 200.0);
                    if video_cutout.is_some() && rx - fw < right_min_x {
                        let cw = (r.measure_single_line_text_width(&compact_q, 11.2, 600) + 16.0)
                            .clamp(46.0, 72.0);
                        (compact_q, cw)
                    } else {
                        (full_q, fw)
                    }
                };
                let fits_q = if video_cutout.is_some() {
                    rx - q_w >= right_min_x
                } else {
                    rx > right_min_x
                };
                if fits_q {
                    let q_r = RectF::new(rx - q_w, win_rect.y + 9.0, q_w, 26.0);
                    let col = if backend.is_hardware() {
                        BILI_BLUE
                    } else {
                        BILI_PINK
                    };
                    r.fill_rounded_rect(q_r, 13.0, col.with_alpha(0.14));
                    r.draw_text(
                        &q_txt,
                        q_r,
                        11.2,
                        600,
                        if backend.is_hardware() {
                            bili_blue_text(is_light)
                        } else {
                            bili_pink_text(is_light)
                        },
                        TextAlign::Center,
                        true,
                        false,
                    );
                    rx = q_r.x - 8.0;
                    if let Some(note) = fallback_note {
                        let nw = (r.measure_single_line_text_width(note, 10.6, 500) + 14.0)
                            .clamp(68.0, 180.0);
                        let fits_note = if video_cutout.is_some() {
                            rx - nw >= right_min_x
                        } else {
                            rx > right_min_x
                        };
                        if fits_note {
                            let nr = RectF::new(rx - nw, win_rect.y + 9.0, nw, 26.0);
                            r.fill_rounded_rect(nr, 13.0, Color::rgba(255, 196, 88, 0.16));
                            r.draw_text(
                                note,
                                nr,
                                10.6,
                                500,
                                Color::rgb(212, 136, 6),
                                TextAlign::Center,
                                true,
                                false,
                            );
                            rx = nr.x - 8.0;
                        }
                    }
                }
            }
        }

        let title_x = back_r.right() + 12.0;
        let title_w = match video_cutout {
            Some((vx0, _)) => vx0.clamp(win_rect.x, win_rect.right()) - 10.0 - title_x,
            None => rx - title_x - 8.0,
        };
        let title_text = self
            .bili_video_stage
            .page_info
            .as_ref()
            .map(|p| p.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.smtc.title);
        if title_w >= 40.0 {
            r.draw_text_raw(
                title_text,
                RectF::new(title_x, win_rect.y, title_w, top_h),
                13.6,
                600,
                bili_text_primary(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
    }

    fn draw_bili_video_embedded_bar(
        &mut self,
        r: &mut D2DRenderer,
        bar_r: RectF,
        alpha: f32,
        is_playing: bool,
    ) {
        r.fill_linear_gradient_rect(
            RectF::new(bar_r.x, bar_r.y - 16.0, bar_r.w, bar_r.h + 16.0),
            0.0,
            bar_r.x,
            bar_r.y - 16.0,
            bar_r.x,
            bar_r.bottom(),
            Color::rgba(8, 10, 14, 0.0),
            Color::rgba(8, 10, 14, 0.88 * alpha),
        );
        self.hit_regions.push(HitRegion {
            rect: bar_r,
            action: UiAction::SwallowClick,
        });
        let m = if bar_r.w < 480.0 { &HudMetrics::COMPACT } else { &HudMetrics::WINDOW };
        self.draw_bili_player_controls(r, bar_r, bar_r.y + 27.0, m, is_playing);
        // After the buttons, so its bubble lies above them.
        let seek = RectF::new(bar_r.x + m.pad, bar_r.y + 4.0, (bar_r.w - m.pad * 2.0).max(80.0), 3.5);
        self.draw_bili_seek_bar(r, seek, bar_r);
    }

    /// Everything on the control bar below the seek bar. What does not fit is left out, the least
    /// needed first; in the window the volume always keeps a place.
    fn draw_bili_player_controls(
        &mut self,
        r: &mut D2DRenderer,
        bar_r: RectF,
        cy: f32,
        m: &HudMetrics,
        is_playing: bool,
    ) {
        let fullscreen = self.is_window_fullscreen;
        let left =
            self.draw_bili_transport(r, bar_r.x + m.pad, cy, m.btn, m.play, m.icon_inset, is_playing);
        let mut rx = bar_r.right() - m.pad;

        let quality = match self.current_bili_quality_row() {
            2160 => "4K".to_string(),
            h => format!("{h}P"),
        };
        let quality_w = hud_pill_width(r, &quality, m.text, true, 0.0);
        let volume_slot = if fullscreen { 0.0 } else { m.btn + m.gap };
        let room = rx - left - (m.btn + m.gap) * 2.0 - volume_slot - quality_w - 20.0;

        let now = format_bili_duration(self.smtc.position_sec);
        let full = format!("{now} / {}", format_bili_duration(self.smtc.duration_sec));
        let clock_size = m.text + 0.4;
        let clock_w = |s: &str| s.len() as f32 * clock_size * 0.62 + 4.0;
        let mut min_x = left + m.gap;
        if let Some(text) = [&full, &now].into_iter().find(|t| clock_w(t) <= room) {
            let w = clock_w(text);
            r.draw_mono_text(
                text,
                RectF::new(left + 10.0, cy - 8.0, w, 16.0),
                clock_size,
                500,
                Color::rgba(240, 242, 248, 0.90),
                TextAlign::Left,
                true,
            );
            min_x = left + w + 20.0;
        }

        let mut round = |ui: &mut Self, r: &mut D2DRenderer, key: &str, icon, open: bool, action| {
            let rect = RectF::new(rx - m.btn, cy - m.btn * 0.5, m.btn, m.btn);
            let tint = open.then_some(BILI_BLUE);
            ui.draw_bili_hud_button(r, rect, key, icon, m.icon_inset, tint, action);
            rx = rect.x - m.gap;
            rect
        };
        let fs_icon = if fullscreen { SfIcon::FullscreenExit } else { SfIcon::FullscreenEnter };
        round(self, r, "fullscreen", fs_icon, false, UiAction::ToggleFullscreen);
        let settings = BiliVideoPopover::PlayerSettings;
        let open = self.bili_video_stage.active_popover == Some(settings);
        let rect = round(self, r, "settings", SfIcon::Gear, open, UiAction::ToggleBiliVideoPopover(settings));
        if open {
            self.bili_video_stage.popover_anchor = rect;
        }

        let on = |on: bool| on.then_some(BILI_PINK);
        let codec = self.settings.bili_video_codec_pref;
        let codec_on = codec != bilibili_api::BiliVideoCodecPref::Auto;
        let codec_lbl = format!("编码 {} ▾", ui_label(codec.label()));
        let codec_lbl = without_menu_mark(&codec_lbl);
        let codec_tint = codec_on.then_some(BILI_BLUE);
        let codec_act = UiAction::ToggleBiliVideoPopover(BiliVideoPopover::Codec);
        let dm_menu_lbl = without_menu_mark("弹幕▾");
        let dm_menu_act = UiAction::ToggleBiliVideoPopover(BiliVideoPopover::DanmakuSettings);
        let place = |ui: &mut Self,
                     r: &mut D2DRenderer,
                     rx: &mut f32,
                     min_x: f32,
                     label: &str,
                     tint: Option<Color>,
                     action: UiAction| {
            ui.place_bili_hud_pill(r, rx, min_x, cy, m, label, tint, action);
        };
        let quality_act = UiAction::ToggleBiliVideoPopover(BiliVideoPopover::Quality);
        place(self, r, &mut rx, left + 4.0 + volume_slot, &quality, None, quality_act);
        if fullscreen {
            place(self, r, &mut rx, min_x + 26.0, &codec_lbl, codec_tint, codec_act.clone());
            place(self, r, &mut rx, min_x, &dm_menu_lbl, None, dm_menu_act.clone());
            let dm_on = self.bili_video_stage.danmaku_enabled;
            let label = ui_label(if dm_on { "弹幕 开" } else { "弹幕 关" });
            place(self, r, &mut rx, min_x, &label, on(dm_on), UiAction::ToggleBiliDanmaku);
        }

        // Speaker with a slider that shortens, then goes, as room runs out. In the window it goes
        // early, for the two menus behind it; the speaker then opens an upright slider. An upright
        // video always has that one.
        let room = rx - min_x;
        let (long, short) = if fullscreen { (118.0, 84.0) } else { (290.0, 220.0) };
        let upright = !fullscreen
            && self.bili_video_stage.active_aspect_class == BiliVideoAspectClass::Portrait;
        let slider_w = if upright {
            0.0
        } else if room >= long {
            72.0
        } else if room >= short {
            52.0
        } else {
            0.0
        };
        if fullscreen || slider_w > 0.0 {
            let vol_w = 26.0 + if slider_w > 0.0 { 4.0 + slider_w } else { 0.0 };
            if room >= vol_w {
                self.draw_bili_volume_control(r, rx - vol_w, cy, slider_w);
                rx -= vol_w + 10.0;
            }
        } else if room >= m.btn {
            let rect = RectF::new(rx - m.btn, cy - m.btn * 0.5, m.btn, m.btn);
            self.draw_bili_volume_menu_button(r, rect, "volume_menu", m.icon_inset);
            rx = rect.x - m.gap;
        }

        if fullscreen {
            let fav = self.bili_video_stage.is_favored;
            for (label, tint, action) in [
                ("纯音频", None, UiAction::SwitchBiliVideoToLyrics),
                ("评论", on(self.comments_modal.open), UiAction::OpenCommentsModal),
                (if fav { "已藏" } else { "收藏" }, on(fav), UiAction::ToggleBiliVideoFavorite),
            ] {
                place(self, r, &mut rx, min_x, &ui_label(label), tint, action);
            }
        } else {
            place(self, r, &mut rx, min_x, &dm_menu_lbl, None, dm_menu_act);
            place(self, r, &mut rx, min_x, &codec_lbl, codec_tint, codec_act);
        }
    }

    /// Puts a pill to the left of `rx` and moves `rx` past it, unless that would cross `min_x`.
    #[allow(clippy::too_many_arguments)]
    fn place_bili_hud_pill(
        &mut self,
        r: &mut D2DRenderer,
        rx: &mut f32,
        min_x: f32,
        cy: f32,
        m: &HudMetrics,
        label: &str,
        tint: Option<Color>,
        action: UiAction,
    ) {
        let popover = match action {
            UiAction::ToggleBiliVideoPopover(p) => Some(p),
            _ => None,
        };
        let w = hud_pill_width(r, label, m.text, popover.is_some(), m.pill_h * 2.0);
        if *rx - w < min_x {
            return;
        }
        let rect = RectF::new(*rx - w, cy - m.pill_h * 0.5, w, m.pill_h);
        let open = popover.is_some() && self.bili_video_stage.active_popover == popover;
        if open {
            self.bili_video_stage.popover_anchor = rect;
        }
        let key = match (&action, popover) {
            (_, Some(BiliVideoPopover::Quality)) => "quality",
            (_, Some(BiliVideoPopover::Codec)) => "codec",
            (_, Some(BiliVideoPopover::DanmakuSettings)) => "danmaku_menu",
            (UiAction::ToggleBiliDanmaku, _) => "danmaku",
            (UiAction::SwitchBiliVideoToLyrics, _) => "audio",
            (UiAction::OpenCommentsModal, _) => "comments",
            _ => "favorite",
        };
        let look = HudPill { tint, menu: popover.map(|_| open) };
        self.draw_bili_hud_pill(r, rect, key, label, m.text, look, action);
        *rx = rect.x - m.gap;
    }

    fn bili_player_volume(&self) -> f32 {
        self.smtc
            .volume
            .unwrap_or(self.settings.playback_volume)
            .clamp(0.0, 1.0) as f32
    }

    /// Speaker button. A line is drawn across it from its top corner while the sound is off.
    fn draw_bili_speaker(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        icon_inset: f32,
        open: bool,
        action: UiAction,
    ) {
        let tint = open.then_some(BILI_PINK);
        self.draw_bili_hud_button(r, rect, key, SfIcon::Speaker, icon_inset, tint, action);
        let muted = self.bili_player_volume() <= 0.005;
        let t = self.eval_bili_slide(
            fnv1a_hover_key("bv_mute_line", key),
            if muted { 1.0 } else { 0.0 },
            0.01,
        );
        if t > 0.01 {
            let inset = icon_inset + 0.5;
            let (x, y) = (rect.x + inset, rect.y + inset);
            let len = (rect.w - inset * 2.0) * t;
            r.draw_line(x, y, x + len, y + len, BILI_PINK, 1.8);
        }
    }

    /// Speaker that opens the upright volume slider, for bars without room for a flat one.
    fn draw_bili_volume_menu_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        key: &str,
        icon_inset: f32,
    ) {
        let menu = BiliVideoPopover::Volume;
        let open = self.bili_video_stage.active_popover == Some(menu);
        self.bili_video_stage.volume_btn_rect = rect;
        self.bili_video_stage.volume_bar_rect = rect;
        if open {
            self.bili_video_stage.popover_anchor = rect;
        }
        self.draw_bili_speaker(r, rect, key, icon_inset, open, UiAction::ToggleBiliVideoPopover(menu));
    }

    fn draw_bili_volume_control(&mut self, r: &mut D2DRenderer, x0: f32, cy: f32, slider_w: f32) {
        let (mx, my) = self.mouse_pos;
        let vol = self.bili_player_volume();
        let muted = vol <= 0.005;
        let spk_r = RectF::new(x0, cy - 13.0, 26.0, 26.0);
        self.draw_bili_speaker(r, spk_r, "mute", 6.0, false, UiAction::ToggleBiliMute);
        if slider_w <= 1.0 {
            self.bili_video_stage.volume_bar_rect = spk_r;
            return;
        }

        let vbar = RectF::new(spk_r.right() + 4.0, cy - 2.0, slider_w, 4.0);
        let hit_r = RectF::new(vbar.x - 4.0, cy - 14.0, vbar.w + 10.0, 28.0);
        let dragging = matches!(self.active_drag, Some(ActiveDrag::PopoverVolume(b)) if (b.x - vbar.x).abs() < 1.0 && (b.y - vbar.y).abs() < 1.0);
        let hovered = hit_r.contains(mx, my) || dragging;
        let t = self.eval_hover_alpha(fnv1a_hover_key("bv_hud", "volume"), hovered);
        self.bili_video_stage.volume_bar_rect =
            RectF::new(spk_r.x, cy - 13.0, vbar.right() - spk_r.x + 6.0, 26.0);

        r.fill_rounded_rect(vbar, 2.0, Color::rgba(255, 255, 255, 0.24));
        let fill_w = (vbar.w * vol).max(0.0);
        if fill_w > 0.5 {
            r.fill_rounded_rect(
                RectF::new(vbar.x, vbar.y, fill_w, vbar.h),
                2.0,
                HUD_FG.lerp(BILI_PINK, t),
            );
        }
        let knob_x = vbar.x + fill_w;
        let knob_r = 5.0 + 1.2 * t;
        r.fill_circle(knob_x, cy, knob_r + 1.0, Color::rgba(0, 0, 0, 0.35));
        r.fill_circle(knob_x, cy, knob_r, Color::rgb(255, 255, 255));
        if t > 0.02 {
            let pct_lbl = if muted {
                ui_label("静音").into_owned()
            } else {
                format!("{:.0}%", vol * 100.0)
            };
            let tip_w = (r.measure_single_line_text_width(&pct_lbl, 10.0, 600) + 16.0).max(42.0);
            let tip_r = RectF::new(knob_x - tip_w * 0.5, cy - 31.0 + 2.0 * (1.0 - t), tip_w, 18.0);
            r.fill_rounded_rect(tip_r, 6.0, Color::rgba(14, 16, 22, 0.90 * t));
            r.stroke_rounded_rect(tip_r, 6.0, Color::rgba(255, 255, 255, 0.14 * t), 0.7);
            r.draw_mono_text(&pct_lbl, tip_r, 10.0, 600, HUD_FG.with_alpha(t), TextAlign::Center, true);
        }
        self.hit_regions.push(HitRegion {
            rect: hit_r,
            action: UiAction::ScrubPopoverVolume(vbar),
        });
    }

    fn draw_bili_video_popover(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        glass_off: bool,
    ) {
        let active = self.bili_video_stage.active_popover;
        if active.is_some() {
            self.bili_video_stage.popover_shown = active;
        }
        let t = self.bili_video_stage.popover_open_t.clamp(0.0, 1.0);
        if active.is_none() && t <= 0.02 {
            self.bili_video_stage.popover_shown = None;
        }
        let Some(pop) = self.bili_video_stage.popover_shown.filter(|_| t > 0.02) else {
            self.bili_video_stage.popover_rect = RectF::default();
            return;
        };
        // A closing menu fades out but no longer reacts.
        let first_hit = self.hit_regions.len();
        let real_mouse = self.mouse_pos;
        if active.is_none() {
            self.mouse_pos = (-9999.0, -9999.0);
        }

        const CODEC_HINTS: [(bilibili_api::BiliVideoCodecPref, &str); 4] = [
            (bilibili_api::BiliVideoCodecPref::Auto, "按设备能力自动优选"),
            (bilibili_api::BiliVideoCodecPref::Av1, "更省码率，无硬解自动软解"),
            (bilibili_api::BiliVideoCodecPref::Hevc, "画质均衡，无硬解自动软解"),
            (bilibili_api::BiliVideoCodecPref::Avc, "兼容性最佳，适合老旧设备"),
        ];
        let codec_hw = "硬件加速（不可用自动软解）";
        let player_toggles: [(&str, &str, bool, UiAction); 4] = [
            (
                "loop",
                "洗脑循环",
                self.repeat_mode == RepeatMode::One,
                UiAction::ToggleBiliLoopSingle,
            ),
            (
                "wheel",
                "竖屏滚轮调音量",
                self.settings.bili_portrait_scroll_volume,
                UiAction::ToggleBiliPortraitScrollMode,
            ),
            (
                "hw",
                "硬件加速（失败自动软解）",
                self.settings.bili_video_hw_accel,
                UiAction::ToggleBiliVideoHwAccel,
            ),
            (
                "stats",
                "视频统计信息",
                self.bili_video_stage.show_video_stats,
                UiAction::ToggleBiliVideoStats,
            ),
        ];

        // Wide enough for the longest line in the interface language.
        let mut fit = |label: &str, size: f32, weight: u16, around: f32| {
            r.measure_single_line_text_width(&ui_label(label), size, weight) + around
        };
        let anchor = self.bili_video_stage.popover_anchor;
        let mut skip_chips: Vec<(SponsorBlockCategory, f32)> = Vec::new();
        let (pop_w, items_h, title) = match pop {
            BiliVideoPopover::Quality => {
                let n = self.normalized_bili_heights().len();
                (156.0f32, n as f32 * 32.0 + 42.0, "清晰度")
            }
            BiliVideoPopover::Codec => {
                let hw_row = fit(codec_hw, 11.4, 500, 76.0);
                let hints = CODEC_HINTS
                    .iter()
                    .map(|&(_, hint)| fit(hint, 10.4, 400, 58.0))
                    .fold(hw_row, f32::max);
                (hints.clamp(224.0, 360.0), CODEC_HINTS.len() as f32 * 38.0 + 82.0, "视频编码")
            }
            BiliVideoPopover::DanmakuSettings => (324.0f32, 388.0f32, "弹幕设置"),
            BiliVideoPopover::PlayerSettings => {
                let rows = player_toggles
                    .iter()
                    .map(|row| fit(row.1, 11.6, 500, 80.0))
                    .fold(276.0, f32::max)
                    .min(360.0);
                let mut h = 276.0f32;
                if self.settings.bili_sponsorblock_enabled {
                    skip_chips = SponsorBlockCategory::ALL
                        .map(|cat| {
                            let w = hud_chip_width(r, &ui_label(cat.label()), true);
                            (cat, w)
                        })
                        .to_vec();
                    let widths = skip_chips.iter().map(|c| c.1);
                    let lines = wrap_chips(widths, rows - 28.0).last().map_or(0, |at| at.1 + 1);
                    h += 40.0 + lines as f32 * CHIP_PITCH;
                }
                (rows, h, "播放设置")
            }
            BiliVideoPopover::Volume => (46.0f32, 156.0f32, ""),
        };
        let bounds = if !self.is_window_fullscreen
            && pop != BiliVideoPopover::Volume
            && self.bili_video_stage.player_rect.w >= pop_w + 16.0
        {
            self.bili_video_stage.player_rect
        } else {
            win_rect
        };
        let px = (anchor.center_x() - pop_w * 0.5)
            .clamp(bounds.x + 10.0, (bounds.right() - pop_w - 10.0).max(bounds.x + 10.0));
        let slide = (1.0 - t) * 8.0;
        let anchor_gap = if pop == BiliVideoPopover::Volume {
            8.0
        } else if self.is_window_fullscreen {
            // Clear of the seek bar, which thickens under the pointer.
            32.0
        } else {
            24.0
        };
        let mut py = anchor.y - items_h - anchor_gap + slide;
        if py < win_rect.y + 50.0 {
            py = (anchor.bottom() + 8.0 - slide)
                .min((win_rect.bottom() - items_h - 12.0).max(win_rect.y + 12.0));
        }
        let pop_r = RectF::new(px, py, pop_w, items_h);
        self.bili_video_stage.popover_rect = pop_r;

        let pop_rad = if pop == BiliVideoPopover::Volume {
            pop_w * 0.5
        } else {
            12.0
        };
        let pushed = t < 0.995 && r.push_opacity_layer(pop_r.inset(-10.0, -10.0), t);
        r.draw_liquid_glass_ex(
            pop_r,
            pop_rad,
            24.0,
            Color::rgba(22, 24, 32, 0.94),
            Color::rgba(255, 255, 255, 0.16),
            1.0,
            0.70,
            0.0,
            glass_off,
        );
        self.hit_regions.push(HitRegion {
            rect: pop_r,
            action: UiAction::SwallowClick,
        });

        let caption = Color::rgba(235, 235, 245, 0.62);
        let label = |r: &mut D2DRenderer, text: &str, rect: RectF, size: f32, weight: u16, col: Color| {
            r.draw_text(text, rect, size, weight, col, TextAlign::Left, true, false);
        };
        if !title.is_empty() {
            label(
                r,
                title,
                RectF::new(pop_r.x + 14.0, pop_r.y + 9.0, pop_r.w - 28.0, 20.0),
                11.4,
                600,
                caption,
            );
        }
        let mut iy = pop_r.y + 34.0;
        let x_in = pop_r.x + 14.0;
        let w_in = pop_r.w - 28.0;

        match pop {
            BiliVideoPopover::Quality => {
                let cur_h = self.current_bili_quality_row();
                for h in self.normalized_bili_heights() {
                    let row_r = RectF::new(pop_r.x + 6.0, iy, pop_r.w - 12.0, 30.0);
                    let active = h == cur_h;
                    self.draw_bili_menu_row(
                        r,
                        row_r,
                        fnv1a_hover_key("bv_quality", "") ^ h as u64,
                        active.then_some(BILI_PINK),
                        UiAction::SetBiliVideoMaxHeight(h),
                    );
                    label(
                        r,
                        &bilibili_api::bili_height_label(h),
                        RectF::new(row_r.x + 10.0, row_r.y, row_r.w - 34.0, row_r.h),
                        12.0,
                        if active { 600 } else { 500 },
                        if active { BILI_PINK } else { HUD_FG },
                    );
                    if active {
                        r.draw_icon(
                            SfIcon::Check,
                            RectF::new(row_r.right() - 22.0, row_r.center_y() - 6.0, 12.0, 12.0),
                            BILI_PINK,
                        );
                    }
                    iy += 32.0;
                }
            }
            BiliVideoPopover::Codec => {
                let cur_pref = self.settings.bili_video_codec_pref;
                for (i, (pref, hint)) in CODEC_HINTS.into_iter().enumerate() {
                    let row_r = RectF::new(pop_r.x + 6.0, iy, pop_r.w - 12.0, 36.0);
                    let active = pref == cur_pref;
                    self.draw_bili_menu_row(
                        r,
                        row_r,
                        fnv1a_hover_key("bv_codec", "") ^ i as u64,
                        active.then_some(BILI_BLUE),
                        UiAction::SetBiliVideoCodecPref(pref),
                    );
                    label(
                        r,
                        &ui_label(pref.label()),
                        RectF::new(row_r.x + 10.0, row_r.y + 3.0, row_r.w - 34.0, 16.0),
                        12.0,
                        600,
                        if active { BILI_BLUE } else { HUD_FG },
                    );
                    label(
                        r,
                        hint,
                        RectF::new(row_r.x + 10.0, row_r.y + 19.0, row_r.w - 34.0, 14.0),
                        10.4,
                        400,
                        Color::rgba(235, 235, 245, 0.58),
                    );
                    if active {
                        r.draw_icon(
                            SfIcon::Check,
                            RectF::new(row_r.right() - 22.0, row_r.center_y() - 6.0, 12.0, 12.0),
                            BILI_BLUE,
                        );
                    }
                    iy += 38.0;
                }
                r.draw_line(x_in, iy + 2.0, x_in + w_in, iy + 2.0, Color::rgba(255, 255, 255, 0.10), 1.0);
                let hw_r = RectF::new(pop_r.x + 6.0, iy + 8.0, pop_r.w - 12.0, 32.0);
                self.draw_bili_menu_row(
                    r,
                    hw_r,
                    fnv1a_hover_key("bv_codec", "hw"),
                    None,
                    UiAction::ToggleBiliVideoHwAccel,
                );
                label(
                    r,
                    codec_hw,
                    RectF::new(hw_r.x + 10.0, hw_r.y, hw_r.w - 52.0, hw_r.h),
                    11.4,
                    500,
                    HUD_FG,
                );
                let sw = RectF::new(hw_r.right() - 38.0, hw_r.center_y() - 8.5, 30.0, 17.0);
                self.draw_bili_mini_switch(r, sw, "hw", self.settings.bili_video_hw_accel);
            }
            BiliVideoPopover::DanmakuSettings => {
                let tab = self.bili_video_stage.dm_settings_tab;
                let rules = self.settings.bili_danmaku_blocklist.len();
                self.draw_bili_choice_row(
                    r,
                    RectF::new(x_in, iy, w_in, 26.0),
                    "dm_tab",
                    BILI_PINK,
                    [
                        (ui_label("外观设置"), tab == 0, UiAction::SetBiliDanmakuSettingsTab(0)),
                        (
                            format!("{} ({rules})", ui_label("屏蔽词")).into(),
                            tab == 1,
                            UiAction::SetBiliDanmakuSettingsTab(1),
                        ),
                    ],
                );
                iy += 36.0;
                if tab == 1 {
                    let area = RectF::new(x_in, iy, w_in, pop_r.bottom() - 12.0 - iy);
                    self.draw_bili_danmaku_blocklist(r, area);
                } else {
                // Row 1: Type filter pills (滚动 / 顶部 / 底部 / 彩色 / 高级)
                label(r, "显示弹幕类型", RectF::new(x_in, iy, w_in, 16.0), 11.0, 500, caption);
                iy += 20.0;
                let filters: [(u8, &str, bool); 5] = [
                    (0, "滚动", self.settings.bili_danmaku_show_scroll),
                    (1, "顶部", self.settings.bili_danmaku_show_top),
                    (2, "底部", self.settings.bili_danmaku_show_bottom),
                    (3, "彩色", self.settings.bili_danmaku_show_color),
                    (4, "高级", self.settings.bili_danmaku_show_advanced),
                ];
                let need = filters
                    .map(|(_, lbl, _)| r.measure_single_line_text_width(&ui_label(lbl), 11.2, 600).ceil() + 6.0);
                let widths = page_bili_ui::choice_widths(w_in - 6.0 * 4.0, need);
                let mut fx = x_in;
                for ((id, lbl, on), f_w) in filters.into_iter().zip(widths) {
                    let fr = RectF::new(fx, iy, f_w, 26.0);
                    fx += f_w + 6.0;
                    let hov = fr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_dm_type", lbl), hov);
                    let on_t = self.eval_bili_slide(
                        fnv1a_hover_key("bv_dm_type_on", lbl),
                        if on { 1.0 } else { 0.0 },
                        0.01,
                    );
                    let bg = Color::rgba(255, 255, 255, 0.08 + 0.06 * hov_t)
                        .lerp(BILI_PINK.with_alpha(0.24 + 0.10 * hov_t), on_t);
                    r.fill_rounded_rect(fr, 7.0, bg);
                    r.stroke_rounded_rect(fr, 7.0, BILI_PINK.with_alpha(0.55 * on_t), 0.8);
                    r.draw_text_raw(
                        &ui_label(lbl),
                        fr.inset(2.0, 0.0),
                        11.2,
                        600,
                        Color::rgba(235, 235, 245, 0.56).lerp(BILI_PINK, on_t),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: fr,
                        action: UiAction::ToggleBiliDanmakuFilter(id),
                    });
                }
                iy += 36.0;

                // Rows 2 and 3: opacity and font scale sliders
                let op = self.settings.bili_danmaku_opacity.clamp(0.20, 1.0);
                let fs = self.settings.bili_danmaku_font_scale.clamp(0.65, 1.60);
                for (key, lbl, value, part, accent) in [
                    ("opacity", "不透明度", op, (op - 0.20) / 0.80, BILI_PINK),
                    ("font", "字号大小", fs, (fs - 0.65) / 0.95, BILI_BLUE),
                ] {
                    label(r, lbl, RectF::new(x_in, iy, w_in - 60.0, 16.0), 11.0, 500, caption);
                    r.draw_mono_text(
                        &format!("{:.0}%", value * 100.0),
                        RectF::new(pop_r.right() - 64.0, iy, 50.0, 16.0),
                        11.0,
                        600,
                        accent,
                        TextAlign::Right,
                        true,
                    );
                    let bar = RectF::new(x_in, iy + 22.0, w_in, 5.0);
                    let hit = RectF::new(bar.x - 4.0, bar.y - 12.0, bar.w + 8.0, 28.0);
                    let action = if key == "opacity" {
                        UiAction::ScrubBiliDanmakuOpacity(bar)
                    } else {
                        UiAction::ScrubBiliDanmakuFontScale(bar)
                    };
                    let held = match self.active_drag {
                        Some(ActiveDrag::BiliDanmakuOpacity(_)) => key == "opacity",
                        Some(ActiveDrag::BiliDanmakuFontScale(_)) => key == "font",
                        _ => hit.contains(self.mouse_pos.0, self.mouse_pos.1),
                    };
                    let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_dm_slider", key), held);
                    let part = part.clamp(0.0, 1.0);
                    let knob_x = bar.x + bar.w * part;
                    r.fill_rounded_rect(bar, 2.5, Color::rgba(255, 255, 255, 0.18));
                    r.fill_rounded_rect(
                        RectF::new(bar.x, bar.y, (bar.w * part).max(5.0), bar.h),
                        2.5,
                        accent,
                    );
                    let knob = 6.0 + 1.6 * hov_t;
                    r.fill_circle(knob_x, bar.center_y() + 0.5, knob + 0.8, Color::rgba(0, 0, 0, 0.25));
                    r.fill_circle(knob_x, bar.center_y(), knob, Color::rgb(255, 255, 255));
                    self.hit_regions.push(HitRegion { rect: hit, action });
                    iy += 40.0;
                }

                // Row 4: Display area pills
                label(r, "显示区域", RectF::new(x_in, iy, w_in, 16.0), 11.0, 500, caption);
                iy += 20.0;
                let area = self.settings.bili_danmaku_area;
                let areas: [(&str, f32); 4] =
                    [("1/4屏", 0.28), ("半屏", 0.50), ("3/4屏", 0.72), ("满屏", 0.95)];
                self.draw_bili_choice_row(
                    r,
                    RectF::new(x_in, iy, w_in, 24.0),
                    "area",
                    BILI_BLUE,
                    areas.map(|(lbl, v)| {
                        (ui_label(lbl), (area - v).abs() < 0.08, UiAction::SetBiliDanmakuArea(v))
                    }),
                );
                iy += 34.0;

                // Row 5: Speed pills
                label(r, "弹幕速度", RectF::new(x_in, iy, w_in, 16.0), 11.0, 500, caption);
                iy += 20.0;
                let speed = self.settings.bili_danmaku_speed;
                let speeds: [(&str, f32); 3] = [("慢", 0.75), ("适中", 1.0), ("快", 1.35)];
                self.draw_bili_choice_row(
                    r,
                    RectF::new(x_in, iy, w_in, 24.0),
                    "speed",
                    BILI_BLUE,
                    speeds.map(|(lbl, v)| {
                        (ui_label(lbl), (speed - v).abs() < 0.12, UiAction::SetBiliDanmakuSpeed(v))
                    }),
                );
                iy += 34.0;

                // Row 6: Density pills
                let visible = self.settings.bili_danmaku_max_visible;
                let densities: [(&str, usize); 3] = [("精简", 24), ("适中", 48), ("海量", 84)];
                self.draw_bili_choice_row(
                    r,
                    RectF::new(x_in, iy, w_in, 24.0),
                    "density",
                    BILI_PINK,
                    densities.map(|(lbl, v)| {
                        let text = ui_label(&format!("密度:{lbl}")).into_owned();
                        (text.into(), visible == v, UiAction::SetBiliDanmakuMaxVisible(v))
                    }),
                );
                iy += 34.0;

                // Row 7: Prevent overlap HUD switch + Reset button
                let reset = ui_label("恢复默认");
                let rst_w = (r.measure_single_line_text_width(&reset, 10.8, 600) + 20.0).clamp(68.0, 116.0);
                let rst_r = RectF::new(pop_r.right() - 14.0 - rst_w, iy, rst_w, 26.0);
                let rst_t = self.eval_hover_alpha(
                    fnv1a_hover_key("bv_dm_type", "reset"),
                    rst_r.contains(self.mouse_pos.0, self.mouse_pos.1),
                );
                r.fill_rounded_rect(rst_r, 7.0, Color::rgba(255, 255, 255, 0.09 + 0.07 * rst_t));
                r.draw_text_raw(
                    &reset,
                    rst_r.inset(3.0, 0.0),
                    10.8,
                    600,
                    HUD_FG.with_alpha(0.90),
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: rst_r,
                    action: UiAction::ResetBiliDanmakuSettings,
                });
                let sw_r = RectF::new(x_in, iy, rst_r.x - x_in - 12.0, 26.0);
                let sw = RectF::new(sw_r.right() - 30.0, sw_r.center_y() - 8.5, 30.0, 17.0);
                label(
                    r,
                    "防挡底部控制栏",
                    RectF::new(sw_r.x, sw_r.y, sw_r.w - 36.0, sw_r.h),
                    11.2,
                    500,
                    HUD_FG,
                );
                self.draw_bili_mini_switch(r, sw, "overlap", self.settings.bili_danmaku_prevent_overlap_hud);
                self.hit_regions.push(HitRegion {
                    rect: sw_r,
                    action: UiAction::ToggleBiliDanmakuFilter(5),
                });
                }
            }
            BiliVideoPopover::PlayerSettings => {
                label(r, "画面比例", RectF::new(x_in, iy, w_in, 16.0), 11.0, 500, caption);
                iy += 20.0;
                let current = self.settings.bili_video_aspect_mode;
                self.draw_bili_choice_row(
                    r,
                    RectF::new(x_in, iy, w_in, 26.0),
                    "aspect",
                    BILI_PINK,
                    BiliVideoAspectMode::ALL.map(|mode| {
                        (
                            ui_label(mode.label()),
                            mode == current,
                            UiAction::SetBiliVideoAspectMode(mode),
                        )
                    }),
                );
                iy += 36.0;
                r.draw_line(x_in, iy, x_in + w_in, iy, Color::rgba(255, 255, 255, 0.10), 1.0);
                iy += 8.0;

                let skip_on = self.settings.bili_sponsorblock_enabled;
                let skip_rows = [
                    ("skip", "空降助手", skip_on, UiAction::ToggleBiliSponsorBlock),
                    (
                        "skip_auto",
                        "自动跳过",
                        self.settings.bili_sponsorblock_auto_skip,
                        UiAction::ToggleBiliSponsorBlockAutoSkip,
                    ),
                ];
                let shown = if skip_on { 2 } else { 1 };
                for (key, lbl, on, act) in
                    player_toggles.into_iter().chain(skip_rows.into_iter().take(shown))
                {
                    if key == "skip" {
                        r.draw_line(x_in, iy + 3.0, x_in + w_in, iy + 3.0, Color::rgba(255, 255, 255, 0.10), 1.0);
                        iy += 8.0;
                    }
                    let rr = RectF::new(pop_r.x + 6.0, iy, pop_r.w - 12.0, 30.0);
                    self.draw_bili_menu_row(r, rr, fnv1a_hover_key("bv_toggle", key), None, act);
                    label(
                        r,
                        lbl,
                        RectF::new(rr.x + 10.0, rr.y, rr.w - 56.0, rr.h),
                        11.6,
                        500,
                        HUD_FG,
                    );
                    let sw = RectF::new(rr.right() - 38.0, rr.center_y() - 8.5, 30.0, 17.0);
                    self.draw_bili_mini_switch(r, sw, key, on);
                    iy += 32.0;
                }
                iy += 5.0;
                let places = wrap_chips(skip_chips.iter().map(|c| c.1), w_in);
                for ((cat, w), (dx, line)) in skip_chips.into_iter().zip(places) {
                    let rect = RectF::new(x_in + dx, iy + line as f32 * CHIP_PITCH, w.min(w_in), CHIP_H);
                    self.draw_bili_hud_chip(
                        r,
                        rect,
                        &ui_label(cat.label()),
                        Some(cat.bar_color()),
                        self.settings.bili_sponsorblock_category_enabled(cat),
                        UiAction::ToggleBiliSponsorBlockCategory(cat),
                    );
                }
            }
            BiliVideoPopover::Volume => {
                let vol = self.bili_player_volume();
                r.draw_mono_text(
                    &format!("{:.0}%", vol * 100.0),
                    RectF::new(pop_r.x + 2.0, pop_r.y + 10.0, pop_r.w - 4.0, 16.0),
                    10.6,
                    600,
                    HUD_FG.with_alpha(if vol <= 0.005 { 0.52 } else { 1.0 }),
                    TextAlign::Center,
                    true,
                );

                let track_r = RectF::new(pop_r.center_x() - 2.5, pop_r.y + 32.0, 5.0, 82.0);
                let hit_track = RectF::new(
                    pop_r.x + 6.0,
                    track_r.y - 6.0,
                    pop_r.w - 12.0,
                    track_r.h + 12.0,
                );
                let held = matches!(self.active_drag, Some(ActiveDrag::VerticalVolume(_)))
                    || hit_track.contains(self.mouse_pos.0, self.mouse_pos.1);
                let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_hud", "volume_track"), held);
                r.fill_rounded_rect(track_r, 2.5, Color::rgba(255, 255, 255, 0.22));
                let fill_h = track_r.h * vol;
                if fill_h > 0.5 {
                    r.fill_rounded_rect(
                        RectF::new(track_r.x, track_r.bottom() - fill_h, track_r.w, fill_h),
                        2.5,
                        BILI_PINK,
                    );
                }
                let knob_y = track_r.bottom() - fill_h;
                let knob = 5.2 + hov_t;
                r.fill_circle(track_r.center_x(), knob_y, knob + 1.0, Color::rgba(0, 0, 0, 0.35));
                r.fill_circle(track_r.center_x(), knob_y, knob, Color::rgb(255, 255, 255));
                self.hit_regions.push(HitRegion {
                    rect: hit_track,
                    action: UiAction::ScrubVerticalVolume(track_r),
                });

                let mute_r = RectF::new(pop_r.center_x() - 13.0, pop_r.bottom() - 34.0, 26.0, 26.0);
                self.draw_bili_speaker(r, mute_r, "volume_mute", 6.0, false, UiAction::ToggleBiliMute);
            }
        }

        if pushed {
            r.pop_layer();
        }
        if active.is_none() {
            self.mouse_pos = real_mouse;
            self.hit_regions.truncate(first_hit);
            self.bili_video_stage.popover_rect = RectF::default();
        }
    }

    /// Row of the quality menu that the saved limit selects for this video.
    fn current_bili_quality_row(&self) -> u32 {
        let limit = match self.settings.bili_video_max_height {
            0 => 1080,
            h => h,
        };
        bilibili_api::effective_quality_row(&self.bili_video_stage.available_heights, limit)
            .unwrap_or(limit)
    }

    fn normalized_bili_heights(&self) -> Vec<u32> {
        let mut out: Vec<u32> = if self.bili_video_stage.available_heights.is_empty() {
            vec![1080, 720, 480]
        } else {
            self.bili_video_stage.available_heights.clone()
        };
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.dedup();
        out
    }

    /// Everything about the video above its comments: uploader, title, numbers, description and the
    /// five actions. `compact` is the narrow panel below the small floating player, which starts
    /// with the title and has no field for danmaku. While `live` is off nothing takes clicks.
    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_meta_block(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        compact: bool,
        live: bool,
    ) -> f32 {
        if compact {
            y = self.draw_bili_meta_title(r, x0, y, w, clip_r, info_opt, is_light, true);
            y = self.draw_bili_meta_uploader(r, x0, y, w, clip_r, info_opt, is_light, true, live);
        } else {
            y = self.draw_bili_meta_uploader(r, x0, y, w, clip_r, info_opt, is_light, false, live);
            y = self.draw_bili_meta_title(r, x0, y, w, clip_r, info_opt, is_light, false);
        }
        y = self.draw_bili_meta_numbers(r, x0, y, w, clip_r, info_opt, is_light, compact, live);
        self.draw_bili_meta_actions(r, x0, y, w, clip_r, info_opt, is_light, compact, live)
    }

    /// Uploader with the follow button and the danmaku field; not drawn when scrolled off-screen.
    #[allow(clippy::too_many_arguments)]
    fn draw_bili_meta_uploader(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        compact: bool,
        live: bool,
    ) -> f32 {
        let inline_dm = !compact && w >= 540.0;
        let end_y = y + if compact {
            40.0
        } else if inline_dm {
            47.0
        } else {
            88.0
        };
        if end_y < clip_r.y - 24.0 || y > clip_r.bottom() + 24.0 {
            return end_y;
        }
        let up_name = info_opt
            .map(|p| p.owner_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.smtc.artist.clone());
        let up_mid = info_opt.map(|p| p.owner_mid).unwrap_or(0);
        let up_face = info_opt.and_then(|p| p.owner_face.as_deref());
        let fans_txt = match info_opt.and_then(|p| p.owner_fans) {
            Some(f) if f > 0 => format!("{} 粉丝", format_bili_count(f)),
            _ => info_opt
                .map(|p| p.tname.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "B 站 UP 主".to_string()),
        };

        let dm_bar_w = if inline_dm { (w * 0.40).clamp(210.0, 290.0) } else { w };
        let up_area_w = if inline_dm { w - dm_bar_w - 14.0 } else { w };

        let av_sz = if compact { 30.0 } else { 34.0 };
        let av_r = RectF::new(x0, y + 2.0, av_sz, av_sz);
        self.draw_bili_stage_avatar_circle(r, av_r, up_face, &up_name, BILI_PINK, 96);

        let (follow_size, follow_min, follow_h) =
            if compact { (11.4, 62.0, 26.0) } else { (12.2, 70.0, 28.0) };
        let follow_w = follow_button_width(r, follow_size).max(follow_min);
        let follow_r = RectF::new(
            x0 + up_area_w - follow_w,
            av_r.center_y() - follow_h * 0.5,
            follow_w,
            follow_h,
        );
        let name_x = av_r.right() + if compact { 8.0 } else { 10.0 };
        let name_w = (follow_r.x - name_x - 8.0).max(48.0);
        let up_card_r = RectF::new(x0, y, (follow_r.x - x0 - 4.0).max(72.0), av_sz + 4.0);
        r.push_clip(RectF::new(name_x, y, name_w, av_sz + 4.0));
        r.draw_text_raw(
            &up_name,
            RectF::new(name_x, y + 1.0, name_w, if compact { 18.0 } else { 19.0 }),
            if compact { 13.0 } else { 13.8 },
            600,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &fans_txt,
            RectF::new(name_x, y + if compact { 18.0 } else { 20.0 }, name_w, 16.0),
            if compact { 11.0 } else { 11.4 },
            400,
            bili_text_muted(is_light),
            TextAlign::Left,
            true,
            false,
        );
        r.pop_clip();
        let known = live && up_mid > 0;
        if let Some(rect) = intersect_rect(up_card_r, clip_r).filter(|_| known) {
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::Navigate(PageRoute::ContainerDetail {
                    kind: "bili-up".to_string(),
                    id: up_mid.to_string(),
                    title_hint: up_name.to_string(),
                }),
            });
        }

        let follow_hit = intersect_rect(follow_r, clip_r).filter(|_| known);
        let followed = (bili_pill_bg(is_light), bili_text_secondary(is_light));
        self.draw_bili_follow_button(r, follow_r, follow_hit, follow_size, followed);

        if !compact {
            let dm_bar_r = if inline_dm {
                RectF::new(x0 + w - dm_bar_w, y + 3.0, dm_bar_w, 32.0)
            } else {
                RectF::new(x0, y + 44.0, dm_bar_w, 32.0)
            };
            self.draw_bili_danmaku_input(r, dm_bar_r, clip_r, 12.2, is_light);
        }
        end_y
    }

    /// Title of the video. Its height is measured once, not for every frame of a scroll.
    #[allow(clippy::too_many_arguments)]
    fn draw_bili_meta_title(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        compact: bool,
    ) -> f32 {
        let title_str = info_opt
            .map(|p| p.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.smtc.title);
        let (size, min_h, max_h, below) =
            if compact { (14.8, 20.0, 66.0, 8.0) } else { (17.5, 24.0, 52.0, 6.0) };
        let title_key = (hash_str_sig(title_str), meta_width_key(w, compact));
        let title_h = if self.bili_video_stage.meta_title_cache_key == title_key {
            self.bili_video_stage.meta_title_cached_h
        } else {
            let h = r
                .measure_wrapped_text_height_raw(title_str, w, size, 700)
                .clamp(min_h, max_h);
            self.bili_video_stage.meta_title_cache_key = title_key;
            self.bili_video_stage.meta_title_cached_h = h;
            h
        };
        if y + title_h >= clip_r.y - 24.0 && y <= clip_r.bottom() + 24.0 {
            r.draw_text_wrapped_ellipsis(
                title_str,
                RectF::new(x0, y, w, title_h),
                size,
                700,
                bili_text_primary(is_light),
                TextAlign::Left,
            );
        }
        y + title_h + below
    }

    /// Views, danmaku, date and number of the video, and its description that folds out below.
    #[allow(clippy::too_many_arguments)]
    fn draw_bili_meta_numbers(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        compact: bool,
        live: bool,
    ) -> f32 {
        let (mx, my) = self.mouse_pos;
        let desc_text = info_opt.map(|p| p.desc.trim()).filter(|d| !d.is_empty());
        let desc_open = desc_text.is_some() && self.bili_video_stage.desc_expanded;
        let desc_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page", "desc_open"),
            if desc_open { 1.0 } else { 0.0 },
            0.005,
        );

        let mut first: Vec<String> = Vec::new();
        let mut second: Vec<String> = Vec::new();
        if let Some(info) = info_opt {
            first.push(format!("播放 {}", format_bili_count(info.view)));
            let dm_cnt = info.danmaku.max(self.bili_video_stage.danmaku_items.len() as u64);
            first.push(format!("弹幕 {}", format_bili_count(dm_cnt)));
            let d = format_bili_pubdate(info.pubdate, None);
            if !d.is_empty() {
                second.push(d);
            }
        } else {
            first.push(self.bili_video_stage.format_danmaku_count());
        }
        if !self.bili_video_stage.active_bvid.is_empty() {
            second.push(self.bili_video_stage.active_bvid.clone());
        }
        if info_opt.is_some_and(|p| p.copyright == 1) && (!compact || w >= 280.0) {
            second.push("未经作者授权禁止转载".to_string());
        }
        // The narrow panel takes two lines for what is one otherwise.
        let (size, gap) = if compact { (11.4, " · ") } else { (11.8, "  ·  ") };
        if !compact {
            first.append(&mut second);
        }
        let line = |parts: &[String]| {
            parts.iter().map(|part| ui_label(part)).collect::<Vec<_>>().join(gap)
        };
        let row_h = match (compact, second.is_empty()) {
            (false, _) => 24.0,
            (true, true) => 26.0,
            (true, false) => 42.0,
        };
        if y + row_h >= clip_r.y - 24.0 && y <= clip_r.bottom() + 24.0 {
            let desc_lbl =
                without_menu_mark(if desc_open { "收起简介 ▴" } else { "查看简介 ▾" });
            let desc_btn_w = if desc_text.is_some() {
                r.measure_single_line_text_width(&desc_lbl, size, 500).ceil() + 20.0
            } else {
                0.0
            };
            r.draw_text_raw(
                &line(&first),
                RectF::new(x0, y, (w - desc_btn_w - 12.0).max(80.0), 18.0),
                size,
                400,
                bili_text_muted(is_light),
                TextAlign::Left,
                true,
                false,
            );
            if !second.is_empty() {
                r.draw_text_raw(
                    &line(&second),
                    RectF::new(x0, y + 18.0, w, 16.0),
                    10.8,
                    400,
                    bili_text_muted(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            if desc_text.is_some() {
                let desc_btn = RectF::new(x0 + w - desc_btn_w, y, desc_btn_w, 18.0);
                let hit = intersect_rect(desc_btn.inset(-6.0, -5.0), clip_r).filter(|_| live);
                let hov = hit.is_some_and(|h| h.contains(mx, my));
                let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_page", "desc"), hov);
                let col = bili_text_secondary(is_light).lerp(bili_pink_text(is_light), hov_t);
                r.draw_text_raw(
                    &desc_lbl,
                    RectF::new(desc_btn.x, desc_btn.y, desc_btn.w - 16.0, desc_btn.h),
                    size,
                    500,
                    col,
                    TextAlign::Right,
                    true,
                    false,
                );
                draw_fold_chevron(r, desc_btn.right() - 6.0, desc_btn.center_y(), desc_t, col);
                if let Some(rect) = hit {
                    self.hit_regions.push(HitRegion {
                        rect,
                        action: UiAction::ToggleBiliVideoDesc,
                    });
                }
            }
        }
        y += row_h;

        if let Some(desc) = desc_text.filter(|_| desc_t > 0.002) {
            let (size, pad) = if compact { (11.8, 9.0) } else { (12.2, 12.0) };
            let text_w = (w - pad * 2.0).max(60.0);
            let desc_key = (hash_str_sig(desc), meta_width_key(w, compact));
            let dh = if self.bili_video_stage.meta_desc_cache_key == desc_key {
                self.bili_video_stage.meta_desc_cached_h
            } else {
                let h = r.measure_wrapped_text_height_raw(desc, text_w, size, 400).max(20.0);
                self.bili_video_stage.meta_desc_cache_key = desc_key;
                self.bili_video_stage.meta_desc_cached_h = h;
                h
            };
            let full_h = dh + 18.0;
            // Unrolls from its top edge; everything below moves along.
            let dcard = RectF::new(x0, y, w, full_h * desc_t);
            if dcard.bottom() >= clip_r.y - 24.0 && dcard.y <= clip_r.bottom() + 24.0 {
                r.push_clip(dcard.inset(-1.0, -1.0));
                let bg = if compact { bili_pill_bg(is_light) } else { bili_surface(is_light) };
                let edge = bili_border(is_light);
                r.fill_rounded_rect(dcard, 10.0, bg.with_alpha(bg.a * desc_t));
                r.stroke_rounded_rect(dcard, 10.0, edge.with_alpha(edge.a * desc_t), 1.0);
                r.draw_text_raw(
                    desc,
                    RectF::new(dcard.x + pad, dcard.y + 9.0, text_w, dh + 4.0),
                    size,
                    400,
                    bili_text_secondary(is_light).with_alpha(desc_t),
                    TextAlign::Left,
                    false,
                    true,
                );
                r.pop_clip();
            }
            y += (full_h + 10.0) * desc_t;
        }
        y
    }

    /// Like, dislike, coin, favorite and share; not drawn when scrolled off-screen.
    #[allow(clippy::too_many_arguments)]
    fn draw_bili_meta_actions(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
        compact: bool,
        live: bool,
    ) -> f32 {
        let (mx, my) = self.mouse_pos;
        let allow_hov = live && clip_r.contains(mx, my);
        // A narrow panel puts three above two, so that no label is cut.
        let two_rows = compact && w < 290.0;
        let (act_h, act_gap, below) = if compact { (42.0, 6.0, 6.0) } else { (46.0, 8.0, 14.0) };
        let total_h = if two_rows { act_h * 2.0 + act_gap } else { act_h };
        let end_y = y + total_h + below;
        if y + total_h < clip_r.y - 24.0 || y > clip_r.bottom() + 24.0 {
            return end_y;
        }
        let count = |n: Option<u64>, name: &str| {
            n.filter(|&n| n > 0).map(format_bili_count).unwrap_or_else(|| name.to_string())
        };
        let like_lbl = count(info_opt.map(|p| p.like), "点赞");
        let coin_lbl = count(info_opt.map(|p| p.coin), "投币");
        let fav_lbl = count(info_opt.map(|p| p.favorite), "收藏");
        let share_lbl = count(info_opt.map(|p| p.share), "分享");
        let actions_bar: [(&str, Option<SfIcon>, &str, bool, UiAction); 5] = [
            (
                "点赞",
                Some(if self.bili_video_stage.liked {
                    SfIcon::ThumbUpFilled
                } else {
                    SfIcon::ThumbUp
                }),
                &like_lbl,
                self.bili_video_stage.liked,
                UiAction::ToggleBiliVideoLike,
            ),
            (
                "踩",
                None,
                "不喜欢",
                self.bili_video_stage.disliked,
                UiAction::ToggleBiliVideoDislike,
            ),
            (
                "币",
                None,
                &coin_lbl,
                self.bili_video_stage.coined == Some(true),
                UiAction::CoinBiliVideo,
            ),
            (
                "收藏",
                Some(SfIcon::Star),
                &fav_lbl,
                self.bili_video_stage.is_favored,
                UiAction::ToggleBiliVideoFavorite,
            ),
            (
                "分享",
                Some(SfIcon::Share),
                &share_lbl,
                false,
                UiAction::ShareBiliVideo,
            ),
        ];

        for (idx, (glyph_txt, icon_opt, lbl, active, act)) in actions_bar.into_iter().enumerate() {
            let (row, col, cols) = match (two_rows, idx) {
                (false, _) => (0.0, idx, 5.0),
                (true, 0..=2) => (0.0, idx, 3.0),
                (true, _) => (1.0, idx - 3, 2.0),
            };
            let act_w = ((w - act_gap * (cols - 1.0)) / cols).max(48.0);
            let br = RectF::new(
                x0 + col as f32 * (act_w + act_gap),
                y + row * (act_h + act_gap),
                act_w,
                act_h,
            );
            let id = fnv1a_hover_key("bv_act", glyph_txt);
            let hov_t = self.eval_hover_alpha(id, allow_hov && br.contains(mx, my));
            let on_t = self.eval_bili_slide(!id, if active { 1.0 } else { 0.0 }, 0.01);
            r.fill_rounded_rect(
                br,
                10.0,
                bili_pill_bg(is_light)
                    .lerp(bili_pill_hover(is_light), hov_t)
                    .lerp(BILI_PINK.with_alpha(if is_light { 0.14 } else { 0.22 }), on_t),
            );
            let fg = bili_text_secondary(is_light)
                .lerp(bili_text_primary(is_light), hov_t)
                .lerp(bili_pink_text(is_light), on_t);
            let icon_cy = br.y + if compact { 12.75 } else { 14.5 };
            if let Some(ic) = icon_opt {
                let half =
                    if compact { 7.75 } else { 8.5 } + if active { pop_scale(on_t) * 3.0 } else { 0.0 };
                r.draw_icon(
                    ic,
                    RectF::new(br.center_x() - half, icon_cy - half, half * 2.0, half * 2.0),
                    fg,
                );
            } else {
                r.draw_text(
                    &ui_label(glyph_txt),
                    RectF::new(br.x, icon_cy - 9.5, br.w, 19.0),
                    if compact { 12.6 } else { 13.5 },
                    700,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            r.draw_text(
                &ui_label(lbl),
                RectF::new(br.x + 2.0, br.y + if compact { 22.0 } else { 25.0 }, br.w - 4.0, 17.0),
                if compact { 10.6 } else { 11.4 },
                if active { 600 } else { 500 },
                fg,
                TextAlign::Center,
                true,
                false,
            );
            if let Some(rect) = intersect_rect(br, clip_r).filter(|_| live) {
                self.hit_regions.push(HitRegion { rect, action: act });
            }
        }
        end_y
    }

    /// Lays out the comments below the video again when they, the width or the language changed.
    /// While the page scrolls nothing is measured.
    fn cache_bili_comments(&mut self, r: &mut D2DRenderer, shown: &[SongCommentItem], text_w: f32) {
        let key = BiliCommentsCacheKey {
            comments_epoch: self.bili_video_stage.comments_epoch,
            len: shown.len(),
            first_id_sig: shown.first().map_or(0, |c| hash_str_sig(&c.id) ^ hash_str_sig(&c.content)),
            content_sig: hash_bili_comments_sig(shown),
            text_w_q: (text_w * 2.0).round().max(2.0) as u32,
            font_size_q: (COMMENT_SIZE * 10.0).round() as u16,
            lang: crate::i18n::active_language().resolve() as u8,
        };
        if self.bili_video_stage.comments_layout_key == key {
            return;
        }
        // Another page of comments only adds to the end; those above keep their layout.
        let old = &self.bili_video_stage.comments_layout_key;
        let mut cached = std::mem::take(&mut self.bili_video_stage.cached_comments);
        let appended = old.len == cached.len()
            && shown.len() > cached.len()
            && BiliCommentsCacheKey { len: key.len, content_sig: key.content_sig, ..old.clone() } == key;
        if !appended {
            cached.clear();
        }
        cached.reserve(shown.len() - cached.len());
        for item in &shown[cached.len()..] {
            let (lines, text_h) = if has_rich_comment_tokens(item) {
                let built = layout_rich_comment_lines(r, item, text_w, COMMENT_SIZE);
                self.bili_video_stage.rich_comment_layout_builds =
                    self.bili_video_stage.rich_comment_layout_builds.wrapping_add(1);
                let h = built.iter().map(|l| l.height).sum::<f32>();
                (Some(built), h)
            } else {
                (None, r.measure_wrapped_text_height_raw(&item.content, text_w, COMMENT_SIZE, 400))
            };
            let left_meta = match (item.time_text.is_empty(), item.ip_location.is_empty()) {
                (false, false) => format!("{}  {}", item.time_text, ui_label(&item.ip_location)),
                (false, true) => item.time_text.clone(),
                (true, false) => ui_label(&item.ip_location).into_owned(),
                (true, true) => String::new(),
            };
            let left_meta_w = if left_meta.is_empty() {
                0.0
            } else {
                r.measure_single_line_text_width(&left_meta, 11.2, 400).ceil() + 1.0
            };
            let like_txt = if item.liked_count > 0 {
                ui_label(&format_bili_count(item.liked_count)).into_owned()
            } else {
                String::new()
            };
            cached.push(CachedRichComment {
                text_h: text_h.max(18.0),
                lines,
                left_meta,
                left_meta_w,
                like_txt,
            });
        }
        self.bili_video_stage.cached_comments = cached;
        self.bili_video_stage.comments_layout_key = key;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_comments_section(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        comments: &[SongCommentItem],
        is_light: bool,
    ) -> f32 {
        let (mx, my) = self.mouse_pos;

        // Also asked for by the button below the last comment.
        let total_cmt = self
            .bili_video_stage
            .comments_total
            .or_else(|| info_opt.map(|p| p.reply).filter(|&n| n > 0))
            .unwrap_or(comments.len() as u64);
        let all_lbl = ui_label("全部评论 ›");
        if y + 34.0 >= clip_r.y - 24.0 && y <= clip_r.bottom() + 24.0 {
            let sort_lbl = ui_label(self.bili_video_stage.comments_sort.label());
            let cmt_hdr = if total_cmt > 0 {
                format!("{sort_lbl}  ({})", format_bili_count(total_cmt))
            } else {
                sort_lbl.into_owned()
            };
            let compact_hdr = w < 340.0;
            let pill_size = if compact_hdr { 10.8 } else { 11.6 };
            let sort_lbl = ui_label(match self.bili_video_stage.comments_sort {
                CommentSortTab::Hot => "按热度",
                CommentSortTab::Latest => "按时间",
            });
            let mut pill_x = x0 + w;
            for (key, label, act) in [
                ("comments_all", &all_lbl, UiAction::OpenCommentsModal),
                ("comments_sort", &sort_lbl, UiAction::ToggleBiliVideoCommentSort),
            ] {
                let pw = r.measure_single_line_text_width(label, pill_size, 600).ceil() + 22.0;
                let pill_r = RectF::new(pill_x - pw, y, pw, 26.0);
                self.draw_bili_page_pill(r, pill_r, clip_r, key, None, label, pill_size, false, act);
                pill_x = pill_r.x - 6.0;
            }
            r.draw_text_raw(
                &cmt_hdr,
                RectF::new(x0, y, (pill_x - x0 - 4.0).max(60.0), 26.0),
                if compact_hdr { 13.6 } else { 14.8 },
                700,
                bili_text_primary(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
        y += 34.0;

        let loading = self.bili_video_stage.comments_loading;
        let shown_t =
            self.eval_bili_reveal(fnv1a_hover_key("bv_page", "comments"), !comments.is_empty());
        if comments.is_empty() {
            if loading {
                for row in 0..4 {
                    let a = self.skeleton_pulse_alpha(row as f32 * 0.42);
                    let text_w = (w - 44.0).max(120.0);
                    r.fill_circle(x0 + 15.0, y + 17.0, 15.0, Theme::ink(a));
                    for (dy, part, h) in [(3.0, 0.22, 11.0), (23.0, 0.86, 12.0), (43.0, 0.52, 12.0)] {
                        let line = RectF::new(x0 + 40.0, y + dy, text_w * part, h);
                        r.fill_rounded_rect(line, 4.0, Theme::ink(a * 0.85));
                    }
                    y += 74.0;
                }
                return y;
            }
            let err = self.bili_video_stage.comments_error.clone();
            let failed = err.is_some();
            r.draw_icon(
                SfIcon::Comment,
                RectF::new(x0 + w * 0.5 - 12.0, y + 14.0, 24.0, 24.0),
                bili_text_muted(is_light).with_alpha(0.55),
            );
            r.draw_text(
                err.as_deref().unwrap_or("暂无评论"),
                RectF::new(x0, y + 46.0, w, 34.0),
                12.5,
                400,
                bili_text_muted(is_light),
                TextAlign::Center,
                false,
                true,
            );
            y += 84.0;
            if failed {
                let label = ui_label("重试");
                let pw = r.measure_single_line_text_width(&label, 12.2, 600).ceil() + 34.0;
                let rect = RectF::new(x0 + (w - pw) * 0.5, y, pw, 30.0);
                self.draw_bili_page_pill(
                    r,
                    rect,
                    clip_r,
                    "comments_retry",
                    None,
                    &label,
                    12.2,
                    false,
                    UiAction::RetryBiliVideoComments,
                );
                y += 42.0;
            }
            return y;
        }

        // Dimmed while another order is being fetched.
        let ready_t = self.eval_bili_slide(
            fnv1a_hover_key("bv_page", "comments_ready"),
            if loading { 0.0 } else { 1.0 },
            0.01,
        );
        let alpha = shown_t * (0.45 + 0.55 * ready_t);
        let layer = alpha < 0.995 && r.push_opacity_layer(clip_r, alpha);
        let line_h = (COMMENT_SIZE * 1.48).round();
        let short_h = line_h * COMMENT_LINES as f32;
        let text_x = x0 + 40.0;
        let text_w = (w - 44.0).max(120.0);
        let shown = &comments[..comments.len().min(COMMENTS_SHOWN)];
        self.cache_bili_comments(r, shown, text_w);
        let cached = std::mem::take(&mut self.bili_video_stage.cached_comments);
        for (item, cc) in shown.iter().zip(&cached) {
            let full_h = cc.text_h;
            // Long comments show their first lines and a link for the rest.
            let long = full_h > short_h + line_h * 1.5;
            let open = long && self.bili_video_stage.expanded_comments.contains(&item.id);
            let msg_h = if long {
                let target = if open { full_h } else { short_h };
                self.eval_bili_slide(fnv1a_hover_key("bv_comment", &item.id), target, land::DIP)
            } else {
                full_h
            };
            let more_h = if long { 20.0 } else { 0.0 };
            let item_h = 22.0 + msg_h + more_h + 26.0;
            if y + item_h >= clip_r.y - 40.0 && y <= clip_r.bottom() + 40.0 {
                let c_av = RectF::new(x0, y + 2.0, 30.0, 30.0);
                let av_opt = (!item.avatar_url.trim().is_empty()).then_some(item.avatar_url.as_str());
                self.draw_bili_stage_avatar_circle(r, c_av, av_opt, &item.user_name, BILI_BLUE, 96);

                r.draw_text_raw(
                    &item.user_name,
                    RectF::new(text_x, y, text_w, 18.0),
                    12.2,
                    600,
                    bili_text_secondary(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );
                let body = RectF::new(text_x, y + 20.0, text_w, msg_h);
                let body_clip = if long {
                    intersect_rect(RectF::new(body.x - 4.0, body.y, body.w + 8.0, body.h), clip_r)
                } else {
                    Some(clip_r)
                };
                if let Some(visible) = body_clip {
                    if long {
                        r.push_clip(visible);
                    }
                    let text_r = RectF::new(body.x, body.y, body.w, full_h + 4.0);
                    let text_col = bili_text_primary(is_light);
                    if let Some(lines) = &cc.lines {
                        self.draw_rich_comment_lines(
                            r,
                            lines,
                            text_r,
                            visible,
                            COMMENT_SIZE,
                            text_col,
                            bili_blue_text(is_light),
                            is_light,
                        );
                    } else {
                        r.draw_text_raw(
                            &item.content,
                            text_r,
                            COMMENT_SIZE,
                            400,
                            text_col,
                            TextAlign::Left,
                            false,
                            true,
                        );
                    }
                    if long {
                        r.pop_clip();
                    }
                }
                if long {
                    let label = ui_label(if open { "收起" } else { "展开" });
                    let lw = r.measure_single_line_text_width(&label, 11.8, 600).ceil();
                    let link = RectF::new(text_x, body.bottom() + 2.0, lw + 16.0, 18.0);
                    let hit = intersect_rect(link.inset(-6.0, -5.0), clip_r);
                    let hov = hit.is_some_and(|h| h.contains(mx, my));
                    let id = fnv1a_hover_key("bv_comment_more", &item.id);
                    let hov_t = self.eval_hover_alpha(id, hov);
                    let col = bili_blue_text(is_light).lerp(bili_text_primary(is_light), 0.35 * hov_t);
                    r.draw_text_raw(&label, link, 11.8, 600, col, TextAlign::Left, true, false);
                    let open_t = ((msg_h - short_h) / (full_h - short_h).max(1.0)).clamp(0.0, 1.0);
                    draw_fold_chevron(r, link.x + lw + 9.0, link.center_y() + 0.5, open_t, col);
                    if let Some(rect) = hit {
                        self.hit_regions.push(HitRegion {
                            rect,
                            action: UiAction::ToggleBiliCommentExpand(item.id.clone()),
                        });
                    }
                }
                let meta_y = y + 23.0 + msg_h + more_h;
                let mut mx_cur = text_x;
                if !cc.left_meta.is_empty() {
                    r.draw_text_raw(
                        &cc.left_meta,
                        RectF::new(mx_cur, meta_y, cc.left_meta_w, 16.0),
                        11.2,
                        400,
                        bili_text_muted(is_light),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    mx_cur += cc.left_meta_w + 14.0;
                }
                // Bilibili Web vector ThumbsUp icon (pink filled if liked, crisp muted outline otherwise)
                let thumb_col = if item.liked {
                    bili_pink_text(is_light)
                } else {
                    bili_text_muted(is_light)
                };
                r.draw_icon(
                    if item.liked {
                        SfIcon::ThumbUpFilled
                    } else {
                        SfIcon::ThumbUp
                    },
                    RectF::new(mx_cur, meta_y + 1.0, 13.5, 13.5),
                    thumb_col,
                );
                if !cc.like_txt.is_empty() {
                    r.draw_text_raw(
                        &cc.like_txt,
                        RectF::new(mx_cur + 17.0, meta_y, (text_x + text_w - mx_cur - 17.0).max(28.0), 16.0),
                        11.2,
                        if item.liked { 600 } else { 400 },
                        thumb_col,
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                r.draw_line(
                    text_x,
                    y + item_h - 1.0,
                    x0 + w,
                    y + item_h - 1.0,
                    bili_border(is_light),
                    0.7,
                );
            }
            y += item_h + 8.0;
        }
        self.bili_video_stage.cached_comments = cached;
        let stage = &self.bili_video_stage;
        if stage.comments_loading_more {
            let label = ui_label("加载更多评论…");
            let tw = r.measure_single_line_text_width(&label, 11.8, 400).ceil() + 1.0;
            let x = x0 + (w - 20.0 - tw) * 0.5;
            let text_r = RectF::new(x + 20.0, y, tw, 36.0);
            r.draw_loading_spinner(x + 7.0, text_r.center_y(), 6.5, self.spinner_phase, BILI_PINK);
            r.draw_text_raw(
                &label,
                text_r,
                11.8,
                400,
                bili_text_muted(is_light),
                TextAlign::Left,
                true,
                false,
            );
            y += 40.0;
        } else if stage.comments_more_error.is_some() {
            let label = ui_label("加载更多失败，点击重试");
            let pw = r.measure_single_line_text_width(&label, 12.2, 600).ceil() + 34.0;
            let rect = RectF::new(x0 + (w - pw) * 0.5, y + 4.0, pw, 30.0);
            self.draw_bili_page_pill(
                r,
                rect,
                clip_r,
                "comments_more_retry",
                None,
                &label,
                12.2,
                false,
                UiAction::LoadMoreBiliVideoComments,
            );
            y += 42.0;
        } else if comments.len() < COMMENTS_SHOWN && !stage.comments_has_more && !loading {
            r.draw_text(
                "没有更多评论了",
                RectF::new(x0, y, w, 36.0),
                11.4,
                400,
                bili_text_muted(is_light),
                TextAlign::Center,
                true,
                false,
            );
            y += 40.0;
        } else if comments.len() >= COMMENTS_SHOWN {
            let pw = r.measure_single_line_text_width(&all_lbl, 12.2, 600).ceil() + 36.0;
            let rect = RectF::new(x0 + (w - pw) * 0.5, y + 6.0, pw, 32.0);
            self.draw_bili_page_pill(
                r,
                rect,
                clip_r,
                "comments_end",
                None,
                &all_lbl,
                12.2,
                false,
                UiAction::OpenCommentsModal,
            );
            y += 48.0;
        }
        if layer {
            r.pop_layer();
        }

        y
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_episode_card(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        clip_r: RectF,
        title: &str,
        eps: &[BiliVideoEpisode],
        active_idx: Option<usize>,
        parts: bool,
        is_light: bool,
    ) -> f32 {
        let (mx, my) = self.mouse_pos;
        let allow_hov = clip_r.contains(mx, my);
        let expanded = if parts {
            self.bili_video_stage.parts_expanded
        } else {
            self.bili_video_stage.collection_expanded
        };
        let row_h = 34.0f32;
        let few = eps.len().min(4);
        let want = if expanded { eps.len() } else { few };
        let key = fnv1a_hover_key("bv_page", if parts { "parts" } else { "episodes" });
        let rows_h = self.eval_bili_slide(key, want as f32 * row_h, land::DIP);
        // While it folds up the whole list is still drawn and cut off below.
        let shown = if expanded || rows_h > few as f32 * row_h {
            0..eps.len()
        } else {
            let start = active_idx.unwrap_or(0).saturating_sub(1).min(eps.len() - few);
            start..start + few
        };

        let card_r = RectF::new(x0, y, w, 44.0 + rows_h + 10.0);
        r.fill_rounded_rect(card_r, 12.0, bili_surface(is_light));
        r.stroke_rounded_rect(card_r, 12.0, bili_border(is_light), 1.0);

        let sec_title = match active_idx {
            Some(idx) => format!("{title}  {}/{}", idx + 1, eps.len()),
            None => format!("{title}  ({})", eps.len()),
        };
        let exp_lbl = ui_label(if expanded { "收起" } else { "查看更多 ›" });
        let exp_lbl = exp_lbl.trim_end_matches('›').trim_end();
        let exp_w = if eps.len() > 4 {
            r.measure_single_line_text_width(exp_lbl, 11.6, 500).ceil() + 20.0
        } else {
            0.0
        };
        r.draw_text(
            &sec_title,
            RectF::new(card_r.x + 14.0, card_r.y + 10.0, (card_r.w - exp_w - 36.0).max(80.0), 22.0),
            13.6,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        if eps.len() > 4 {
            let exp_r = RectF::new(card_r.right() - exp_w - 12.0, card_r.y + 10.0, exp_w, 22.0);
            let hit = intersect_rect(exp_r.inset(-6.0, -4.0), clip_r);
            let hov = hit.is_some_and(|h| h.contains(mx, my));
            let hov_t = self.eval_hover_alpha(!key, hov);
            let col = bili_text_muted(is_light).lerp(bili_pink_text(is_light), hov_t);
            r.draw_text_raw(
                exp_lbl,
                RectF::new(exp_r.x, exp_r.y, exp_r.w - 16.0, exp_r.h),
                11.6,
                500,
                col,
                TextAlign::Right,
                true,
                false,
            );
            let all = eps.len() as f32 * row_h;
            let open_t = (rows_h - few as f32 * row_h) / (all - few as f32 * row_h).max(1.0);
            draw_fold_chevron(r, exp_r.right() - 6.0, exp_r.center_y(), open_t.min(1.0), col);
            if let Some(cr) = hit {
                self.hit_regions.push(HitRegion {
                    rect: cr,
                    action: if parts {
                        UiAction::ToggleBiliVideoPartsExpand
                    } else {
                        UiAction::ToggleBiliVideoCollectionExpand
                    },
                });
            }
        }

        let rows_top = card_r.y + 42.0;
        let folding = rows_h != want as f32 * row_h;
        let clip_r = if folding {
            let list = RectF::new(card_r.x, rows_top - 2.0, card_r.w, rows_h + 2.0);
            intersect_rect(list, clip_r).unwrap_or_default()
        } else {
            clip_r
        };
        if folding {
            r.push_clip(clip_r);
        }
        let skip = ((clip_r.y - rows_top) / row_h).floor().max(0.0) as usize;
        let last = ((clip_r.bottom() - rows_top) / row_h).ceil().max(0.0) as usize;
        for (row, idx) in shown.enumerate().take(last).skip(skip) {
            let ep = &eps[idx];
            let is_act = active_idx == Some(idx);
            let er = RectF::new(
                card_r.x + 8.0,
                rows_top + row as f32 * row_h,
                card_r.w - 16.0,
                row_h - 4.0,
            );
            let hov = allow_hov && er.contains(mx, my);
            let hov_t = self.eval_hover_alpha(key ^ (idx as u64 + 1), hov);
            if is_act {
                r.fill_rounded_rect(
                    er,
                    7.0,
                    BILI_PINK.with_alpha(if is_light { 0.12 } else { 0.18 }),
                );
                r.fill_rounded_rect(
                    RectF::new(er.x + 4.0, er.y + 6.0, 3.0, er.h - 12.0),
                    1.5,
                    BILI_PINK,
                );
            } else if hov_t > 0.01 {
                let bg = bili_pill_hover(is_light);
                r.fill_rounded_rect(er, 7.0, bg.with_alpha(bg.a * hov_t));
            }
            r.draw_text_raw(
                &ep.title,
                RectF::new(er.x + 12.0, er.y, (er.w - 70.0).max(40.0), er.h),
                12.4,
                if is_act { 600 } else { 400 },
                if is_act {
                    bili_pink_text(is_light)
                } else {
                    bili_text_primary(is_light)
                },
                TextAlign::Left,
                true,
                false,
            );
            r.draw_mono_text(
                &format_bili_duration(ep.duration_sec),
                RectF::new(er.right() - 48.0, er.y, 42.0, er.h),
                11.0,
                400,
                bili_text_muted(is_light),
                TextAlign::Right,
                true,
            );
            if let Some(cr) = intersect_rect(er, clip_r) {
                self.hit_regions.push(HitRegion {
                    rect: cr,
                    action: UiAction::PlayBiliVideoEpisode { parts, index: idx },
                });
            }
        }
        if folding {
            r.pop_clip();
        }
        card_r.bottom() + 14.0
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_right_column_contents(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        clip_r: RectF,
        info_opt: Option<&BiliVideoPageInfo>,
        is_light: bool,
    ) -> f32 {
        let (mx, my) = self.mouse_pos;
        let allow_hov = clip_r.contains(mx, my);

        // Section 1: Expandable part list and collection (each if >1 entry; strictly ZERO ads!)
        if let Some(info) = info_opt {
            let bvid = self.bili_video_stage.active_bvid.as_str();
            let cid = match self.bili_video_stage.active_cid {
                0 => info.cid,
                cid => cid,
            };
            let part_idx = info.parts.iter().position(|p| p.bvid == bvid && p.cid == cid);
            // Parts after the first are not listed in the collection; their video is.
            let episode_idx = info
                .collection_episodes
                .iter()
                .position(|ep| ep.bvid == bvid && ep.cid == cid)
                .or_else(|| info.collection_episodes.iter().position(|ep| ep.bvid == bvid));
            if info.parts.len() > 1 {
                let title = i18n::translate_ui_text("视频选集");
                y = self.draw_bili_episode_card(
                    r, x0, y, w, clip_r, &title, &info.parts, part_idx, true, is_light,
                );
            }
            if info.collection_episodes.len() > 1 {
                let title = match info.collection_title.as_deref() {
                    Some(s) if s.starts_with("合集") => s.to_string(),
                    Some(s) if !s.is_empty() => format!("合集 · {s}"),
                    _ => i18n::translate_ui_text("视频选集").into_owned(),
                };
                y = self.draw_bili_episode_card(
                    r,
                    x0,
                    y,
                    w,
                    clip_r,
                    &title,
                    &info.collection_episodes,
                    episode_idx,
                    false,
                    is_light,
                );
            }
        }

        // Section 2: Related Videos (`相关推荐`, compact horizontal 16:9 rows, strictly zero ads)
        r.draw_text(
            "相关推荐",
            RectF::new(x0, y, w, 24.0),
            14.5,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        y += 30.0;

        let related_slice: &[BiliFeedVideoItem] = info_opt
            .map(|p| p.related_videos.as_slice())
            .unwrap_or(&[]);
        let thumb_w = 136.0f32.min(w * 0.44);
        let thumb_h = (thumb_w * 9.0 / 16.0).round();
        let row_pitch = thumb_h + 12.0;
        let shown_t = self.eval_bili_reveal(
            fnv1a_hover_key("bv_page", "related"),
            !related_slice.is_empty(),
        );
        if related_slice.is_empty() {
            if self.bili_video_stage.page_info_loading {
                for row in 0..6 {
                    let a = self.skeleton_pulse_alpha(row as f32 * 0.42);
                    let (ix, iw) = (x0 + thumb_w + 10.0, (w - thumb_w - 10.0).max(60.0));
                    r.fill_rounded_rect(RectF::new(x0, y, thumb_w, thumb_h), 6.0, Theme::ink(a));
                    for (dy, part) in [(3.0, 0.92), (21.0, 0.6), (thumb_h - 14.0, 0.44)] {
                        let line = RectF::new(ix, y + dy, iw * part, 11.0);
                        r.fill_rounded_rect(line, 4.0, Theme::ink(a * 0.85));
                    }
                    y += row_pitch;
                }
                return y;
            }
            r.draw_text(
                "暂无相关推荐视频",
                RectF::new(x0, y + 6.0, w, 22.0),
                12.2,
                400,
                bili_text_muted(is_light),
                TextAlign::Left,
                true,
                false,
            );
            return y + 36.0;
        }

        let layer = shown_t < 0.995 && r.push_opacity_layer(clip_r, shown_t);
        for rel in related_slice {
            let row_r = RectF::new(x0, y, w, thumb_h);
            if row_r.bottom() >= clip_r.y - 40.0 && row_r.y <= clip_r.bottom() + 40.0 {
                let hov = allow_hov && row_r.contains(mx, my);
                let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bv_related", &rel.bvid), hov);
                if hov_t > 0.01 {
                    let bg = bili_pill_bg(is_light);
                    r.fill_rounded_rect(row_r.inset(-4.0, -4.0), 10.0, bg.with_alpha(bg.a * hov_t));
                }
                let thumb_r = RectF::new(x0, y, thumb_w, thumb_h);
                r.fill_rounded_rect(thumb_r, 6.0, bili_pill_bg(is_light));
                let mut drew = false;
                if let Some(ref cov) = rel.cover_url {
                    let trimmed = cov.trim();
                    if !trimmed.is_empty() {
                        if !r.has_artwork(trimmed, false) {
                            self.request_artwork_sized(r, trimmed, false, 320);
                        }
                        drew = r.draw_rounded_artwork(trimmed, false, thumb_r, 6.0, 1.0);
                    }
                }
                if !drew {
                    r.draw_icon(
                        SfIcon::BiliTv,
                        thumb_r.inset(thumb_w * 0.34, thumb_h * 0.3),
                        bili_text_muted(is_light).with_alpha(0.45),
                    );
                }
                if hov_t > 0.01 {
                    r.fill_rounded_rect(thumb_r, 6.0, Color::rgba(0, 0, 0, 0.16 * hov_t));
                    let play_r =
                        RectF::new(thumb_r.center_x() - 15.0, thumb_r.center_y() - 15.0, 30.0, 30.0);
                    self.draw_card_hover_action_circle(r, play_r, SfIcon::Play, 9.0, hov_t);
                }
                if rel.duration_sec > 0.0 {
                    let ds = format_bili_duration(rel.duration_sec);
                    let dw = (r.measure_single_line_text_width(&ds, 10.2, 500) + 10.0).clamp(36.0, 62.0);
                    let dr = RectF::new(thumb_r.right() - dw - 4.0, thumb_r.bottom() - 19.0, dw, 15.0);
                    r.fill_rounded_rect(dr, 3.5, Color::rgba(0, 0, 0, 0.72));
                    r.draw_mono_text(
                        &ds,
                        dr,
                        10.2,
                        500,
                        Color::rgb(255, 255, 255),
                        TextAlign::Center,
                        true,
                    );
                }

                let ix = thumb_r.right() + 10.0;
                let iw = (row_r.right() - ix).max(60.0);
                let title_h = (thumb_h - 36.0).max(28.0);
                r.draw_text_wrapped_ellipsis(
                    &rel.title,
                    RectF::new(ix, y, iw, title_h),
                    12.8,
                    500,
                    bili_text_primary(is_light).lerp(bili_pink_text(is_light), hov_t),
                    TextAlign::Left,
                );

                r.draw_text_raw(
                    &format!("UP  {}", rel.author),
                    RectF::new(ix, thumb_r.bottom() - 34.0, iw, 16.0),
                    11.2,
                    400,
                    bili_text_muted(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );
                let stats_s = format!(
                    "播放 {}  ·  弹幕 {}",
                    format_bili_count(rel.play_count),
                    format_bili_count(rel.danmaku_count)
                );
                r.draw_text(
                    &stats_s,
                    RectF::new(ix, thumb_r.bottom() - 17.0, iw, 15.0),
                    10.8,
                    400,
                    bili_text_muted(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );

                if let Some(cr) = intersect_rect(row_r, clip_r) {
                    self.hit_regions.push(HitRegion {
                        rect: cr,
                        action: UiAction::PlayBiliVideo {
                            track: rel.track_input.clone(),
                            open_stage: true,
                        },
                    });
                }
            }
            y += row_pitch;
        }
        if layer {
            r.pop_layer();
        }

        y
    }

    fn draw_bili_video_state_center(
        &mut self,
        r: &mut D2DRenderer,
        fit_rect: RectF,
        status: &BiliVideoStatus,
        glass_off: bool,
    ) {
        let cx = fit_rect.center_x();
        let cy = fit_rect.center_y();
        match status {
            BiliVideoStatus::Resolving | BiliVideoStatus::Idle | BiliVideoStatus::Buffering { .. } => {
                let reduce_motion = self.settings.reduce_motion;
                let dot_cy = cy - 12.0;
                let dot_gap = 14.0f32;
                let dot_r = 3.8f32;
                for i in 0..3 {
                    let phase = self.spinner_phase * 4.4 - (i as f32) * 0.95;
                    let wave = if reduce_motion { 0.0 } else { phase.sin() };
                    let dy = -wave.max(0.0) * 6.5;
                    let alpha = if reduce_motion {
                        0.72
                    } else {
                        (0.45 + 0.55 * (wave * 0.5 + 0.5)).clamp(0.35, 1.0)
                    };
                    let dx = cx + (i as f32 - 1.0) * dot_gap;
                    r.fill_circle(dx, dot_cy + dy, dot_r, Color::rgba(245, 246, 250, alpha));
                }
                r.draw_text(
                    "正在缓冲",
                    RectF::new(fit_rect.x + 24.0, cy + 6.0, fit_rect.w - 48.0, 24.0),
                    14.0,
                    500,
                    Color::rgba(245, 246, 250, 0.90),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            BiliVideoStatus::Unavailable(msg) => {
                let card_w = 420.0f32.min((fit_rect.w - 32.0).max(260.0));
                let card = RectF::new(cx - card_w * 0.5, cy - 78.0, card_w, 156.0);
                r.draw_liquid_glass_ex(
                    card,
                    16.0,
                    20.0,
                    Color::rgba(24, 26, 34, 0.86),
                    Color::rgba(255, 255, 255, 0.16),
                    1.0,
                    0.5,
                    0.0,
                    glass_off,
                );
                r.draw_text(
                    "视频画面暂不可用",
                    RectF::new(card.x + 20.0, card.y + 20.0, card.w - 40.0, 26.0),
                    16.5,
                    700,
                    Color::rgb(245, 245, 247),
                    TextAlign::Center,
                    true,
                    false,
                );
                r.draw_text(
                    msg,
                    RectF::new(card.x + 24.0, card.y + 52.0, card.w - 48.0, 38.0),
                    13.0,
                    400,
                    Color::rgba(235, 235, 245, 0.72),
                    TextAlign::Center,
                    false,
                    true,
                );
                let retry_r = RectF::new(cx - 102.0, card.bottom() - 46.0, 94.0, 32.0);
                let back_r = RectF::new(cx + 8.0, card.bottom() - 46.0, 94.0, 32.0);
                r.fill_rounded_rect(retry_r, 16.0, BILI_PINK);
                r.draw_text(
                    "重试加载",
                    retry_r,
                    13.0,
                    600,
                    Color::rgb(255, 255, 255),
                    TextAlign::Center,
                    true,
                    false,
                );
                r.fill_rounded_rect(back_r, 16.0, Color::rgba(255, 255, 255, 0.12));
                r.draw_text(
                    "返回歌词",
                    back_r,
                    13.0,
                    600,
                    Color::rgb(245, 245, 247),
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: retry_r,
                    action: UiAction::RetryBiliVideoStage,
                });
                self.hit_regions.push(HitRegion {
                    rect: back_r,
                    action: UiAction::SwitchBiliVideoToLyrics,
                });
            }
            BiliVideoStatus::Playing { .. } => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_video_top_bar(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        status: &BiliVideoStatus,
        hud_a: f32,
        mx: f32,
        my: f32,
        mouse_down: bool,
        glass_off: bool,
    ) {
        let top_h = 62.0f32;
        let top_rect = RectF::new(win_rect.x, win_rect.y, win_rect.w, top_h);
        r.fill_linear_gradient_rect(
            top_rect,
            0.0,
            top_rect.x,
            top_rect.y,
            top_rect.x,
            top_rect.bottom(),
            Color::rgba(4, 5, 8, 0.78 * hud_a),
            Color::rgba(4, 5, 8, 0.0),
        );

        let pushed = hud_a < 0.995 && r.push_opacity_layer(top_rect, hud_a);

        // Back pill (`< 返回`)
        let back_r = RectF::new(win_rect.x + 22.0, win_rect.y + 16.0, 82.0, 32.0);
        let back_hov = back_r.contains(mx, my);
        r.draw_liquid_glass_button(
            back_r,
            16.0,
            GlassBtnVariant::Regular,
            back_hov,
            mouse_down && back_hov,
            self.mouse_pos,
            glass_off,
        );
        r.draw_icon(
            SfIcon::ChevronLeft,
            RectF::new(back_r.x + 11.0, back_r.center_y() - 6.5, 13.0, 13.0),
            Color::rgb(245, 245, 247),
        );
        r.draw_text(
            "返回",
            RectF::new(back_r.x + 24.0, back_r.y, back_r.w - 30.0, back_r.h),
            13.2,
            600,
            Color::rgb(245, 245, 247),
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: back_r,
            action: UiAction::CloseBiliVideoStage,
        });

        // Right-side quality badge + danmaku count badge
        let mut right_cursor = win_rect.right() - 20.0;
        let dm_txt = if self.bili_video_stage.danmaku_loading {
            "弹幕加载中…".to_string()
        } else {
            self.bili_video_stage.format_danmaku_count()
        };
        let dm_w =
            (r.measure_single_line_text_width(&dm_txt, 11.8, 600) + 20.0).clamp(76.0, 130.0);
        let dm_r = RectF::new(right_cursor - dm_w, win_rect.y + 19.0, dm_w, 26.0);
        r.fill_rounded_rect(dm_r, 13.0, Color::rgba(255, 255, 255, 0.10));
        r.stroke_rounded_rect(dm_r, 13.0, Color::rgba(255, 255, 255, 0.16), 0.8);
        r.draw_text(
            &dm_txt,
            dm_r,
            11.8,
            600,
            Color::rgba(245, 245, 247, 0.90),
            TextAlign::Center,
            true,
            false,
        );
        right_cursor = dm_r.x - 8.0;

        if let BiliVideoStatus::Playing {
            width,
            height,
            codec,
            backend,
            fallback_note,
            ..
        } = status
        {
            if *height > 0 {
                let side = bilibili_api::video_short_side(*width, *height);
                let q_txt = format!("{side}P · {} · {}", codec.short_label(), backend.badge_label());
                let q_w =
                    (r.measure_single_line_text_width(&q_txt, 11.4, 600) + 20.0).clamp(96.0, 210.0);
                let q_r = RectF::new(right_cursor - q_w, win_rect.y + 19.0, q_w, 26.0);
                let pill_col = if backend.is_hardware() {
                    BILI_BLUE
                } else {
                    BILI_PINK
                };
                r.fill_rounded_rect(q_r, 13.0, pill_col.with_alpha(0.24));
                r.stroke_rounded_rect(q_r, 13.0, pill_col.with_alpha(0.54), 0.8);
                r.draw_text(
                    &q_txt,
                    q_r,
                    11.4,
                    600,
                    Color::rgb(245, 248, 255),
                    TextAlign::Center,
                    true,
                    false,
                );
                right_cursor = q_r.x - 8.0;
                if let Some(note) = fallback_note {
                    let nw = (r.measure_single_line_text_width(note, 10.8, 500) + 16.0)
                        .clamp(70.0, 220.0);
                    let nr = RectF::new(right_cursor - nw, win_rect.y + 19.0, nw, 26.0);
                    r.fill_rounded_rect(nr, 13.0, Color::rgba(255, 196, 88, 0.18));
                    r.stroke_rounded_rect(nr, 13.0, Color::rgba(255, 196, 88, 0.45), 0.8);
                    r.draw_text(
                        note,
                        nr,
                        10.8,
                        500,
                        Color::rgb(255, 228, 168),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    right_cursor = nr.x - 8.0;
                }
            }
        }

        let meta_x = back_r.right() + 14.0;
        let meta_w = (right_cursor - meta_x - 10.0).max(120.0);
        r.draw_text_raw(
            &self.smtc.title,
            RectF::new(meta_x, win_rect.y + 12.0, meta_w, 22.0),
            15.0,
            700,
            Color::rgb(248, 248, 250),
            TextAlign::Left,
            true,
            false,
        );
        let sub = if self.bili_video_stage.active_bvid.is_empty() {
            self.smtc.artist.clone()
        } else {
            format!("UP: {} · {}", self.smtc.artist, self.bili_video_stage.active_bvid)
        };
        r.draw_text_raw(
            &sub,
            RectF::new(meta_x, win_rect.y + 34.0, meta_w, 18.0),
            12.0,
            450,
            Color::rgba(235, 235, 245, 0.68),
            TextAlign::Left,
            true,
            false,
        );

        if pushed {
            r.pop_layer();
        }
    }

    fn draw_bili_video_bottom_hud(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        hud_a: f32,
        is_playing: bool,
    ) {
        let bar_h = 56.0f32;
        let bar_r = RectF::new(win_rect.x, win_rect.bottom() - bar_h, win_rect.w, bar_h);
        // High enough for the time bubble above the seek bar.
        let pushed = hud_a < 0.995
            && r.push_opacity_layer(
                RectF::new(bar_r.x, bar_r.y - 40.0, bar_r.w, bar_r.h + 40.0),
                hud_a,
            );

        // Edge-to-edge translucent gradient scrim matching the windowed embedded control bar
        r.fill_linear_gradient_rect(
            RectF::new(bar_r.x, bar_r.y - 28.0, bar_r.w, bar_r.h + 28.0),
            0.0,
            bar_r.x,
            bar_r.y - 28.0,
            bar_r.x,
            bar_r.bottom(),
            Color::rgba(8, 10, 14, 0.0),
            Color::rgba(8, 10, 14, 0.90 * hud_a),
        );
        self.hit_regions.push(HitRegion {
            rect: bar_r,
            action: UiAction::SwallowClick,
        });
        self.draw_bili_player_controls(r, bar_r, bar_r.y + 34.0, &HudMetrics::FULLSCREEN, is_playing);
        // Full-width sleek seek bar along the top edge
        let seek = RectF::new(bar_r.x + 18.0, bar_r.y + 6.0, (bar_r.w - 36.0).max(80.0), 4.0);
        self.draw_bili_seek_bar(r, seek, bar_r);

        if pushed {
            r.pop_layer();
        }
    }

    fn draw_bili_video_stats_overlay(
        &mut self,
        r: &mut D2DRenderer,
        fit_rect: RectF,
        top_offset: f32,
        stats: &BiliVideoStats,
    ) {
        let box_w = 342.0f32.min((fit_rect.w - 28.0).max(220.0));
        let rows: [(&str, String); 8] = [
            (
                "Video ID",
                format!(
                    "{} / cid {}",
                    if stats.bvid.is_empty() { "-" } else { &stats.bvid },
                    stats.cid
                ),
            ),
            (
                "Resolution",
                format!(
                    "{}×{} (上限 {}P)",
                    stats.width,
                    stats.height,
                    stats.target_max_height.max(360)
                ),
            ),
            (
                "Video Codec",
                format!(
                    "{} ({})",
                    if stats.codecs.is_empty() { "-" } else { &stats.codecs },
                    stats.codec.short_label()
                ),
            ),
            (
                "Decode",
                format!(
                    "{} · {}",
                    stats.backend.badge_label(),
                    stats.fallback_note.as_deref().unwrap_or("正常")
                ),
            ),
            (
                "Bitrate / FPS",
                format!(
                    "{} kbps / {}",
                    stats.bandwidth_bps / 1000,
                    if stats.stream_fps.is_empty() { "-" } else { &stats.stream_fps }
                ),
            ),
            ("A/V Sync", format!("{:+} ms", stats.av_sync_ms)),
            (
                "Frames",
                format!("{} decoded / {} dropped", stats.decoded_frames, stats.dropped_frames),
            ),
            (
                "Stream Cache",
                format!(
                    "{} blk ({}) · {}",
                    stats.proxy_blocks_fetched,
                    stats
                        .proxy_total_bytes
                        .map(|b| format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)))
                        .unwrap_or_else(|| "streaming".to_string()),
                    if stats.cdn_host.is_empty() { "-" } else { &stats.cdn_host }
                ),
            ),
        ];
        let box_h = 34.0 + rows.len() as f32 * 18.0 + 10.0;
        let bx = fit_rect.x + 14.0;
        let by = (fit_rect.y + top_offset).min((fit_rect.bottom() - box_h - 14.0).max(fit_rect.y + 8.0));
        let card = RectF::new(bx, by, box_w, box_h);
        r.fill_rounded_rect(card, 8.0, Color::rgba(10, 12, 18, 0.94));
        r.stroke_rounded_rect(card, 8.0, Color::rgba(255, 255, 255, 0.18), 0.9);
        self.hit_regions.push(HitRegion {
            rect: card,
            action: UiAction::SwallowClick,
        });
        r.draw_text(
            "视频统计信息",
            RectF::new(card.x + 12.0, card.y + 7.0, card.w - 44.0, 20.0),
            11.4,
            700,
            Color::rgb(245, 246, 250),
            TextAlign::Left,
            true,
            false,
        );
        let close_r = RectF::new(card.right() - 28.0, card.y + 6.0, 22.0, 22.0);
        r.draw_text(
            "×",
            close_r,
            13.5,
            600,
            Color::rgba(235, 235, 245, 0.78),
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: close_r.inset(-4.0, -4.0),
            action: UiAction::ToggleBiliVideoStats,
        });
        let mut ry = card.y + 30.0;
        for (k, v) in rows {
            r.draw_mono_text(
                k,
                RectF::new(card.x + 12.0, ry, 92.0, 16.0),
                10.2,
                500,
                Color::rgba(200, 205, 220, 0.65),
                TextAlign::Left,
                true,
            );
            r.draw_mono_text(
                &v,
                RectF::new(card.x + 106.0, ry, card.w - 118.0, 16.0),
                10.2,
                500,
                Color::rgb(245, 246, 250),
                TextAlign::Left,
                true,
            );
            ry += 18.0;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_bili_column_scrollbar(
    r: &mut D2DRenderer,
    rect: RectF,
    scroll_y: f32,
    max_scroll_y: f32,
    content_h: f32,
    active_t: f32,
    scrolling_hot: f32,
    is_light: bool,
) {
    let vis = active_t.clamp(0.0, 1.0);
    if vis <= 0.01 || max_scroll_y <= 1.0 || content_h <= rect.h + 1.0 {
        return;
    }
    let hot = scrolling_hot.clamp(0.0, 1.0);
    let width = 3.5 + 2.5 * vis;
    let rad = width * 0.5;
    let track_h = (rect.h - 12.0).max(24.0);
    let track_x = rect.right() - width - 1.5;
    let track_r = RectF::new(track_x, rect.y + 6.0, width, track_h);
    let track_col = if is_light {
        Color::rgba(15, 23, 42, 0.07 * vis)
    } else {
        Color::rgba(255, 255, 255, 0.07 * vis)
    };
    r.fill_rounded_rect(track_r, rad, track_col);

    let thumb_h = ((rect.h / content_h) * track_h).clamp(28.0, track_h);
    let frac = (scroll_y / max_scroll_y).clamp(0.0, 1.0);
    let thumb_y = rect.y + 6.0 + (track_h - thumb_h) * frac;
    let thumb_r = RectF::new(track_x, thumb_y, width, thumb_h);
    let base_col = if is_light {
        Color::rgba(15, 23, 42, 0.30 * vis)
    } else {
        Color::rgba(235, 240, 250, 0.34 * vis)
    };
    let hot_col = BILI_PINK.with_alpha((if is_light { 0.72 } else { 0.78 }) * vis);
    let thumb_col = base_col.lerp(hot_col, hot);
    r.fill_rounded_rect(thumb_r, rad, thumb_col);
}

#[allow(clippy::too_many_arguments)]
fn draw_bili_margin_edge_indicator(
    r: &mut D2DRenderer,
    x: f32,
    y: f32,
    rail_h: f32,
    scroll_y: f32,
    max_scroll_y: f32,
    viewport_h: f32,
    content_h: f32,
    flash_t: f32,
) {
    let f = flash_t.clamp(0.0, 1.0);
    if f <= 0.01 || max_scroll_y <= 1.0 || content_h <= viewport_h + 1.0 || rail_h < 28.0 {
        return;
    }
    let w = 3.5f32;
    let rad = w * 0.5;
    r.fill_rounded_rect(RectF::new(x, y, w, rail_h), rad, BILI_PINK.with_alpha(0.14 * f));
    let thumb_h = ((viewport_h / content_h) * rail_h).clamp(32.0, rail_h);
    let frac = (scroll_y / max_scroll_y).clamp(0.0, 1.0);
    let thumb_y = y + (rail_h - thumb_h) * frac;
    r.fill_rounded_rect(
        RectF::new(x, thumb_y, w, thumb_h),
        rad,
        BILI_PINK.with_alpha(0.82 * f),
    );
}

// ============================================================================
// Rich Comment Inline Layout & Rendering (Emotes + Clickable Blue Links)
// ============================================================================

#[inline]
pub(in crate::app_ui) fn has_rich_comment_tokens(item: &SongCommentItem) -> bool {
    !item.emotes.is_empty()
        || !item.jump_links.is_empty()
        || item.content.contains("http://")
        || item.content.contains("https://")
        || item.content.contains('@')
        || item.content.contains(':')
        || item.content.contains('：')
        || item.content.contains("BV")
        || item.content.contains("bv")
        || item.content.contains("av")
        || item.content.contains("AV")
}

#[derive(Clone, Debug)]
enum RichRun {
    Text {
        x: f32,
        w: f32,
        text: String,
    },
    Link {
        x: f32,
        w: f32,
        text: String,
        target: CommentLinkTarget,
    },
    Emote {
        x: f32,
        size: f32,
        token: String,
        url: String,
    },
}

#[derive(Clone, Debug)]
pub(in crate::app_ui) struct RichLayoutLine {
    pub(in crate::app_ui) height: f32,
    runs: Vec<RichRun>,
}

/// Moves a line break at byte `end` of `s` back so that it does not cut a word and no closing mark
/// starts the next line. Returns 0 when the first word does not fit and `may_wrap` allows it to go
/// to the next line as a whole.
fn whole_words(s: &str, end: usize, may_wrap: bool) -> usize {
    let Some(next) = s[end..].chars().next() else {
        return end;
    };
    let in_word = |c: char| c.is_alphanumeric() && (c as u32) < 0x2E80 || matches!(c, '\'' | '’' | '_');
    let closing = |c: char| "，。！？、；：）》」』】”’…,.!?;:)]}%".contains(c);
    let mut at = end;
    if in_word(next) {
        at = s[..end].trim_end_matches(in_word).len();
    } else if closing(next) {
        // Take the character before it along.
        let head = s[..end].trim_end_matches(closing);
        at = head.char_indices().next_back().map_or(0, |(i, _)| i);
        if head.chars().next_back().is_some_and(in_word) {
            at = head.trim_end_matches(in_word).len();
        }
    }
    if at == 0 && !may_wrap {
        // A single word longer than the line has to be cut somewhere.
        return end;
    }
    at
}

pub(in crate::app_ui) fn layout_rich_comment_lines(
    r: &mut D2DRenderer,
    item: &SongCommentItem,
    max_w: f32,
    font_size: f32,
) -> Vec<RichLayoutLine> {
    let max_w = max_w.max(48.0);
    let base_h = (font_size * 1.48).round().max(18.0);
    let segments = parse_comment_rich_segments(&item.content, &item.emotes, &item.jump_links);
    let mut lines: Vec<RichLayoutLine> = Vec::new();
    let mut cur_runs: Vec<RichRun> = Vec::new();
    let mut cur_x = 0.0f32;
    let mut cur_h = base_h;

    let push_line = |lines: &mut Vec<RichLayoutLine>,
                     cur_runs: &mut Vec<RichRun>,
                     cur_x: &mut f32,
                     cur_h: &mut f32| {
        lines.push(RichLayoutLine {
            height: *cur_h,
            runs: std::mem::take(cur_runs),
        });
        *cur_x = 0.0;
        *cur_h = base_h;
    };

    for seg in segments {
        match seg {
            CommentRichSegment::Text(txt) => {
                for (li, part) in txt.split('\n').enumerate() {
                    if li > 0 {
                        push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                    }
                    let mut rem = part;
                    while !rem.is_empty() {
                        let avail = (max_w - cur_x).max(0.0);
                        if avail < font_size * 0.9 && cur_x > 0.0 {
                            push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                            continue;
                        }
                        let eff_avail = if cur_x <= 0.1 { max_w } else { avail };
                        let (take_b, take_w) =
                            r.fit_single_line_prefix_bytes(rem, eff_avail, font_size, 400);
                        if take_b == 0 {
                            break;
                        }
                        let (take_b, take_w) = match whole_words(rem, take_b, cur_x > 0.1) {
                            // Not even one word fits behind what is there: next line.
                            0 => {
                                push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                                continue;
                            }
                            b if b < take_b => {
                                (b, r.measure_single_line_text_width(&rem[..b], font_size, 400))
                            }
                            _ => (take_b, take_w),
                        };
                        if cur_x > 0.0 && take_w > avail + 0.5 {
                            push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                            continue;
                        }
                        cur_runs.push(RichRun::Text {
                            x: cur_x,
                            w: take_w,
                            text: rem[..take_b].to_string(),
                        });
                        cur_x += take_w;
                        rem = &rem[take_b..];
                        if !rem.is_empty() {
                            push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                            rem = rem.trim_start_matches(' ');
                        }
                    }
                }
            }
            CommentRichSegment::Emote { token, url, size } => {
                let em_sz = if size >= 2 {
                    44.0f32
                } else {
                    (font_size * 1.48).round().clamp(18.0, 22.0)
                };
                if cur_x > 0.0 && cur_x + em_sz + 3.0 > max_w {
                    push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                }
                cur_runs.push(RichRun::Emote {
                    x: cur_x + 1.0,
                    size: em_sz,
                    token,
                    url,
                });
                cur_h = cur_h.max(em_sz + 3.0);
                cur_x += em_sz + 3.0;
            }
            CommentRichSegment::Link { display, target } => {
                let mut rem = display.as_str();
                while !rem.is_empty() {
                    let avail = if cur_x <= 0.1 {
                        max_w
                    } else {
                        (max_w - cur_x).max(0.0)
                    };
                    if cur_x > 0.0 && avail < font_size * 1.5 {
                        push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                        continue;
                    }
                    let (mut take_b, mut take_w) =
                        r.fit_single_line_prefix_bytes(rem, avail, font_size, 500);
                    if cur_x > 0.0 && take_b < rem.len() {
                        push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                        let (fb, fw) = r.fit_single_line_prefix_bytes(rem, max_w, font_size, 500);
                        take_b = fb;
                        take_w = fw;
                    }
                    if take_b == 0 {
                        break;
                    }
                    cur_runs.push(RichRun::Link {
                        x: cur_x,
                        w: take_w,
                        text: rem[..take_b].to_string(),
                        target: target.clone(),
                    });
                    cur_x += take_w + 1.0;
                    rem = &rem[take_b..];
                    if !rem.is_empty() {
                        push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
                    }
                }
            }
        }
    }
    if !cur_runs.is_empty() || lines.is_empty() {
        push_line(&mut lines, &mut cur_runs, &mut cur_x, &mut cur_h);
    }
    lines
}

/// Measures the exact wrapped height (DIP) of a comment body including inline Bilibili emotes and links.
#[allow(dead_code)]
pub(in crate::app_ui) fn measure_rich_comment_height(
    r: &mut D2DRenderer,
    item: &SongCommentItem,
    max_w: f32,
    font_size: f32,
) -> f32 {
    if !has_rich_comment_tokens(item) {
        return r.measure_wrapped_text_height_raw(&item.content, max_w, font_size, 400);
    }
    let lines = layout_rich_comment_lines(r, item, max_w, font_size);
    lines
        .iter()
        .map(|l| l.height)
        .sum::<f32>()
        .max((font_size * 1.48).round())
}

impl AppUi {
    /// Renders pre-laid-out rich comment lines (cached across frames for 0 per-frame layout work).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_rich_comment_lines(
        &mut self,
        r: &mut D2DRenderer,
        lines: &[RichLayoutLine],
        rect: RectF,
        clip_r: RectF,
        font_size: f32,
        text_color: Color,
        link_color: Color,
        is_light: bool,
    ) {
        let (mx, my) = self.mouse_pos;
        let allow_hov = clip_r.contains(mx, my);
        let mut y = rect.y;

        for line in lines {
            if y > rect.bottom() + 4.0 {
                break;
            }
            for run in &line.runs {
                match run {
                    RichRun::Text { x, w, text } => {
                        r.draw_text_raw(
                            text,
                            RectF::new(rect.x + *x, y, *w + 4.0, line.height),
                            font_size,
                            400,
                            text_color,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    RichRun::Link { x, w, text, target } => {
                        let lr = RectF::new(
                            rect.x + *x,
                            y,
                            (*w + 2.0).min(rect.w - *x),
                            line.height,
                        );
                        let hov = allow_hov && lr.contains(mx, my);
                        if hov {
                            r.fill_rounded_rect(
                                RectF::new(lr.x - 2.0, lr.y + 1.0, lr.w + 4.0, lr.h - 2.0),
                                4.0,
                                link_color.with_alpha(if is_light { 0.12 } else { 0.18 }),
                            );
                        }
                        r.draw_text_raw(
                            text,
                            RectF::new(lr.x, lr.y, lr.w + 4.0, lr.h),
                            font_size,
                            500,
                            link_color,
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if hov
                            || matches!(
                                target,
                                CommentLinkTarget::Url(_) | CommentLinkTarget::Timestamp(_)
                            )
                        {
                            let uy = lr.center_y() + font_size * 0.56;
                            r.draw_line(
                                lr.x,
                                uy,
                                (lr.x + *w).min(rect.right()),
                                uy,
                                link_color.with_alpha(if hov { 0.90 } else { 0.36 }),
                                0.9,
                            );
                        }
                        if let Some(cr) = intersect_rect(lr, clip_r) {
                            self.hit_regions.push(HitRegion {
                                rect: cr,
                                action: UiAction::OpenCommentLink(target.clone()),
                            });
                        }
                    }
                    RichRun::Emote {
                        x,
                        size,
                        token,
                        url,
                    } => {
                        let er = RectF::new(
                            rect.x + *x,
                            y + (line.height - *size) * 0.5,
                            *size,
                            *size,
                        );
                        let mut drew = false;
                        if !url.trim().is_empty() {
                            if !r.has_artwork(url, false) {
                                self.request_artwork_sized(
                                    r,
                                    url,
                                    false,
                                    if *size > 28.0 { 160 } else { 96 },
                                );
                            }
                            drew = r.draw_rounded_artwork(url, false, er, 4.0, 1.0);
                        }
                        if !drew {
                            // Crisp rounded fallback badge while emote artwork fetches (or offline)
                            r.fill_rounded_rect(
                                er,
                                5.0,
                                BILI_PINK.with_alpha(if is_light { 0.14 } else { 0.22 }),
                            );
                            r.stroke_rounded_rect(
                                er,
                                5.0,
                                BILI_PINK.with_alpha(0.45),
                                0.8,
                            );
                            let short = token
                                .trim_start_matches('[')
                                .trim_end_matches(']')
                                .chars()
                                .take(if *size > 28.0 { 4 } else { 2 })
                                .collect::<String>();
                            r.draw_text_raw(
                                &short,
                                er,
                                if *size > 28.0 { 10.2 } else { 8.4 },
                                600,
                                bili_pink_text(is_light),
                                TextAlign::Center,
                                true,
                                false,
                            );
                        }
                    }
                }
            }
            y += line.height;
        }
    }

    /// Renders a comment body with inline Bilibili emotes and clickable Bilibili-blue links
    /// (timestamps, BV/av IDs, jump_url, URLs, and `@mentions`).
    #[allow(clippy::too_many_arguments, dead_code)]
    pub(in crate::app_ui) fn draw_rich_comment_body(
        &mut self,
        r: &mut D2DRenderer,
        item: &SongCommentItem,
        rect: RectF,
        clip_r: RectF,
        font_size: f32,
        text_color: Color,
        link_color: Color,
        is_light: bool,
    ) {
        if !has_rich_comment_tokens(item) {
            r.draw_text_raw(
                &item.content,
                rect,
                font_size,
                400,
                text_color,
                TextAlign::Left,
                false,
                true,
            );
            return;
        }
        let lines = layout_rich_comment_lines(r, item, rect.w, font_size);
        self.draw_rich_comment_lines(
            r, &lines, rect, clip_r, font_size, text_color, link_color, is_light,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::whole_words;

    #[test]
    fn comment_lines_break_between_words() {
        // The line has room up to the middle of "wonderful".
        assert_eq!(whole_words("hello wonderful day", 9, false), 6);
        // A word that fills the line alone is cut; behind other text it moves to the next line.
        assert_eq!(whole_words("incomprehensibilities", 8, false), 8);
        assert_eq!(whole_words("incomprehensibilities", 8, true), 0);
        // Chinese breaks anywhere, but a closing mark takes the character before it along.
        assert_eq!(whole_words("今天天气很好", 12, false), 12);
        assert_eq!(whole_words("今天天气，很好", 12, false), 9);
        assert_eq!(whole_words("exact", 5, false), 5);
    }
}
