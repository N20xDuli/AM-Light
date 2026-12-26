//! Native Direct2D Bilibili homepage & sidebar (`page_bili_home.rs`).
//!
//! Modeled directly on `bilibili.com` for both Dark and Light appearances (`Theme::is_light()`),
//! strictly excluding ads, shopping, VIP/membership promos, and creator-upload entries.

use super::page_bili_ui::land;
use super::sidebar::{SIDEBAR_FOOTER_H, SIDEBAR_FOOTER_MARGIN};
use super::*;
use crate::bilibili_api::BiliFeedVideoItem;
use crate::i18n::ui_label;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Bilibili signature sakura pink (`#FB7299`).
pub const BILI_PINK: Color = Color::rgb(251, 114, 153);
/// Bilibili signature sky blue (`#00AEEC`).
pub const BILI_BLUE: Color = Color::rgb(0, 174, 236);
/// Higher-contrast pink for text on light `#FFFFFF` / `#F7F9FC` surfaces.
pub const BILI_PINK_TEXT_LIGHT: Color = Color::rgb(217, 56, 107);

/// Labels strictly excluded from all Bilibili navigation, badges, and visible copy.
pub const BILI_EXCLUDED_LABELS: &[&str] = &[
    "广告",
    "推广",
    "会员购",
    "创作中心",
    "大会员",
    "投稿",
    "下载客户端",
    "游戏中心",
];

const BILI_EXTRA_EXCLUDED_TOKENS: &[&str] = &["赞助", "漫展", "周边", "创作者", "B币"];
const CAROUSEL_SLIDES: usize = 5;
const CAROUSEL_AUTO_ADVANCE: Duration = Duration::from_secs(6);
/// How far the carousel has to be dragged before letting go turns the page.
const CAROUSEL_DRAG_TURN: f32 = 56.0;

#[inline]
pub fn bili_surface(is_light: bool) -> Color {
    if is_light {
        Color::rgb(255, 255, 255)
    } else {
        Color::rgb(24, 25, 30)
    }
}

#[inline]
pub fn bili_pill_bg(is_light: bool) -> Color {
    if is_light {
        Color::rgb(241, 242, 243)
    } else {
        Color::rgb(34, 36, 42)
    }
}

#[inline]
pub fn bili_pill_hover(is_light: bool) -> Color {
    if is_light {
        Color::rgb(227, 229, 231)
    } else {
        Color::rgb(46, 49, 58)
    }
}

#[inline]
pub fn bili_border(is_light: bool) -> Color {
    if is_light {
        Color::rgba(15, 23, 42, 0.09)
    } else {
        Color::rgba(255, 255, 255, 0.09)
    }
}

#[inline]
pub fn bili_text_primary(is_light: bool) -> Color {
    if is_light {
        Color::rgb(24, 25, 28)
    } else {
        Color::rgb(242, 243, 245)
    }
}

#[inline]
pub fn bili_text_secondary(is_light: bool) -> Color {
    if is_light {
        Color::rgb(82, 87, 96)
    } else {
        Color::rgb(174, 178, 188)
    }
}

#[inline]
pub fn bili_text_muted(is_light: bool) -> Color {
    if is_light {
        Color::rgb(104, 110, 118)
    } else {
        Color::rgb(138, 143, 154)
    }
}

#[inline]
pub(in crate::app_ui) fn bili_pink_text(is_light: bool) -> Color {
    if is_light {
        BILI_PINK_TEXT_LIGHT
    } else {
        BILI_PINK
    }
}

#[inline]
pub(in crate::app_ui) fn bili_blue_text(is_light: bool) -> Color {
    if is_light {
        Color::rgb(0, 128, 184)
    } else {
        BILI_BLUE
    }
}

/// Active feed view inside the Bilibili homepage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BiliHomeTab {
    #[default]
    Recommend,
    Popular,
    Ranking(u32),
    Partition {
        rid: u32,
        label: &'static str,
    },
}

impl BiliHomeTab {
    pub fn cache_key(self) -> String {
        match self {
            Self::Recommend => "recommend".to_string(),
            Self::Popular => "popular".to_string(),
            Self::Ranking(rid) => format!("ranking:{rid}"),
            Self::Partition { rid, .. } => format!("partition:{rid}"),
        }
    }

    pub fn heading(self) -> String {
        match self {
            Self::Recommend => "为你推荐".to_string(),
            Self::Popular => "全站热门".to_string(),
            Self::Ranking(0) => "全站排行榜".to_string(),
            Self::Ranking(rid) => {
                let name = BILI_RANKING_TABS
                    .iter()
                    .find_map(|&(lbl, id)| (id == rid).then_some(lbl))
                    .unwrap_or("分区");
                format!("{name}排行榜")
            }
            Self::Partition { label, .. } => format!("{label}分区"),
        }
    }
}

/// Partition entry in the 2-row homepage channel bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BiliChannelSpec {
    pub label: &'static str,
    pub rid: u32,
}

/// 18 clean Bilibili partitions matching `bilibili.com` (2 rows × 9 columns on wide viewports).
pub const BILI_CHANNELS: &[BiliChannelSpec] = &[
    BiliChannelSpec { label: "番剧", rid: 13 },
    BiliChannelSpec { label: "国创", rid: 167 },
    BiliChannelSpec { label: "动画", rid: 1 },
    BiliChannelSpec { label: "音乐", rid: 3 },
    BiliChannelSpec { label: "舞蹈", rid: 129 },
    BiliChannelSpec { label: "游戏", rid: 4 },
    BiliChannelSpec { label: "知识", rid: 36 },
    BiliChannelSpec { label: "科技", rid: 188 },
    BiliChannelSpec { label: "运动", rid: 234 },
    BiliChannelSpec { label: "汽车", rid: 223 },
    BiliChannelSpec { label: "生活", rid: 160 },
    BiliChannelSpec { label: "美食", rid: 211 },
    BiliChannelSpec { label: "动物圈", rid: 217 },
    BiliChannelSpec { label: "鬼畜", rid: 119 },
    BiliChannelSpec { label: "时尚", rid: 155 },
    BiliChannelSpec { label: "娱乐", rid: 5 },
    BiliChannelSpec { label: "影视", rid: 181 },
    BiliChannelSpec { label: "纪录片", rid: 177 },
];

const BILI_RANKING_TABS: &[(&str, u32)] = &[
    ("全站", 0),
    ("动画", 1),
    ("音乐", 3),
    ("舞蹈", 129),
    ("游戏", 4),
    ("知识", 36),
    ("科技", 188),
    ("生活", 160),
    ("美食", 211),
    ("影视", 181),
    ("鬼畜", 119),
];

const BILI_HEADER_NAV: &[(&str, BiliHomeTab)] = &[
    ("首页", BiliHomeTab::Recommend),
    ("番剧", BiliHomeTab::Partition { rid: 13, label: "番剧" }),
    ("国创", BiliHomeTab::Partition { rid: 167, label: "国创" }),
    ("音乐", BiliHomeTab::Partition { rid: 3, label: "音乐" }),
    ("科技", BiliHomeTab::Partition { rid: 188, label: "科技" }),
    ("知识", BiliHomeTab::Partition { rid: 36, label: "知识" }),
    ("热门", BiliHomeTab::Popular),
];

const BILI_HEADER_QUICK_LABELS: &[&str] = &["消息", "动态", "收藏", "历史"];
const BILI_SIDEBAR_PRIMARY_LABELS: &[&str] = &["首页", "热门", "动态", "消息"];
const BILI_SIDEBAR_MINE_LABELS: &[&str] = &[
    "收藏",
    "历史记录",
    "稍后再看",
    "音乐专区",
    "音乐电台",
    "可视化",
];

pub fn bili_sidebar_visible_labels() -> Vec<&'static str> {
    let mut out = Vec::with_capacity(
        BILI_SIDEBAR_PRIMARY_LABELS.len() + BILI_SIDEBAR_MINE_LABELS.len() + 2,
    );
    out.extend_from_slice(BILI_SIDEBAR_PRIMARY_LABELS);
    out.push("我的");
    out.extend_from_slice(BILI_SIDEBAR_MINE_LABELS);
    out.push("收藏夹");
    out
}

pub fn bili_home_channel_labels() -> Vec<&'static str> {
    BILI_CHANNELS.iter().map(|c| c.label).collect()
}

pub fn bili_header_visible_labels() -> Vec<&'static str> {
    let mut out = Vec::with_capacity(BILI_HEADER_NAV.len() + BILI_HEADER_QUICK_LABELS.len());
    out.extend(BILI_HEADER_NAV.iter().map(|&(label, _)| label));
    out.extend_from_slice(BILI_HEADER_QUICK_LABELS);
    out
}

/// UI state for the native Bilibili homepage feed & hero carousel.
#[derive(Clone, Debug)]
pub struct BiliHomeUiState {
    pub active_tab: BiliHomeTab,
    pub feed_items: Vec<BiliFeedVideoItem>,
    pub feed_loading: bool,
    pub feed_error: Option<String>,
    pub fresh_idx: u32,
    pub popular_page: u32,
    pub has_more: bool,
    pub carousel_idx: usize,
    pub carousel_last_advance: Instant,
    pub carousel_hovered: bool,
    /// Position in slides. May run past either end while it goes round.
    pub carousel_pos: lyrics::Spring1D,
    /// The set of slides `carousel_pos` belongs to.
    pub carousel_deck: u64,
    pub carousel_rect: RectF,
    /// On screen and going to turn by itself.
    pub carousel_waiting: bool,
    /// First entry of the feed on screen, to notice a new list in place of the old one.
    pub feed_head: u64,
    /// Last entry of the list that asked for its next page by itself.
    pub auto_more_at: u64,
    /// Counts the frames in which something on a Bilibili page moved.
    pub motion_seq: u32,
    pub hot_search_hint: String,
    pub feed_epoch: u64,
    pub partition_cache: HashMap<String, Vec<BiliFeedVideoItem>>,
}

impl Default for BiliHomeUiState {
    fn default() -> Self {
        Self {
            active_tab: BiliHomeTab::Recommend,
            feed_items: Vec::new(),
            feed_loading: false,
            feed_error: None,
            fresh_idx: 1,
            popular_page: 1,
            has_more: true,
            carousel_idx: 0,
            carousel_last_advance: Instant::now(),
            carousel_hovered: false,
            carousel_pos: lyrics::Spring1D::paced(0.0, pace::CARDS),
            carousel_deck: 0,
            carousel_rect: RectF::default(),
            carousel_waiting: false,
            feed_head: 0,
            auto_more_at: 0,
            motion_seq: 0,
            hot_search_hint: String::new(),
            feed_epoch: 0,
            partition_cache: HashMap::new(),
        }
    }
}

impl BiliHomeUiState {
    /// Steps the carousel towards `carousel_idx`, the short way round, and returns its position.
    /// `drag` is how many slides the pointer has pulled it away.
    fn step_carousel(
        &mut self,
        deck: u64,
        count: usize,
        drag: Option<f32>,
        reduce_motion: bool,
        dt: f32,
    ) -> f32 {
        let n = count.max(1) as f32;
        let idx = (self.carousel_idx % count.max(1)) as f32;
        let pos = &mut self.carousel_pos;
        if self.carousel_deck != deck {
            self.carousel_deck = deck;
            pos.snap(idx);
        }
        let mut turn = (idx - pos.target).rem_euclid(n);
        if turn > n * 0.5 {
            turn -= n;
        }
        pos.target += turn;
        if let Some(pulled) = drag {
            pos.value = pos.target + pulled;
            pos.velocity = 0.0;
            return pos.value;
        }
        if reduce_motion {
            pos.snap(pos.target);
        } else if pos.value != pos.target {
            pos.step(dt);
            if (pos.value - pos.target).abs() < 0.001 && pos.velocity.abs() < 0.02 {
                pos.snap(pos.target);
            }
        }
        if pos.value == pos.target {
            pos.snap(idx);
        }
        pos.value
    }
}

/// Formats play/danmaku/like counts using Bilibili's `万` / `亿` shorthand.
pub fn format_bili_count(n: u64) -> String {
    if n >= 100_000_000 {
        let s = format!("{:.1}", n as f64 / 100_000_000.0);
        format!("{}亿", s.strip_suffix(".0").unwrap_or(&s))
    } else if n >= 10_000 {
        let s = format!("{:.1}", n as f64 / 10_000.0);
        format!("{}万", s.strip_suffix(".0").unwrap_or(&s))
    } else {
        n.to_string()
    }
}

/// Formats video duration in seconds as `MM:SS` or `H:MM:SS`.
pub fn format_bili_duration(sec: f64) -> String {
    let total = if sec.is_finite() && sec > 0.0 {
        sec.floor() as u64
    } else {
        0
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn unix_ts_to_ymd_cst(ts: i64) -> (i64, u32, u32) {
    // UTC+8 matches bilibili.com web dates without pulling in a timezone crate.
    let days = ts.saturating_add(8 * 3600).div_euclid(86_400);
    // Howard Hinnant's proleptic Gregorian `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Formats a Unix timestamp as `MM-DD` (current year) or `YYYY-MM-DD` (earlier years).
pub fn format_bili_pubdate(ts: i64, _reason: Option<&str>) -> String {
    if ts <= 0 {
        return String::new();
    }
    let (y, m, d) = unix_ts_to_ymd_cst(ts);
    let cur_year = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|dur| unix_ts_to_ymd_cst(dur.as_secs() as i64).0);
    if cur_year == Some(y) {
        format!("{m:02}-{d:02}")
    } else {
        format!("{y}-{m:02}-{d:02}")
    }
}

/// Responsive 16:9 video card grid column count for the Bilibili homepage & social grids.
pub fn bili_grid_columns(inner_w: f32) -> usize {
    if inner_w >= 1220.0 {
        5
    } else if inner_w >= 840.0 {
        4
    } else if inner_w >= 580.0 {
        3
    } else {
        2
    }
}

/// Measures of the video card grid for a page width.
#[derive(Clone, Copy, Debug)]
pub(in crate::app_ui) struct BiliGrid {
    pub cols: usize,
    pub gap_x: f32,
    pub gap_y: f32,
    pub col_w: f32,
    pub cover_h: f32,
    pub card_h: f32,
}

impl BiliGrid {
    pub(in crate::app_ui) fn new(w: f32) -> Self {
        let cols = bili_grid_columns(w);
        let gap_x = 16.0;
        let col_w = ((w - gap_x * (cols - 1) as f32) / cols as f32).max(140.0);
        let cover_h = (col_w * 9.0 / 16.0).round();
        Self { cols, gap_x, gap_y: 20.0, col_w, cover_h, card_h: cover_h + 68.0 }
    }

    /// Place of card `i` in a grid that starts at `x0`, `y`.
    pub(in crate::app_ui) fn card(&self, x0: f32, y: f32, i: usize) -> RectF {
        RectF::new(
            x0 + (i % self.cols) as f32 * (self.col_w + self.gap_x),
            y + (i / self.cols) as f32 * (self.card_h + self.gap_y),
            self.col_w,
            self.card_h,
        )
    }

    pub(in crate::app_ui) fn height(&self, count: usize) -> f32 {
        count.div_ceil(self.cols) as f32 * (self.card_h + self.gap_y)
    }

    /// The carousel: two columns wide, ending with the covers of the second row.
    fn hero_rect(&self, x0: f32, y: f32) -> RectF {
        RectF::new(
            x0,
            y,
            self.col_w * 2.0 + self.gap_x,
            self.card_h + self.gap_y + self.cover_h,
        )
    }
}

#[inline]
pub(in crate::app_ui) fn format_unread_badge(count: u32) -> String {
    if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    }
}

#[inline]
pub(in crate::app_ui) fn bili_badge_is_excluded(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    BILI_EXCLUDED_LABELS.iter().any(|k| trimmed.contains(k))
        || BILI_EXTRA_EXCLUDED_TOKENS
            .iter()
            .any(|k| trimmed.contains(k))
}

#[inline]
fn extract_bvid_and_cid(raw_id: &str, catalog_id: Option<&str>) -> (String, Option<u64>) {
    let source = if let Some(rest) = raw_id.trim().strip_prefix("bili:") {
        rest
    } else if !raw_id.trim().is_empty() {
        raw_id.trim()
    } else {
        catalog_id.map(str::trim).unwrap_or("")
    };
    if let Some((bv, cid_s)) = source.split_once(':') {
        (bv.trim().to_string(), cid_s.trim().parse::<u64>().ok())
    } else {
        (source.to_string(), None)
    }
}

pub(in crate::app_ui) fn bili_item_from_track(track: &AgentTrackInput) -> BiliFeedVideoItem {
    let (bvid, cid) = extract_bvid_and_cid(&track.id, track.catalog_id.as_deref());
    BiliFeedVideoItem {
        bvid,
        cid,
        title: track.name.clone(),
        author: track.artist_name.clone(),
        author_mid: 0,
        author_face: None,
        cover_url: track.artwork_url.clone(),
        duration_sec: track.duration_sec,
        play_count: 0,
        danmaku_count: 0,
        pubdate: 0,
        reason: None,
        typename: String::new(),
        track_input: track.clone(),
    }
}

fn bili_item_from_platform_card(card: &PlatformCard) -> Option<BiliFeedVideoItem> {
    if card.kind != "bili-video" || card.title.contains("会员购") {
        return None;
    }
    if let Some(ref badge) = card.badge {
        if !badge.trim().is_empty() && bili_badge_is_excluded(badge) {
            return None;
        }
    }
    let track_input = match card.track_input.clone() {
        Some(t) => t,
        None => {
            let trimmed = card.id.trim();
            let id = if trimmed.starts_with("bili:") {
                trimmed.to_string()
            } else {
                format!("bili:{trimmed}")
            };
            AgentTrackInput {
                id,
                catalog_id: Some(trimmed.to_string()),
                kind: Some("bili-video".to_string()),
                name: card.title.clone(),
                artist_name: card.subtitle.clone(),
                artwork_url: card.artwork_url.clone(),
                ..Default::default()
            }
        }
    };
    let (bvid, cid) = extract_bvid_and_cid(
        if card.id.trim().is_empty() {
            &track_input.id
        } else {
            &card.id
        },
        track_input.catalog_id.as_deref(),
    );
    let reason = card
        .badge
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !bili_badge_is_excluded(s))
        .map(str::to_string);
    Some(BiliFeedVideoItem {
        bvid,
        cid,
        title: card.title.clone(),
        author: card.subtitle.clone(),
        author_mid: 0,
        author_face: None,
        cover_url: card.artwork_url.clone(),
        duration_sec: track_input.duration_sec,
        play_count: card.play_count.unwrap_or(0),
        danmaku_count: 0,
        pubdate: 0,
        reason,
        typename: String::new(),
        track_input,
    })
}

fn draw_unread_pill(r: &mut D2DRenderer, right_x: f32, cy: f32, count: u32) {
    if count == 0 {
        return;
    }
    let label = format_unread_badge(count);
    let tw = r.measure_single_line_text_width(&label, 10.5, 700);
    let pw = (tw + 10.0).max(18.0);
    let ph = 18.0;
    let rect = RectF::new(right_x - pw, cy - ph * 0.5, pw, ph);
    r.fill_rounded_rect(rect, ph * 0.5, BILI_PINK);
    r.draw_text(
        &label,
        rect,
        10.5,
        700,
        Color::rgb(255, 255, 255),
        TextAlign::Center,
        true,
        false,
    );
}

#[inline]
fn avatar_initial(name: &str, fallback: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| fallback.to_string())
}

impl AppUi {
    /// Whether the pointer is on `rect` and not on the top bar that covers the page.
    #[inline]
    pub(in crate::app_ui) fn bili_page_hover(&self, rect: RectF) -> bool {
        self.mouse_pos.1 >= TOP_BAR_GUARD_H && rect.contains(self.mouse_pos.0, self.mouse_pos.1)
    }

    /// Renders a circular Bilibili user/UP avatar with graceful fallback initial.
    pub(in crate::app_ui) fn draw_bili_avatar_circle(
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
            self.request_artwork_sized(r, u, false, target_px);
            drew = r.draw_rounded_artwork(u, false, rect, radius, 1.0);
        }
        if !drew {
            r.fill_circle(rect.center_x(), rect.center_y(), radius, fallback_bg);
            let ch = avatar_initial(fallback_name, "B");
            r.draw_text(
                &ch,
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

    /// Renders a compact bordered/tinted rounded pill button used across Bilibili pages.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_bili_pill_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        hover_ns: &str,
        hover_id: &str,
        icon: Option<SfIcon>,
        label: &str,
        active: bool,
        action: UiAction,
    ) {
        let is_light = Theme::is_light();
        let hov = self.bili_page_hover(rect);
        let key = fnv1a_hover_key(hover_ns, hover_id);
        let hov_t = self.eval_hover_alpha(key, hov);
        let act_t = self.eval_bili_slide(!key, if active { 1.0 } else { 0.0 }, 0.01);
        let radius = (rect.h * 0.5).min(8.0);
        let bg = bili_surface(is_light)
            .lerp(bili_pill_hover(is_light), hov_t)
            .lerp(BILI_PINK.with_alpha(if is_light { 0.13 } else { 0.22 }), act_t);
        let border = bili_border(is_light).lerp(BILI_PINK.with_alpha(0.55), act_t);
        let fg = bili_text_secondary(is_light)
            .lerp(bili_text_primary(is_light), hov_t)
            .lerp(bili_pink_text(is_light), act_t);
        r.fill_rounded_rect(rect, radius, bg);
        r.stroke_rounded_rect(rect, radius, border, 1.0);
        if let Some(ic) = icon {
            let ic_sz = 13.0;
            let tw = r.measure_single_line_text_width(&ui_label(label), 12.2, if active { 600 } else { 500 });
            let total = ic_sz + 5.0 + tw;
            let sx = (rect.center_x() - total * 0.5).max(rect.x + 8.0);
            r.draw_icon(
                ic,
                RectF::new(sx, rect.center_y() - ic_sz * 0.5, ic_sz, ic_sz),
                fg,
            );
            let tr = RectF::new(sx + ic_sz + 5.0, rect.y, (rect.right() - sx - ic_sz - 11.0).max(8.0), rect.h);
            r.push_clip(tr);
            r.draw_text(&ui_label(label), tr, 12.2, if active { 600 } else { 500 }, fg, TextAlign::Left, true, false);
            r.pop_clip();
        } else {
            let tr = rect.inset(8.0, 0.0);
            r.push_clip(tr);
            r.draw_text(&ui_label(label), tr, 12.2, if active { 600 } else { 500 }, fg, TextAlign::Center, true, false);
            r.pop_clip();
        }
        self.hit_regions.push(HitRegion { rect, action });
    }

    /// Renders an inline error banner or card with a `重试` action button.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_bili_error_card(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        err: &str,
        compact: bool,
        retry_action: UiAction,
    ) -> f32 {
        let is_light = Theme::is_light();
        let err_col = if is_light {
            Color::rgb(196, 36, 48)
        } else {
            Color::rgb(255, 118, 112)
        };
        if compact {
            let h = 42.0;
            let card = RectF::new(x0, y, w, h);
            r.fill_rounded_rect(card, 9.0, err_col.with_alpha(if is_light { 0.08 } else { 0.12 }));
            r.stroke_rounded_rect(card, 9.0, err_col.with_alpha(0.32), 1.0);
            let btn = RectF::new(card.right() - 78.0, card.y + 7.0, 68.0, 28.0);
            let tr = RectF::new(card.x + 14.0, card.y, (btn.x - card.x - 22.0).max(60.0), card.h);
            r.push_clip(tr);
            r.draw_text(err, tr, 12.5, 500, bili_text_primary(is_light), TextAlign::Left, true, false);
            r.pop_clip();
            self.draw_bili_pill_button(r, btn, "bili_err", "retry_c", None, "重试", false, retry_action);
            return y + h + 12.0;
        }
        let card_w = w.min(460.0);
        let card_h = 152.0;
        let card = RectF::new(x0 + (w - card_w) * 0.5, y + 28.0, card_w, card_h);
        r.fill_rounded_rect(card, 12.0, bili_surface(is_light));
        r.stroke_rounded_rect(card, 12.0, bili_border(is_light), 1.0);
        r.draw_text(
            "加载失败",
            RectF::new(card.x + 20.0, card.y + 24.0, card.w - 40.0, 24.0),
            16.0,
            700,
            bili_text_primary(is_light),
            TextAlign::Center,
            true,
            false,
        );
        let msg_r = RectF::new(card.x + 24.0, card.y + 52.0, card.w - 48.0, 38.0);
        r.push_clip(msg_r);
        r.draw_text(
            err,
            msg_r,
            12.8,
            400,
            bili_text_secondary(is_light),
            TextAlign::Center,
            true,
            true,
        );
        r.pop_clip();
        let btn = RectF::new(card.center_x() - 48.0, card.y + 100.0, 96.0, 32.0);
        let hov =
            self.mouse_pos.1 >= TOP_BAR_GUARD_H && btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_err", "retry"), hov);
        r.fill_rounded_rect(
            btn,
            16.0,
            BILI_PINK.lerp(Color::rgb(255, 134, 168), hov_t),
        );
        r.draw_text(
            "重试",
            btn,
            13.0,
            600,
            Color::rgb(255, 255, 255),
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: btn,
            action: retry_action,
        });
        card.bottom() + 24.0
    }

    /// Renders a responsive 16:9 skeleton placeholder grid matching Bilibili video cards.
    /// `hero` leaves room for the carousel in the first two rows.
    pub(in crate::app_ui) fn draw_bili_skeleton_grid(
        &self,
        r: &D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        rows: usize,
        hero: bool,
    ) -> f32 {
        let grid = BiliGrid::new(w);
        let win_h = r.logical_height();
        let hero = hero && grid.cols >= 4;
        if hero {
            let a = self.skeleton_pulse_alpha(0.0);
            r.fill_rounded_rect(grid.hero_rect(x0, y), 10.0, Theme::ink(a));
        }
        let mut cur_y = y;
        for row in 0..rows {
            if cur_y + grid.card_h >= -60.0 && cur_y <= win_h + 80.0 {
                let first = if hero && row < 2 { 2 } else { 0 };
                for col in first..grid.cols {
                    let cx = x0 + col as f32 * (grid.col_w + grid.gap_x);
                    let a = self.skeleton_pulse_alpha(row as f32 * 0.42 + col as f32 * 0.22);
                    let cover = RectF::new(cx, cur_y, grid.col_w, grid.cover_h);
                    r.fill_rounded_rect(cover, 8.0, Theme::ink(a));
                    let t1_w = grid.col_w * (0.76 + ((row * 3 + col) % 3) as f32 * 0.07);
                    for (dy, bar_w, bar_h, dim) in [
                        (10.0, t1_w, 13.0, 0.9),
                        (29.0, grid.col_w * 0.54, 13.0, 0.78),
                        (50.0, grid.col_w * 0.36, 11.0, 0.62),
                    ] {
                        r.fill_rounded_rect(
                            RectF::new(cx, cover.bottom() + dy, bar_w, bar_h),
                            4.0,
                            Theme::ink(a * dim),
                        );
                    }
                }
            }
            cur_y += grid.card_h + grid.gap_y;
        }
        cur_y
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_sidebar_nav_row(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        sb_w: f32,
        y: f32,
        nav_clip: RectF,
        key: &str,
        hide_key: &str,
        label: &str,
        icon: SfIcon,
        active: bool,
        badge_count: u32,
        hidden: bool,
        edit_t: f32,
        action: UiAction,
    ) -> f32 {
        let step_h = if hidden { 37.0 * edit_t } else { 37.0 };
        let row = RectF::new(x0 + 10.0, y, sb_w - 20.0, 36.0);
        if row.bottom() < nav_clip.y || row.y > nav_clip.bottom() || nav_clip.h <= 0.5 {
            return y + step_h;
        }
        let is_light = Theme::is_light();
        let hideable = key != "home";
        let is_hov = nav_clip.contains(self.mouse_pos.0, self.mouse_pos.1)
            && row.contains(self.mouse_pos.0, self.mouse_pos.1);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_sb_row", key), is_hov);
        if (!active || edit_t > 0.05) && hov_t > 0.005 {
            let rh = Theme::row_hover();
            r.fill_rounded_rect(row, 9.0, rh.with_alpha(rh.a * hov_t));
        }

        let vis_alpha = if hidden { 0.38 * edit_t } else { 1.0 };
        let ic_rect = RectF::new(row.x + 10.0, row.y + 8.5, 19.0, 19.0);
        if icon == SfIcon::Visualizer {
            self.last_sidebar_eq_rect = intersect_rect(ic_rect.inset(-2.5, -2.5), nav_clip);
        }
        let show_live_viz = (self.route == PageRoute::Visualizer || self.settings.live_eq_icon_spectrum)
            && self.eq_bars_smooth.iter().any(|&v| v > 0.02);
        let ic_col = if active {
            BILI_PINK.with_alpha(vis_alpha)
        } else {
            bili_text_secondary(is_light)
                .lerp(BILI_PINK, hov_t * 0.55)
                .with_alpha(vis_alpha)
        };
        if icon == SfIcon::Visualizer && show_live_viz {
            let eq5 = self.eq_bars_smooth;
            r.draw_live_equalizer_bars(ic_rect.inset(1.0, 1.5), ic_col, &eq5, true);
        } else {
            r.draw_icon(icon, ic_rect, ic_col);
        }

        let right_pad = if edit_t > 0.02 {
            34.0
        } else if badge_count > 0 {
            44.0
        } else {
            14.0
        };
        let text_r = RectF::new(row.x + 38.0, row.y, (row.w - 38.0 - right_pad).max(32.0), row.h);
        r.push_clip(text_r);
        r.draw_text(
            &ui_label(label),
            text_r,
            14.0,
            if active { 600 } else { 400 },
            if active {
                bili_pink_text(is_light).with_alpha(vis_alpha)
            } else {
                bili_text_primary(is_light).with_alpha(vis_alpha)
            },
            TextAlign::Left,
            true,
            false,
        );
        r.pop_clip();

        if badge_count > 0 && edit_t <= 0.05 {
            draw_unread_pill(r, row.right() - 10.0, row.center_y(), badge_count);
        }
        if edit_t > 0.02 && hideable {
            let s = 0.65 + 0.35 * edit_t;
            let chk = RectF::new(row.right() - 26.0, row.y + 9.0, 18.0, 18.0);
            if !hidden {
                r.fill_circle(
                    chk.center_x(),
                    chk.center_y(),
                    9.0 * s,
                    BILI_PINK.with_alpha(edit_t),
                );
                r.draw_icon(
                    SfIcon::Check,
                    chk.inset(9.0 - 5.5 * s, 9.0 - 5.5 * s),
                    Color::rgba(255, 255, 255, edit_t),
                );
            } else {
                r.stroke_circle(
                    chk.center_x(),
                    chk.center_y(),
                    8.5 * s,
                    bili_text_muted(is_light).with_alpha(edit_t),
                    1.2,
                );
            }
        }

        if let Some(clipped) = intersect_rect(row, nav_clip) {
            if self.sidebar_edit_mode && hideable {
                self.hit_regions.push(HitRegion {
                    rect: clipped,
                    action: UiAction::ToggleSidebarItemHidden(hide_key.to_string()),
                });
            } else if !hidden {
                self.hit_regions.push(HitRegion {
                    rect: clipped,
                    action,
                });
            }
        }
        y + step_h
    }

    /// Renders the native Bilibili sidebar contents after `draw_ipad_sidebar` paints the backdrop.
    pub(in crate::app_ui) fn draw_bili_sidebar(
        &mut self,
        r: &mut D2DRenderer,
        sb: RectF,
        is_floating: bool,
    ) {
        let is_light = Theme::is_light();
        let x0 = sb.x;
        let (tb_inset, top_y, btn_h) = self.sidebar_header_metrics(sb, is_floating);
        let pad_x = tb_inset;
        let btn_r = btn_h * 0.5;
        let edit_t = self.sidebar_edit_spring.value.clamp(0.0, 1.0);

        // Top Header Row: Left `编辑` pill + `纯音乐` mode switch + Right Sidebar Collapse Circle.
        let collapse_btn = RectF::new(sb.right() - tb_inset - btn_h, top_y, btn_h, btn_h);
        let edit_pill = RectF::new(x0 + tb_inset, top_y, 54.0, btn_h);
        let edit_hov = self.sidebar_header_pill_hovered(edit_pill);
        r.draw_liquid_glass_button(
            edit_pill,
            btn_r,
            if self.sidebar_edit_mode {
                GlassBtnVariant::Tinted(BILI_PINK)
            } else {
                GlassBtnVariant::Regular
            },
            edit_hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        r.draw_text(
            if self.sidebar_edit_mode { "完成" } else { "编辑" },
            edit_pill,
            13.0,
            600,
            if self.sidebar_edit_mode {
                Color::rgb(255, 255, 255)
            } else {
                bili_text_primary(is_light)
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: edit_pill,
            action: UiAction::ToggleSidebarEdit,
        });

        let mode_x = edit_pill.right() + 6.0;
        let mode_w = (collapse_btn.x - mode_x - 6.0).clamp(58.0, 82.0);
        let mode_pill = RectF::new(mode_x, top_y, mode_w, btn_h);
        let mode_hov = self.sidebar_header_pill_hovered(mode_pill);
        r.draw_liquid_glass_button(
            mode_pill,
            btn_r,
            GlassBtnVariant::Regular,
            mode_hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        let mode_ic = RectF::new(mode_pill.x + 8.0, mode_pill.center_y() - 6.5, 13.0, 13.0);
        r.draw_icon(SfIcon::MusicNote, mode_ic, BILI_PINK);
        r.draw_text(
            "纯音乐",
            RectF::new(
                mode_ic.right() + 3.0,
                mode_pill.y,
                (mode_pill.right() - mode_ic.right() - 7.0).max(24.0),
                mode_pill.h,
            ),
            12.2,
            600,
            bili_text_primary(is_light),
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: mode_pill,
            action: UiAction::ToggleBiliUiMode,
        });

        let col_hov = self.sidebar_header_pill_hovered(collapse_btn);
        r.draw_liquid_glass_button(
            collapse_btn,
            btn_r,
            GlassBtnVariant::Regular,
            col_hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        r.draw_icon(
            SfIcon::SidebarLeft,
            collapse_btn.inset(8.0, 8.0),
            bili_text_primary(is_light),
        );
        self.hit_regions.push(HitRegion {
            rect: collapse_btn,
            action: UiAction::ToggleSidebar,
        });

        let mut y = top_y + btn_h + 12.0;

        // Search Bar Capsule (mirrors sidebar.rs:690-802 so typing, IME, selection & Ctrl+F match).
        let sbox = RectF::new(x0 + pad_x, y, sb.w - pad_x * 2.0, 36.0);
        self.search_box_rect = sbox;
        r.fill_rounded_rect(sbox, 18.0, Theme::sidebar_pill());
        if self.search_focused {
            r.stroke_rounded_rect(sbox, 18.0, BILI_PINK.with_alpha(0.75), 1.2);
        } else {
            r.stroke_rounded_rect(sbox, 18.0, bili_border(is_light), 0.75);
        }
        r.draw_icon(
            SfIcon::Search,
            RectF::new(sbox.x + 12.0, sbox.y + 9.5, 17.0, 17.0),
            BILI_PINK,
        );

        let text_vp = RectF::new(sbox.x + 36.0, sbox.y, (sbox.w - 64.0).max(24.0), sbox.h);
        self.search_cursor = self.clamp_search_byte_idx(self.search_cursor);
        if self.search_char_xs_query != self.search_query {
            self.search_char_xs = r.compute_single_line_char_xs(&self.search_query, 14.0, 400);
            self.search_char_xs_query = self.search_query.clone();
        }
        let total_text_w = self.search_char_xs.last().map(|&(_, x)| x).unwrap_or(0.0);
        let caret_rel_x = self.search_byte_to_x(self.search_cursor);
        let max_scroll = (total_text_w - text_vp.w + 6.0).max(0.0);
        if total_text_w <= text_vp.w - 4.0 {
            self.search_scroll_x = 0.0;
        } else {
            if caret_rel_x - self.search_scroll_x > text_vp.w - 6.0 {
                self.search_scroll_x = caret_rel_x - (text_vp.w - 6.0);
            } else if caret_rel_x - self.search_scroll_x < 2.0 {
                self.search_scroll_x = (caret_rel_x - 2.0).max(0.0);
            }
            self.search_scroll_x = self.search_scroll_x.clamp(0.0, max_scroll);
        }

        r.push_clip(text_vp);
        if self.search_query.is_empty() {
            r.draw_text(
                "搜索视频、UP 主或 BV 号",
                text_vp,
                13.0,
                400,
                if self.search_focused {
                    bili_text_muted(is_light)
                } else {
                    bili_text_secondary(is_light)
                },
                TextAlign::Left,
                true,
                false,
            );
        } else {
            if self.search_focused {
                if let Some((s0, s1)) = self.search_selection_range() {
                    let sx0 = text_vp.x + self.search_byte_to_x(s0) - self.search_scroll_x;
                    let sx1 = text_vp.x + self.search_byte_to_x(s1) - self.search_scroll_x;
                    let sel_h = 20.0;
                    let sel_y = sbox.y + (sbox.h - sel_h) * 0.5;
                    r.fill_rounded_rect(
                        RectF::new(sx0, sel_y, (sx1 - sx0).max(2.0), sel_h),
                        4.0,
                        BILI_PINK.with_alpha(0.32),
                    );
                }
            }
            let draw_w = total_text_w.max(text_vp.w) + 12.0;
            r.draw_text(
                &self.search_query,
                RectF::new(text_vp.x - self.search_scroll_x, text_vp.y, draw_w, text_vp.h),
                14.0,
                400,
                bili_text_primary(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
        if self.search_focused {
            let caret_h = 17.0f32;
            let caret_y = sbox.y + (sbox.h - caret_h) * 0.5;
            let caret_x = (text_vp.x + caret_rel_x - self.search_scroll_x)
                .clamp(text_vp.x, text_vp.right() - 1.6);
            self.search_caret_screen_x = caret_x;
            r.fill_rounded_rect(RectF::new(caret_x, caret_y, 1.6, caret_h), 0.8, BILI_PINK);
        }
        r.pop_clip();

        self.hit_regions.push(HitRegion {
            rect: sbox,
            action: UiAction::FocusSearch,
        });
        if !self.search_query.is_empty() {
            let clr = RectF::new(sbox.right() - 28.0, sbox.y + 6.0, 22.0, 24.0);
            r.draw_text(
                "×",
                clr,
                15.0,
                600,
                bili_text_secondary(is_light),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: clr,
                action: UiAction::ClearSearch,
            });
        }

        y += 46.0;

        // Scrollable navigation list (reserve 58px for bottom account/settings footer).
        let nav_clip = RectF::new(x0, y, sb.w - 1.0, (sb.bottom() - y - 58.0).max(80.0));
        self.sidebar_nav_rect = nav_clip;
        r.push_clip(nav_clip);

        let nav_origin_y = y;
        y -= self.sidebar_scroll_y;

        // Gliding pink-tinted active-row selection pill.
        let sel_pill_alpha = self.sidebar_sel_alpha_spring.value.clamp(0.0, 1.0);
        if self.sidebar_sel_initialized && sel_pill_alpha > 0.008 {
            let sel_y = nav_origin_y + self.sidebar_sel_y_spring.value - self.sidebar_scroll_y;
            let sel_pill = RectF::new(x0 + 10.0, sel_y, sb.w - 20.0, 36.0);
            if sel_pill.bottom() >= nav_clip.y && sel_pill.y <= nav_clip.bottom() {
                let base_a = if is_light { 0.13 } else { 0.19 };
                r.fill_rounded_rect(sel_pill, 9.0, BILI_PINK.with_alpha(base_a * sel_pill_alpha));
            }
        }

        let mut found_sel_rel_y: Option<f32> = None;
        let is_pop_or_rank = matches!(
            self.bili_home.active_tab,
            BiliHomeTab::Popular | BiliHomeTab::Ranking(_)
        );
        let unread_total = self.bili_social.unread.total();

        let primary_rows = [
            (
                "home",
                "首页",
                SfIcon::House,
                self.route == PageRoute::Home && !is_pop_or_rank,
                0u32,
                UiAction::SelectBiliHomeTab(BiliHomeTab::Recommend),
            ),
            (
                "popular",
                "热门",
                SfIcon::Flame,
                self.route == PageRoute::Home && is_pop_or_rank,
                0u32,
                UiAction::SelectBiliHomeTab(BiliHomeTab::Popular),
            ),
            (
                "dynamic",
                "动态",
                SfIcon::Sparkles,
                self.route == PageRoute::BiliDynamic,
                0u32,
                UiAction::Navigate(PageRoute::BiliDynamic),
            ),
            (
                "messages",
                "消息",
                SfIcon::Bell,
                self.route == PageRoute::BiliMessages,
                unread_total,
                UiAction::Navigate(PageRoute::BiliMessages),
            ),
        ];
        for (key, label, icon, active, badge, action) in primary_rows {
            let hide_key = format!("bili_{key}");
            let hidden =
                key != "home" && self.settings.hidden_sidebar_keys.iter().any(|k| k == &hide_key);
            if hidden && edit_t <= 0.005 {
                continue;
            }
            let vis_act = active && !hidden && !self.sidebar_edit_mode;
            if vis_act {
                found_sel_rel_y = Some(y - nav_origin_y + self.sidebar_scroll_y);
            }
            y = self.draw_bili_sidebar_nav_row(
                r,
                x0,
                sb.w,
                y,
                nav_clip,
                key,
                &hide_key,
                label,
                icon,
                vis_act,
                badge,
                hidden,
                edit_t,
                action,
            );
        }

        y += 10.0;
        let mine_hdr = RectF::new(x0 + pad_x + 4.0, y, sb.w - pad_x * 2.0 - 8.0, 24.0);
        if mine_hdr.bottom() >= nav_clip.y && mine_hdr.y <= nav_clip.bottom() {
            r.draw_text(
                &ui_label("我的"),
                mine_hdr,
                12.0,
                600,
                bili_text_muted(is_light),
                TextAlign::Left,
                true,
                false,
            );
        }
        y += 26.0;

        let is_toview = matches!(
            &self.route,
            PageRoute::ContainerDetail { kind, .. } if kind == "bili-toview"
        );
        let mine_rows = [
            (
                "fav",
                "收藏",
                SfIcon::Star,
                self.route == PageRoute::BiliFavorites,
                UiAction::Navigate(PageRoute::BiliFavorites),
            ),
            (
                "recent",
                "历史记录",
                SfIcon::Clock,
                self.route == PageRoute::LibRecent,
                UiAction::Navigate(PageRoute::LibRecent),
            ),
            (
                "toview",
                "稍后再看",
                SfIcon::QueueList,
                is_toview,
                UiAction::Navigate(PageRoute::ContainerDetail {
                    kind: "bili-toview".to_string(),
                    id: "toview".to_string(),
                    title_hint: "稍后再看".to_string(),
                }),
            ),
            (
                "browse",
                "音乐专区",
                SfIcon::MusicNote,
                self.route == PageRoute::Browse,
                UiAction::Navigate(PageRoute::Browse),
            ),
            (
                "radio",
                "音乐电台",
                SfIcon::Radio,
                self.route == PageRoute::Radio,
                UiAction::Navigate(PageRoute::Radio),
            ),
            (
                "viz",
                "可视化",
                SfIcon::Visualizer,
                self.route == PageRoute::Visualizer,
                UiAction::Navigate(PageRoute::Visualizer),
            ),
        ];
        for (key, label, icon, active, action) in mine_rows {
            let hide_key = format!("bili_{key}");
            let hidden = self.settings.hidden_sidebar_keys.iter().any(|k| k == &hide_key);
            if hidden && edit_t <= 0.005 {
                continue;
            }
            let vis_act = active && !hidden && !self.sidebar_edit_mode;
            if vis_act {
                found_sel_rel_y = Some(y - nav_origin_y + self.sidebar_scroll_y);
            }
            y = self.draw_bili_sidebar_nav_row(
                r,
                x0,
                sb.w,
                y,
                nav_clip,
                key,
                &hide_key,
                label,
                icon,
                vis_act,
                0,
                hidden,
                edit_t,
                action,
            );
        }

        // Collapsible `收藏夹` quick list (up to 12 folders from `sidebar_playlists`).
        y += 10.0;
        let pl_t = self.sec_playlists_spring.value.clamp(0.0, 1.0);
        let pl_hdr = RectF::new(x0 + pad_x, y, sb.w - pad_x * 2.0, 28.0);
        if pl_hdr.bottom() >= nav_clip.y && pl_hdr.y <= nav_clip.bottom() {
            let ph_hov = nav_clip.contains(self.mouse_pos.0, self.mouse_pos.1)
                && pl_hdr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let ph_t = self.eval_hover_alpha(fnv1a_hover_key("bili_sb_hdr", "favs"), ph_hov);
            if ph_t > 0.01 {
                let rh = Theme::row_hover();
                r.fill_rounded_rect(
                    RectF::new(x0 + 10.0, pl_hdr.y, sb.w - 20.0, pl_hdr.h),
                    7.0,
                    rh.with_alpha(rh.a * 0.65 * ph_t),
                );
            }
            let hdr_col = bili_text_muted(is_light).lerp(bili_text_primary(is_light), ph_t * 0.65);
            r.draw_text(
                "收藏夹",
                RectF::new(pl_hdr.x + 4.0, pl_hdr.y, 120.0, 28.0),
                12.0,
                600,
                hdr_col,
                TextAlign::Left,
                true,
                false,
            );
            r.draw_chevron_morph(
                RectF::new(pl_hdr.right() - 18.0, pl_hdr.y + 7.5, 13.0, 13.0),
                pl_t,
                hdr_col,
            );
            if let Some(clipped) = intersect_rect(pl_hdr, nav_clip) {
                self.hit_regions.push(HitRegion {
                    rect: clipped,
                    action: UiAction::ToggleSectionPlaylists,
                });
            }
        }
        y += 30.0;

        if pl_t > 0.004 {
            let pls_own = std::mem::take(&mut self.sidebar_playlists);
            let fav_indices: Vec<usize> = pls_own
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    !matches!(
                        p.kind.as_str(),
                        "bili-toview" | "bili-history" | "bili-dynamic"
                    )
                })
                .take(12)
                .map(|(i, _)| i)
                .collect();
            let shown = fav_indices.len();
            let full_h = if shown == 0 { 28.0 } else { shown as f32 * 37.0 };
            let vis_h = full_h * pl_t;
            let sec_box = RectF::new(x0, y, sb.w - 1.0, vis_h);
            let sec_clip = intersect_rect(sec_box, nav_clip).unwrap_or_default();
            let pushed_sec = pl_t < 0.996;
            if pushed_sec && sec_clip.h > 0.5 {
                r.push_clip(sec_clip);
            }
            let active_clip = if pushed_sec { sec_clip } else { nav_clip };
            let row_alpha = pl_t.powf(0.65);
            let mut inner_y = y - (1.0 - pl_t) * 6.0;

            if !pushed_sec || sec_clip.h > 0.5 {
                if shown == 0 {
                    r.draw_text(
                        "暂无收藏夹",
                        RectF::new(x0 + pad_x + 4.0, inner_y, sb.w - pad_x * 2.0, 26.0),
                        12.0,
                        400,
                        bili_text_muted(is_light).with_alpha(row_alpha),
                        TextAlign::Left,
                        true,
                        false,
                    );
                } else {
                    for &idx in &fav_indices {
                        let pl = &pls_own[idx];
                        let row = RectF::new(x0 + 10.0, inner_y, sb.w - 20.0, 36.0);
                        let is_sel = matches!(
                            &self.route,
                            PageRoute::ContainerDetail { kind, id, .. }
                                if (kind == "bili-fav" || kind == &pl.kind) && id == &pl.id
                        );
                        if is_sel && pl_t > 0.45 {
                            found_sel_rel_y = Some(inner_y - nav_origin_y + self.sidebar_scroll_y);
                        }
                        if row.bottom() >= active_clip.y && row.y <= active_clip.bottom() {
                            let is_hov = active_clip.h > 1.0
                                && active_clip.contains(self.mouse_pos.0, self.mouse_pos.1)
                                && row.contains(self.mouse_pos.0, self.mouse_pos.1);
                            let hov_t =
                                self.eval_hover_alpha(fnv1a_hover_key("bili_sb_pl", &pl.id), is_hov);
                            if !is_sel && hov_t > 0.005 {
                                let rh = Theme::row_hover();
                                r.fill_rounded_rect(row, 9.0, rh.with_alpha(rh.a * hov_t * row_alpha));
                            }
                            let ic_r = RectF::new(row.x + 11.0, row.center_y() - 8.0, 16.0, 16.0);
                            r.draw_icon(
                                SfIcon::Folder,
                                ic_r,
                                if is_sel {
                                    BILI_PINK.with_alpha(row_alpha)
                                } else {
                                    bili_text_muted(is_light).with_alpha(row_alpha)
                                },
                            );
                            let show_dots = pl_t > 0.55 && hov_t > 0.05;
                            let tr = RectF::new(
                                row.x + 36.0,
                                row.y,
                                (row.w - if show_dots { 64.0 } else { 44.0 }).max(32.0),
                                row.h,
                            );
                            r.push_clip(tr);
                            r.draw_text(
                                &pl.title,
                                tr,
                                13.2,
                                if is_sel { 600 } else { 400 },
                                if is_sel {
                                    bili_pink_text(is_light).with_alpha(row_alpha)
                                } else {
                                    bili_text_primary(is_light).with_alpha(row_alpha)
                                },
                                TextAlign::Left,
                                true,
                                false,
                            );
                            r.pop_clip();

                            let dots_r = RectF::new(row.right() - 26.0, row.center_y() - 12.0, 24.0, 24.0);
                            if show_dots {
                                let d_hov = dots_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                                if d_hov {
                                    r.fill_rounded_rect(dots_r, 12.0, Theme::ink(0.10 * row_alpha));
                                }
                                r.draw_icon(
                                    SfIcon::MoreDots,
                                    dots_r.inset(4.5, 4.5),
                                    bili_text_secondary(is_light).with_alpha(hov_t * row_alpha),
                                );
                            }
                            if pl_t > 0.55 {
                                if let Some(clipped) = intersect_rect(row, active_clip) {
                                    self.hit_regions.push(HitRegion {
                                        rect: clipped,
                                        action: UiAction::Navigate(PageRoute::ContainerDetail {
                                            kind: pl.kind.clone(),
                                            id: pl.id.clone(),
                                            title_hint: pl.title.clone(),
                                        }),
                                    });
                                }
                                if show_dots {
                                    if let Some(d_clip) = intersect_rect(dots_r, active_clip) {
                                        self.hit_regions.push(HitRegion {
                                            rect: d_clip,
                                            action: UiAction::OpenPlaylistCardContextMenu {
                                                card: pl.clone(),
                                                anchor: dots_r,
                                            },
                                        });
                                    }
                                }
                            }
                        }
                        inner_y += 37.0;
                    }
                }
            }
            self.sidebar_playlists = pls_own;
            if pushed_sec && sec_clip.h > 0.5 {
                r.pop_clip();
            }
            y += vis_h;
        }

        // Update sliding selection pill spring target.
        if let Some(rel_y) = found_sel_rel_y {
            if !self.sidebar_sel_initialized
                || self.sidebar_sel_alpha_spring.value < 0.08
                || self.settings.reduce_motion
            {
                self.sidebar_sel_y_spring.snap(rel_y);
                self.sidebar_sel_initialized = true;
            } else {
                self.sidebar_sel_y_spring.target = rel_y;
            }
            self.sidebar_sel_alpha_spring.target = 1.0;
            if self.settings.reduce_motion {
                self.sidebar_sel_alpha_spring.snap(1.0);
            }
        } else {
            self.sidebar_sel_alpha_spring.target = 0.0;
            if self.settings.reduce_motion {
                self.sidebar_sel_alpha_spring.snap(0.0);
            }
        }

        let nav_total_h = (y + self.sidebar_scroll_y) - nav_origin_y + 8.0;
        self.sidebar_max_scroll_y = (nav_total_h - nav_clip.h).max(0.0);
        if self.sidebar_scroll_target_y > self.sidebar_max_scroll_y {
            self.sidebar_scroll_target_y = self.sidebar_max_scroll_y;
        }
        if self.sidebar_scroll_y > self.sidebar_max_scroll_y {
            self.sidebar_scroll_y = self.sidebar_max_scroll_y;
        }
        r.pop_clip();

        // Bottom account/settings footer (concentric corner radii, zero VIP tags).
        let layout = std::sync::Arc::clone(self.ui_layout.active(
            self.plugins_ui.effective_safe_mode().bypass_third_party_plugins,
        ));
        if layout.sidebar.hide_footer {
            return;
        }
        let foot_full = RectF::new(
            x0 + SIDEBAR_FOOTER_MARGIN,
            sb.bottom() - SIDEBAR_FOOTER_H - SIDEBAR_FOOTER_MARGIN,
            sb.w - SIDEBAR_FOOTER_MARGIN * 2.0,
            SIDEBAR_FOOTER_H,
        );
        let (foot, transfer_ring_btn, settings_btn) =
            self.sidebar_footer_layout_rects(foot_full);
        let settings_sz = settings_btn.h;
        let footer_anchor = RectF::new(
            foot.x,
            foot_full.y,
            (settings_btn.right() - foot.x).max(foot.w),
            foot_full.h,
        );
        self.sidebar_footer_popover_anchor = footer_anchor;
        let base_radii = self.sidebar_footer_corner_radii(is_floating);
        let foot_radii = if self.settings.sidebar_footer_capsule_button {
            [SIDEBAR_FOOTER_H * 0.5; 4]
        } else {
            [base_radii[0], base_radii[1], base_radii[1], base_radii[3]]
        };
        let is_popover_open = self.show_sidebar_footer_popover;
        let is_settings_open = self.route == PageRoute::Settings || self.show_settings_overlay;
        let has_playback_err = self.playback_mismatch_unread_count > 0;
        let foot_hov = foot.contains(self.mouse_pos.0, self.mouse_pos.1);
        let foot_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_sb_foot", "settings"), foot_hov);
        let err_red = if is_light {
            Color::rgb(215, 0, 21)
        } else {
            Color::rgb(255, 105, 97)
        };
        if self.settings.sidebar_buttons_recessed {
            r.draw_recessed_well(
                foot,
                foot_radii[0],
                foot_hov,
                self.mouse_down && foot_hov,
                has_playback_err.then_some(err_red),
                !self.glass_off(),
                self.glass_off(),
            );
        } else if has_playback_err {
            let err_bg = if is_popover_open {
                err_red.with_alpha(0.20)
            } else {
                err_red.with_alpha(0.11 + 0.07 * foot_hov_t)
            };
            r.fill_asymmetric_rounded_rect(foot, foot_radii, err_bg);
            r.stroke_asymmetric_rounded_rect(foot, foot_radii, err_red.with_alpha(0.45), 1.0);
        } else if is_popover_open {
            r.fill_asymmetric_rounded_rect(foot, foot_radii, BILI_PINK.with_alpha(if is_light { 0.13 } else { 0.19 }));
        } else if foot_hov_t > 0.004 {
            let rh = Theme::row_hover();
            r.fill_asymmetric_rounded_rect(foot, foot_radii, rh.with_alpha(rh.a * foot_hov_t));
        }

        let av_cx = foot.x + 22.0;
        let av_cy = foot.center_y();
        let (avatar_url, user_name) = self.sidebar_footer_user_identity(PlaybackBackend::Bilibili);
        self.draw_sidebar_footer_avatar(
            r,
            av_cx,
            av_cy,
            PlaybackBackend::Bilibili,
            avatar_url.as_deref(),
            has_playback_err,
        );
        self.draw_sidebar_footer_labels(
            r,
            foot,
            PlaybackBackend::Bilibili,
            user_name.as_deref(),
            has_playback_err,
            bili_text_primary(is_light),
            bili_text_secondary(is_light),
            err_red,
        );
        self.hit_regions.push(HitRegion {
            rect: foot,
            action: UiAction::ToggleSidebarFooterPopover,
        });

        if let Some(ring_btn) = transfer_ring_btn {
            self.draw_sidebar_footer_transfer_progress_ring(r, ring_btn);
        }

        let _ = is_settings_open;
        let theme_hov = settings_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let theme_hov_t =
            self.eval_hover_alpha(fnv1a_hover_key("bili_sb_foot", "theme_toggle"), theme_hov);
        let theme_r = settings_sz * 0.5;
        let next_mode = if is_light {
            AppThemeMode::Dark
        } else {
            AppThemeMode::Light
        };
        if self.settings.sidebar_buttons_recessed {
            r.draw_recessed_well(
                settings_btn,
                theme_r,
                theme_hov,
                self.mouse_down && theme_hov,
                None,
                !self.glass_off(),
                self.glass_off(),
            );
        } else if theme_hov_t > 0.004 {
            let rh = Theme::row_hover();
            r.fill_rounded_rect(settings_btn, theme_r, rh.with_alpha(rh.a * theme_hov_t));
        }
        r.draw_theme_contrast_disc(
            settings_btn.center_x(),
            settings_btn.center_y(),
            9.0,
            is_light,
        );
        self.hit_regions.push(HitRegion {
            rect: settings_btn,
            action: UiAction::SetThemeMode(next_mode),
        });
    }

    fn draw_bili_home_header(&mut self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        let is_light = Theme::is_light();
        let h = 46.0;
        let bar = RectF::new(x0, y, w, h);
        if bar.bottom() < -16.0 || bar.y > r.logical_height() + 32.0 {
            return y + h + 16.0;
        }
        r.fill_rounded_rect(bar, 10.0, bili_surface(is_light));
        r.stroke_rounded_rect(bar, 10.0, bili_border(is_light), 1.0);

        let pad = 12.0;
        let inner_l = bar.x + pad;
        let inner_r = bar.right() - pad;
        let quick_label_w = BILI_HEADER_QUICK_LABELS
            .iter()
            .map(|label| r.measure_single_line_text_width(&ui_label(label), 10.5, 500))
            .fold(0.0, f32::max);
        // Icons only when the window is narrow or the words are long in this language.
        let compact_right = w < 820.0 || quick_label_w > 60.0;
        let q_btn_w = if compact_right { 32.0 } else { (quick_label_w + 6.0).max(40.0) };
        let q_gap = 4.0;
        let av_sz = 28.0;
        let right_w = 4.0 * q_btn_w + 3.0 * q_gap + 10.0 + av_sz;
        let right_x = inner_r - right_w;

        // Measure how many left navigation links fit alongside the search trigger pill.
        let active_tab = self.bili_home.active_tab;
        let nav_gap = 4.0;
        let mut nav_widths = [0.0f32; BILI_HEADER_NAV.len()];
        for (i, &(label, _)) in BILI_HEADER_NAV.iter().enumerate() {
            nav_widths[i] = r.measure_single_line_text_width(&ui_label(label), 13.5, 600) + 14.0;
        }
        let min_search_w = if w >= 720.0 { 180.0 } else { 120.0 };
        let max_left_w = (right_x - inner_l - min_search_w - 28.0).max(52.0);
        let mut shown_nav = 0usize;
        let mut used_left_w = 0.0f32;
        for &nw in &nav_widths {
            let next = if shown_nav == 0 { nw } else { used_left_w + nav_gap + nw };
            if next <= max_left_w || shown_nav == 0 {
                used_left_w = next;
                shown_nav += 1;
            } else {
                break;
            }
        }

        let mut nx = inner_l;
        let mut active_nav = None;
        let mut nav_mid = [0.0f32; BILI_HEADER_NAV.len()];
        for (i, &(label, tab)) in BILI_HEADER_NAV.iter().take(shown_nav).enumerate() {
            let nw = nav_widths[i];
            let nr = RectF::new(nx, bar.y + 4.0, nw, bar.h - 8.0);
            let is_act = match (tab, active_tab) {
                (BiliHomeTab::Popular, BiliHomeTab::Popular | BiliHomeTab::Ranking(_)) => true,
                _ => tab == active_tab,
            };
            let hov = self.bili_page_hover(nr);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_hdr_nav", label), hov);
            let act_t = self.eval_bili_slide(
                fnv1a_hover_key("bili_hdr_nav_on", label),
                if is_act { 1.0 } else { 0.0 },
                0.01,
            );
            let col = bili_text_primary(is_light).lerp(bili_pink_text(is_light), hov_t.max(act_t));
            r.draw_text(
                &ui_label(label),
                nr,
                13.5,
                if is_act { 600 } else { 500 },
                col,
                TextAlign::Center,
                true,
                false,
            );
            nav_mid[i] = nr.center_x();
            if is_act {
                active_nav = Some(i);
            }
            self.hit_regions.push(HitRegion {
                rect: nr,
                action: UiAction::SelectBiliHomeTab(tab),
            });
            nx += nw + nav_gap;
        }
        self.draw_bili_nav_underline(r, &nav_mid[..shown_nav], active_nav, bar.bottom() - 4.0);

        // Center search trigger pill (dispatches FocusSearch to reuse sidebar IME input).
        let mid_l = inner_l + used_left_w + 14.0;
        let mid_avail = (right_x - mid_l - 14.0).max(0.0);
        if mid_avail >= 96.0 {
            let sw = mid_avail.clamp(96.0, 400.0);
            let sx = mid_l + (mid_avail - sw) * 0.5;
            let sr = RectF::new(sx, bar.center_y() - 16.0, sw, 32.0);
            let s_hov = self.bili_page_hover(sr);
            let s_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_hdr", "search"), s_hov);
            r.fill_rounded_rect(
                sr,
                16.0,
                bili_pill_bg(is_light).lerp(bili_pill_hover(is_light), s_hov_t * 0.7),
            );
            r.stroke_rounded_rect(sr, 16.0, bili_border(is_light), 1.0);
            let hint = if !self.search_query.is_empty() {
                self.search_query.clone()
            } else if !self.bili_home.hot_search_hint.trim().is_empty() {
                self.bili_home.hot_search_hint.clone()
            } else {
                "搜索你想看的内容".to_string()
            };
            let hint_r = RectF::new(sr.x + 14.0, sr.y, (sr.w - 42.0).max(20.0), sr.h);
            r.push_clip(hint_r);
            r.draw_text(
                &hint,
                hint_r,
                12.8,
                400,
                if !self.search_query.is_empty() {
                    bili_text_primary(is_light)
                } else {
                    bili_text_muted(is_light)
                },
                TextAlign::Left,
                true,
                false,
            );
            r.pop_clip();
            r.draw_icon(
                SfIcon::Search,
                RectF::new(sr.right() - 26.0, sr.center_y() - 7.5, 15.0, 15.0),
                bili_text_secondary(is_light).lerp(BILI_PINK, s_hov_t),
            );
            self.hit_regions.push(HitRegion {
                rect: sr,
                action: UiAction::FocusSearch,
            });
        }

        // Right quick action cluster (strictly filtered: 消息 / 动态 / 收藏 / 历史 / Avatar).
        let unread_total = self.bili_social.unread.total();
        let quick_items = [
            ("消息", SfIcon::Bell, unread_total, PageRoute::BiliMessages),
            ("动态", SfIcon::Sparkles, 0, PageRoute::BiliDynamic),
            ("收藏", SfIcon::Star, 0, PageRoute::BiliFavorites),
            ("历史", SfIcon::Clock, 0, PageRoute::LibRecent),
        ];
        let mut qx = right_x;
        for (label, icon, badge, route) in quick_items {
            let qr = RectF::new(qx, bar.y + 4.0, q_btn_w, bar.h - 8.0);
            let q_hov = self.bili_page_hover(qr);
            let q_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_hdr_q", label), q_hov);
            if q_hov_t > 0.01 {
                r.fill_rounded_rect(qr, 7.0, Theme::ink(0.05 * q_hov_t));
            }
            let fg = bili_text_secondary(is_light).lerp(bili_pink_text(is_light), q_hov_t);
            if compact_right {
                r.draw_icon(icon, RectF::new(qr.center_x() - 8.0, qr.center_y() - 8.0, 16.0, 16.0), fg);
            } else {
                r.draw_icon(icon, RectF::new(qr.center_x() - 7.5, qr.y + 4.0, 15.0, 15.0), fg);
                r.draw_text(
                    &ui_label(label),
                    RectF::new(qr.x, qr.y + 21.0, qr.w, 14.0),
                    10.5,
                    500,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            if badge > 0 {
                let badge_str = format_unread_badge(badge);
                let bw = (r.measure_single_line_text_width(&badge_str, 8.8, 700) + 6.0).max(13.0);
                let br = RectF::new(qr.right() - bw + 2.0, qr.y + 1.0, bw, 13.0);
                r.fill_rounded_rect(br, 6.5, BILI_PINK);
                r.draw_text(
                    &badge_str,
                    br,
                    8.8,
                    700,
                    Color::rgb(255, 255, 255),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            self.hit_regions.push(HitRegion {
                rect: qr,
                action: UiAction::Navigate(route),
            });
            qx += q_btn_w + q_gap;
        }

        let av_r = RectF::new(inner_r - av_sz, bar.center_y() - av_sz * 0.5, av_sz, av_sz);
        let logged_in = self.bili_account.logged_in || !self.settings.bili_cookie.trim().is_empty();
        if logged_in {
            let av_url = self.bili_account.avatar_url.clone();
            let nick = if !self.bili_account.nickname.trim().is_empty() {
                self.bili_account.nickname.clone()
            } else {
                self.settings.bili_nickname.clone()
            };
            self.draw_bili_avatar_circle(r, av_r, av_url.as_deref(), &nick, BILI_PINK, 96);
        } else {
            r.fill_circle(
                av_r.center_x(),
                av_r.center_y(),
                av_sz * 0.5,
                BILI_PINK.with_alpha(if is_light { 0.14 } else { 0.24 }),
            );
            r.stroke_circle(av_r.center_x(), av_r.center_y(), av_sz * 0.5, BILI_PINK.with_alpha(0.55), 1.0);
            r.draw_text(
                &ui_label("登录"),
                av_r,
                9.5,
                700,
                bili_pink_text(is_light),
                TextAlign::Center,
                true,
                false,
            );
        }
        self.hit_regions.push(HitRegion {
            rect: av_r,
            action: UiAction::Navigate(PageRoute::Settings),
        });

        y + h + 16.0
    }

    /// The line below the chosen header link. It slides between links and stretches on the way.
    fn draw_bili_nav_underline(
        &mut self,
        r: &mut D2DRenderer,
        mids: &[f32],
        active: Option<usize>,
        y: f32,
    ) {
        if mids.is_empty() {
            return;
        }
        let pos_key = fnv1a_hover_key("bili_hdr_nav", "line");
        let shown_t = self.eval_bili_slide(
            fnv1a_hover_key("bili_hdr_nav", "line_on"),
            if active.is_some() { 1.0 } else { 0.0 },
            0.01,
        );
        let last = (mids.len() - 1) as f32;
        let pos = match active {
            // Coming back after a tab without a link here: appear in place.
            Some(i) if shown_t < 0.35 => {
                self.seg_slide_anims.insert(pos_key, i as f32);
                i as f32
            }
            Some(i) => self.eval_bili_slide(pos_key, i as f32, land::UNIT),
            None => self.seg_slide_anims.get(&pos_key).copied().unwrap_or(0.0),
        }
        .clamp(0.0, last);
        if shown_t <= 0.01 {
            return;
        }
        let lo = pos.floor();
        let part = pos - lo;
        let (a, b) = (mids[lo as usize], mids[pos.ceil() as usize]);
        let w = 20.0 + 14.0 * (part * (1.0 - part) * 4.0);
        r.fill_rounded_rect(
            RectF::new(a + (b - a) * part - w * 0.5, y, w, 2.5),
            1.25,
            BILI_PINK.with_alpha(shown_t),
        );
    }

    fn draw_bili_channel_strip(&mut self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        let is_light = Theme::is_light();
        let strip_h = 62.0;

        // Left 3 circular quick-entry icons: 动态 / 热门 / 榜单.
        let quick_entries = [
            (
                "动态",
                Color::rgb(240, 119, 117),
                SfIcon::Sparkles,
                UiAction::Navigate(PageRoute::BiliDynamic),
            ),
            (
                "热门",
                Color::rgb(255, 112, 67),
                SfIcon::Flame,
                UiAction::SelectBiliHomeTab(BiliHomeTab::Popular),
            ),
            (
                "榜单",
                Color::rgb(89, 202, 115),
                SfIcon::Grid,
                UiAction::SelectBiliHomeTab(BiliHomeTab::Ranking(0)),
            ),
        ];
        if y + strip_h < -16.0 || y > r.logical_height() + 32.0 {
            return y + strip_h + 18.0;
        }
        let entry_w = quick_entries
            .iter()
            .map(|e| r.measure_single_line_text_width(&ui_label(e.0), 12.0, 500))
            .fold(46.0, |a: f32, b| a.max(b + 4.0));
        let entry_gap = 12.0;
        let mut ex = x0;
        for (label, bg, icon, action) in quick_entries {
            let er = RectF::new(ex, y + 1.0, entry_w, strip_h - 2.0);
            let hov = self.bili_page_hover(er);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_ch_q", label), hov);
            let cr = RectF::new(er.center_x() - 20.0, er.y, 40.0, 40.0);
            r.fill_circle(
                cr.center_x(),
                cr.center_y(),
                20.0,
                bg.lerp(Color::rgb(255, 255, 255), hov_t * 0.14),
            );
            r.draw_icon(icon, cr.inset(10.0, 10.0), Color::rgb(255, 255, 255));
            r.draw_text(
                &ui_label(label),
                RectF::new(er.x, cr.bottom() + 4.0, er.w, 16.0),
                12.0,
                500,
                bili_text_primary(is_light).lerp(bili_pink_text(is_light), hov_t),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion { rect: er, action });
            ex += entry_w + entry_gap;
        }
        let left_end = x0 + 3.0 * entry_w + 2.0 * entry_gap;

        // Right utility column: `换一换`, `稍后再看` (plus `Hi-Res` on wide screens).
        let show_hires = w >= 1160.0;
        let toview = ui_label("稍后再看");
        let toview_text_w = r.measure_single_line_text_width(&toview, 11.8, 500);
        let toview_w = if show_hires {
            (toview_text_w + 16.0).max(76.0)
        } else {
            (toview_text_w + 32.0).max(104.0)
        };
        let util_w = if show_hires { toview_w + 64.0 } else { toview_w };
        let util_x = x0 + w - util_w;
        let div_x = util_x - 14.0;
        r.draw_line(div_x, y + 8.0, div_x, y + strip_h - 8.0, bili_border(is_light), 1.0);

        let refresh_r = RectF::new(util_x, y + 3.0, util_w, 28.0);
        self.draw_bili_pill_button(
            r,
            refresh_r,
            "bili_ch_u",
            "refresh",
            Some(SfIcon::Refresh),
            "换一换",
            false,
            UiAction::RefreshBiliHomeFeed,
        );

        let sub_y = y + 36.0;
        let toview_r = RectF::new(util_x, sub_y - 1.0, toview_w, 26.0);
        let tv_hov = self.bili_page_hover(toview_r);
        let tv_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_ch_u", "toview"), tv_hov);
        let tv_bg = bili_pill_bg(is_light).lerp(BILI_PINK.with_alpha(0.14), tv_hov_t);
        let tv_bd = bili_border(is_light).lerp(BILI_PINK.with_alpha(0.45), tv_hov_t);
        r.fill_rounded_rect(toview_r, 6.0, tv_bg);
        r.stroke_rounded_rect(toview_r, 6.0, tv_bd, 1.0);
        let tv_fg = bili_text_secondary(is_light).lerp(bili_pink_text(is_light), tv_hov_t);
        if show_hires {
            r.draw_text_raw(&toview, toview_r, 11.8, 500, tv_fg, TextAlign::Center, true, false);
        } else {
            let sx = toview_r.center_x() - (toview_text_w + 16.0) * 0.5;
            r.draw_icon(
                SfIcon::QueueList,
                RectF::new(sx, toview_r.center_y() - 6.0, 12.0, 12.0),
                tv_fg,
            );
            r.draw_text_raw(
                &toview,
                RectF::new(sx + 16.0, toview_r.y, toview_text_w + 4.0, toview_r.h),
                11.8,
                500,
                tv_fg,
                TextAlign::Left,
                true,
                false,
            );
        }
        self.hit_regions.push(HitRegion {
            rect: toview_r,
            action: UiAction::Navigate(PageRoute::ContainerDetail {
                kind: "bili-toview".to_string(),
                id: "toview".to_string(),
                title_hint: "稍后再看".to_string(),
            }),
        });

        if show_hires {
            let hr_r = RectF::new(toview_r.right() + 6.0, sub_y - 1.0, 58.0, 26.0);
            self.draw_bili_pill_button(
                r,
                hr_r,
                "bili_ch_u",
                "hires",
                None,
                "Hi-Res",
                false,
                UiAction::Navigate(PageRoute::ContainerDetail {
                    kind: "bili-hires".to_string(),
                    id: "default".to_string(),
                    title_hint: "Hi-Res 音乐".to_string(),
                }),
            );
        }

        // Middle 2-row partition grid (9×2 wide, 6×2 medium, 4×2 compact).
        let grid_x = left_end + 18.0;
        let grid_w = (div_x - 14.0 - grid_x).max(0.0);
        if grid_w >= 160.0 {
            let ch_cols = if grid_w >= 540.0 {
                9
            } else if grid_w >= 340.0 {
                6
            } else {
                4
            };
            let gap = 6.0;
            let pill_h = 26.0;
            let pill_w = (grid_w - gap * (ch_cols - 1) as f32) / ch_cols as f32;
            let active_tab = self.bili_home.active_tab;
            for (idx, ch) in BILI_CHANNELS.iter().take(ch_cols * 2).enumerate() {
                let row = idx / ch_cols;
                let col = idx % ch_cols;
                let pr = RectF::new(
                    grid_x + col as f32 * (pill_w + gap),
                    y + 2.0 + row as f32 * (pill_h + gap),
                    pill_w,
                    pill_h,
                );
                let is_act = matches!(active_tab, BiliHomeTab::Partition { rid, .. } if rid == ch.rid);
                let hov = self.bili_page_hover(pr);
                let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_ch", ch.label), hov);
                let act_t = self.eval_bili_slide(
                    fnv1a_hover_key("bili_ch_on", ch.label),
                    if is_act { 1.0 } else { 0.0 },
                    0.01,
                );
                let bg = bili_pill_bg(is_light)
                    .lerp(bili_pill_hover(is_light), hov_t)
                    .lerp(BILI_PINK.with_alpha(if is_light { 0.13 } else { 0.22 }), act_t);
                r.fill_rounded_rect(pr, 6.0, bg);
                r.stroke_rounded_rect(
                    pr,
                    6.0,
                    bili_border(is_light).lerp(BILI_PINK.with_alpha(0.55), act_t),
                    0.85,
                );
                let tr = pr.inset(3.0, 0.0);
                let name = ui_label(ch.label);
                let name_w = r.measure_single_line_text_width(&name, 12.5, 600);
                let size = (12.5 * (tr.w / name_w.max(1.0)).min(1.0)).max(10.4);
                r.push_clip(tr);
                r.draw_text_raw(
                    &name,
                    tr,
                    size,
                    if is_act { 600 } else { 400 },
                    bili_text_secondary(is_light)
                        .lerp(bili_text_primary(is_light), hov_t)
                        .lerp(bili_pink_text(is_light), act_t),
                    TextAlign::Center,
                    true,
                    false,
                );
                r.pop_clip();
                self.hit_regions.push(HitRegion {
                    rect: pr,
                    action: UiAction::SelectBiliHomeTab(BiliHomeTab::Partition {
                        rid: ch.rid,
                        label: ch.label,
                    }),
                });
            }
        }

        y + strip_h + 18.0
    }

    fn draw_bili_tab_subbar(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let active_tab = self.bili_home.active_tab;
        if active_tab == BiliHomeTab::Recommend {
            return y;
        }
        let is_light = Theme::is_light();
        let back_w = r.measure_single_line_text_width(&ui_label("返回推荐"), 12.2, 600) + 28.0;
        let ref_w = r.measure_single_line_text_width(&ui_label("刷新"), 12.2, 600) + 44.0;
        let heading = active_tab.heading();
        r.draw_text(
            &ui_label(&heading),
            RectF::new(x0, y, (w - ref_w - back_w - 20.0).max(120.0), 30.0),
            19.0,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        let ref_r = RectF::new(x0 + w - ref_w, y + 1.0, ref_w, 28.0);
        let back_r = RectF::new(ref_r.x - 8.0 - back_w, y + 1.0, back_w, 28.0);
        self.draw_bili_pill_button(
            r,
            back_r,
            "bili_sub",
            "back_rcmd",
            None,
            "返回推荐",
            false,
            UiAction::SelectBiliHomeTab(BiliHomeTab::Recommend),
        );
        self.draw_bili_pill_button(
            r,
            ref_r,
            "bili_sub",
            "refresh",
            Some(SfIcon::Refresh),
            "刷新",
            false,
            UiAction::RefreshBiliHomeFeed,
        );
        y += 38.0;

        if let BiliHomeTab::Ranking(active_rid) = active_tab {
            let mut px = x0;
            let row_h = 26.0;
            let gap = 8.0;
            for &(label, rid) in BILI_RANKING_TABS {
                let pw = (r.measure_single_line_text_width(&ui_label(label), 12.2, 600) + 22.0).max(52.0);
                if px > x0 && px + pw > x0 + w {
                    px = x0;
                    y += row_h + 6.0;
                }
                self.draw_bili_pill_button(
                    r,
                    RectF::new(px, y, pw, row_h),
                    "bili_rk",
                    label,
                    None,
                    label,
                    rid == active_rid,
                    UiAction::SelectBiliHomeTab(BiliHomeTab::Ranking(rid)),
                );
                px += pw + gap;
            }
            y += row_h + 14.0;
        }
        y
    }

    fn draw_bili_hero_carousel(
        &mut self,
        r: &mut D2DRenderer,
        hero: RectF,
        slides: &[BiliFeedVideoItem],
    ) {
        if slides.is_empty() {
            return;
        }
        if hero.bottom() < -40.0 || hero.y > r.logical_height() + 60.0 {
            // Out of sight it does not turn; back in view it waits the full time again.
            self.bili_home.carousel_hovered = false;
            self.bili_home.carousel_waiting = false;
            self.bili_home.carousel_rect = hero;
            self.bili_home.carousel_last_advance = Instant::now();
            return;
        }
        let is_light = Theme::is_light();
        let count = slides.len();
        let reduce_motion = self.settings.reduce_motion;
        let hov = self.bili_page_hover(hero);
        let pulled = match self.active_drag {
            Some(ActiveDrag::BiliCarousel { start_x, cur_x, dragged: true }) => {
                Some(((start_x - cur_x) / hero.w.max(1.0)).clamp(-1.0, 1.0))
            }
            _ => None,
        };
        let held = hov || matches!(self.active_drag, Some(ActiveDrag::BiliCarousel { .. }));
        self.bili_home.carousel_hovered = hov;
        self.bili_home.carousel_rect = hero;

        // Turns by itself, but never under the pointer, out of sight or in a window in the back.
        // Afterwards it waits the full time again.
        let on_screen = hero.bottom() > TOP_BAR_GUARD_H && hero.y < r.logical_height();
        let waiting =
            count > 1 && !reduce_motion && !held && on_screen && self.is_window_focused;
        self.bili_home.carousel_waiting = waiting;
        if !waiting {
            self.bili_home.carousel_last_advance = Instant::now();
        } else if self.bili_home.carousel_last_advance.elapsed() >= CAROUSEL_AUTO_ADVANCE {
            self.bili_home.carousel_idx = (self.bili_home.carousel_idx + 1) % count;
            self.bili_home.carousel_last_advance = Instant::now();
        }

        let deck = slides.iter().fold(count as u64, |h, s| {
            h.rotate_left(7) ^ fnv1a_hover_key("bili_deck", &s.bvid)
        });
        let was = self.bili_home.carousel_pos.value;
        let dt = self.frame_dt * clamp_animation_speed(self.settings.animation_speed);
        let pos = self
            .bili_home
            .step_carousel(deck, count, pulled, reduce_motion, dt);
        if pos != was {
            self.bili_home.motion_seq = self.bili_home.motion_seq.wrapping_add(1);
            self.has_settling_toggle |= !reduce_motion;
        }

        const RADIUS: f32 = 10.0;
        r.fill_rounded_rect(hero, RADIUS, Color::rgb(18, 20, 26));
        let slide_at = |k: f32| (k as i64).rem_euclid(count as i64) as usize;
        let front = slide_at(pos.round());
        let (lo, part) = (pos.floor(), pos - pos.floor());
        if part < 0.0005 {
            self.draw_bili_hero_slide(r, hero, &slides[slide_at(lo)], RADIUS, 1.0);
        } else {
            let masked = r.push_rounded_opacity_layer(hero, RADIUS, 1.0);
            for (k, shift) in [(lo, -part), (lo + 1.0, 1.0 - part)] {
                let at = RectF::new(hero.x + shift * hero.w, hero.y, hero.w, hero.h);
                // The words fade so that two titles are never read at once.
                let words = (1.0 - shift.abs() * 1.6).clamp(0.0, 1.0);
                self.draw_bili_hero_slide(r, at, &slides[slide_at(k)], 0.0, words);
            }
            if masked {
                r.pop_layer();
            }
        }
        // Have the next cover ready before it comes in.
        if let Some(url) = slides[(front + 1) % count].cover_url.as_deref().map(str::trim) {
            if !url.is_empty() {
                self.request_artwork_sized(r, url, true, 960);
            }
        }
        r.stroke_rounded_rect(hero, RADIUS, bili_border(is_light), 0.9);

        // Push slide body hit region first so reverse hit-testing prioritizes dots & arrows.
        self.hit_regions.push(HitRegion {
            rect: hero,
            action: UiAction::PlayBiliVideo {
                track: slides[front].track_input.clone(),
                open_stage: true,
            },
        });
        if count <= 1 {
            return;
        }

        // Page dots. The long one hands its length over as the slides pass.
        let mut dx = hero.x + 16.0;
        let dot_cy = hero.bottom() - 20.0;
        for i in 0..count {
            let away = (pos - i as f32).rem_euclid(count as f32);
            let near = (1.0 - away.min(count as f32 - away)).max(0.0);
            let dw = 7.0 + 11.0 * near;
            let dot = RectF::new(dx, dot_cy - 3.5, dw, 7.0);
            let hit = RectF::new(dot.x - 3.5, dot_cy - 14.0, dw + 7.0, 28.0);
            let dot_hov = self.bili_page_hover(hit);
            let dot_t = self.eval_hover_alpha(fnv1a_hover_key("bili_car_dot", "") ^ (i as u64 + 1), dot_hov);
            r.fill_rounded_rect(
                dot,
                3.5,
                Color::rgba(255, 255, 255, 0.42 + (0.58 * near).max(0.28 * dot_t)),
            );
            self.hit_regions.push(HitRegion {
                rect: hit,
                action: UiAction::BiliCarouselSelect(i),
            });
            dx += dw + 7.0;
        }

        // Bottom-right prev/next arrows.
        let btn_sz = 30.0;
        let next_r = RectF::new(hero.right() - 14.0 - btn_sz, hero.bottom() - 12.0 - btn_sz, btn_sz, btn_sz);
        let prev_r = RectF::new(next_r.x - 8.0 - btn_sz, next_r.y, btn_sz, btn_sz);
        for (br, icon, key, step) in [
            (prev_r, SfIcon::ChevronLeft, "prev", -1i32),
            (next_r, SfIcon::ChevronRight, "next", 1i32),
        ] {
            let bh = self.bili_page_hover(br);
            let bt = self.eval_hover_alpha(fnv1a_hover_key("bili_car", key), bh);
            r.fill_rounded_rect(br, 8.0, Color::rgba(255, 255, 255, 0.14 + 0.16 * bt));
            let inset = if bh && self.mouse_down { 9.0 } else { 8.0 };
            r.draw_icon(icon, br.inset(inset, inset), Color::rgb(255, 255, 255));
            self.hit_regions.push(HitRegion {
                rect: br,
                action: UiAction::BiliCarouselStep(step),
            });
        }
    }

    /// One slide: cover, shade, title and author. `words` fades the text.
    fn draw_bili_hero_slide(
        &mut self,
        r: &mut D2DRenderer,
        at: RectF,
        slide: &BiliFeedVideoItem,
        radius: f32,
        words: f32,
    ) {
        let mut drew = false;
        if let Some(url) = slide.cover_url.as_deref().map(str::trim) {
            if !url.is_empty() {
                self.request_artwork_sized(r, url, true, 960);
                drew = r.draw_rounded_artwork(url, true, at, radius, 1.0);
            }
        }
        if !drew {
            r.draw_icon(
                SfIcon::BiliTv,
                RectF::new(at.center_x() - 28.0, at.center_y() - 36.0, 56.0, 56.0),
                Color::rgba(255, 255, 255, 0.22),
            );
        }

        let scrim_h = (at.h * 0.44).clamp(112.0, 160.0);
        let scrim = RectF::new(at.x, at.bottom() - scrim_h, at.w, scrim_h);
        r.fill_linear_gradient_rect(
            scrim,
            radius,
            scrim.x,
            scrim.y,
            scrim.x,
            scrim.bottom(),
            Color::rgba(10, 12, 16, 0.0),
            Color::rgba(10, 12, 16, 0.90),
        );
        if words <= 0.01 {
            return;
        }
        r.draw_text_raw(
            &slide.title,
            RectF::new(at.x + 16.0, at.bottom() - 72.0, (at.w - 32.0).max(60.0), 24.0),
            16.5,
            700,
            Color::rgba(255, 255, 255, words),
            TextAlign::Left,
            true,
            false,
        );
        let author = slide.author.trim();
        let plays = (slide.play_count > 0).then(|| {
            ui_label(&format!("{}播放", format_bili_count(slide.play_count))).into_owned()
        });
        let sub = match plays {
            Some(p) if author.is_empty() => p,
            Some(p) => format!("{author} · {p}"),
            None => author.to_string(),
        };
        r.draw_text_raw(
            &sub,
            RectF::new(at.x + 16.0, at.bottom() - 48.0, (at.w - 110.0).max(60.0), 18.0),
            12.0,
            400,
            Color::rgba(255, 255, 255, 0.78 * words),
            TextAlign::Left,
            true,
            false,
        );
    }

    /// Time until the home carousel turns by itself, or `None` when it is not going to.
    pub(in crate::app_ui) fn bili_carousel_wake_ms(&self) -> Option<u32> {
        if !self.bili_home.carousel_waiting
            || self.route != PageRoute::Home
            || !self.is_bili_video_mode()
            || self.bili_video_stage.open
            || self.show_lyrics_overlay
        {
            return None;
        }
        let left = CAROUSEL_AUTO_ADVANCE.saturating_sub(self.bili_home.carousel_last_advance.elapsed());
        Some((left.as_millis() as u32 + 1).clamp(16, 6_500))
    }

    /// Whether a press at this point starts on the carousel itself, not on its dots or arrows.
    pub(in crate::app_ui) fn bili_carousel_takes_press(&self, x: f32, y: f32) -> bool {
        let rect = self.bili_home.carousel_rect;
        rect.w > 0.0
            && self.route == PageRoute::Home
            && self
                .hit_regions
                .iter()
                .rev()
                .find(|h| h.rect.contains(x, y))
                .is_some_and(|h| h.rect == rect && matches!(h.action, UiAction::PlayBiliVideo { .. }))
    }

    /// Follows a drag on the carousel. Letting go turns the page, plays the slide after a plain
    /// click, or lets it spring back.
    pub(in crate::app_ui) fn drag_bili_carousel(&mut self, x: f32, y: f32, commit: bool) {
        let Some(ActiveDrag::BiliCarousel { start_x, dragged, .. }) = self.active_drag else {
            return;
        };
        let dx = x - start_x;
        let dragged = dragged || dx.abs() > 6.0;
        if !commit {
            self.active_drag = Some(ActiveDrag::BiliCarousel { start_x, cur_x: x, dragged });
        } else if dragged {
            if dx.abs() >= CAROUSEL_DRAG_TURN {
                self.execute_action(UiAction::BiliCarouselStep(if dx < 0.0 { 1 } else { -1 }));
            }
        } else if self.bili_carousel_takes_press(x, y) {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|h| h.rect.contains(x, y))
                .map(|h| (h.rect, h.action.clone()));
            if let Some((rect, action)) = hit {
                self.last_clicked_hit_rect = Some(rect);
                self.execute_action(action);
                self.last_clicked_hit_rect = None;
            }
        }
    }

    fn draw_bili_home_feed_body(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        items: &[BiliFeedVideoItem],
        own_feed: bool,
    ) -> f32 {
        let active_tab = self.bili_home.active_tab;
        let is_ranking = matches!(active_tab, BiliHomeTab::Ranking(_));
        let is_recommend = active_tab == BiliHomeTab::Recommend;
        let loading = self.bili_home.feed_loading;
        let err_opt = self.bili_home.feed_error.clone();
        let reveal_key = fnv1a_hover_key("bili_home", "reveal");

        if items.is_empty() {
            self.eval_bili_reveal(reveal_key, false);
            self.bili_home.feed_head = 0;
            if loading {
                return self.draw_bili_skeleton_grid(r, x0, y, w, 3, is_recommend);
            }
            if let Some(ref err) = err_opt {
                return self.draw_bili_error_card(
                    r,
                    x0,
                    y,
                    w,
                    err,
                    false,
                    UiAction::RefreshBiliHomeFeed,
                );
            }
            return self.draw_bili_empty_card(r, x0, y, w, SfIcon::BiliTv, "暂无推荐视频");
        }

        if let Some(ref err) = err_opt {
            y = self.draw_bili_error_card(r, x0, y, w, err, true, UiAction::RefreshBiliHomeFeed);
        }

        // Cards fade in over the placeholders, which have the same shape. So does a new list that
        // replaces another one.
        let head = fnv1a_hover_key("bili_head", &items[0].bvid);
        if std::mem::replace(&mut self.bili_home.feed_head, head) != head
            && self.seg_slide_anims.contains_key(&reveal_key)
        {
            self.seg_slide_anims.insert(reveal_key, 0.0);
        }
        let shown = self.eval_bili_reveal(reveal_key, true);
        let fading = self.begin_bili_reveal(r, shown, |ui, r| {
            ui.draw_bili_skeleton_grid(r, x0, y, w, 3, is_recommend);
        });

        let grid = BiliGrid::new(w);
        let mut next_idx = 0usize;
        if is_recommend && grid.cols >= 4 && items.len() >= CAROUSEL_SLIDES {
            let right_cols = grid.cols - 2;
            let right_slots = right_cols * 2;
            self.draw_bili_hero_carousel(r, grid.hero_rect(x0, y), &items[..CAROUSEL_SLIDES]);

            let grid_start = if items.len() >= CAROUSEL_SLIDES + right_slots {
                CAROUSEL_SLIDES
            } else {
                0
            };
            let right_end = (grid_start + right_slots).min(items.len());
            for (slot, item) in items[grid_start..right_end].iter().enumerate() {
                let cell = slot / right_cols * grid.cols + 2 + slot % right_cols;
                self.draw_bili_video_card(r, grid.card(x0, y, cell), item, None, "bh_hero");
            }
            y += (grid.card_h + grid.gap_y) * 2.0;
            next_idx = right_end;
        }

        let rem = &items[next_idx..];
        for (i, item) in rem.iter().enumerate() {
            let rank = is_ranking.then_some(next_idx + i + 1);
            self.draw_bili_video_card(r, grid.card(x0, y, i), item, rank, "bh_grid");
        }
        y += grid.height(rem.len());
        if fading {
            r.pop_layer();
        }

        if loading || self.bili_home.has_more || is_recommend {
            let label = if is_recommend { "换一换 / 加载更多" } else { "加载更多" };
            // The next page is fetched before the end comes into view. The button stays for a feed
            // that failed or brought nothing new.
            let near_end = self.scroll_y > 40.0 && y < r.logical_height() * 2.0;
            if near_end
                && !loading
                && err_opt.is_none()
                && self.bili_home.has_more
                && own_feed
                && self.bili_wants_more(items.last().map(|v| v.bvid.as_str()))
            {
                self.fetch_bili_home_tab(active_tab, true);
            }
            y = self.draw_bili_load_more_button(
                r,
                x0,
                y,
                w,
                "bili_home",
                label,
                loading,
                UiAction::LoadMoreBiliHomeFeed,
            );
        }
        y
    }

    /// Whether an endless list may fetch its next page by itself. Once per last entry, so a page
    /// that fails or brings nothing new is not asked for again and again.
    pub(in crate::app_ui) fn bili_wants_more(&mut self, last_id: Option<&str>) -> bool {
        let Some(id) = last_id.filter(|_| self.wake_hwnd != 0) else {
            return false;
        };
        let at = fnv1a_hover_key("bili_more", id);
        at != std::mem::replace(&mut self.bili_home.auto_more_at, at)
    }

    /// Draws the placeholders below content that is coming in and starts its fade. Returns whether
    /// a layer has to be popped after the content.
    pub(in crate::app_ui) fn begin_bili_reveal(
        &mut self,
        r: &mut D2DRenderer,
        shown: f32,
        placeholders: impl FnOnce(&Self, &mut D2DRenderer),
    ) -> bool {
        if shown >= 0.995 {
            return false;
        }
        let page = RectF::new(0.0, 0.0, r.logical_width(), r.logical_height());
        if r.push_opacity_layer(page, 1.0 - shown) {
            placeholders(self, r);
            r.pop_layer();
        }
        r.push_opacity_layer(page, shown)
    }

    /// Renders the complete native Bilibili homepage (header bar, channel strip, hero, feed grid).
    pub(in crate::app_ui) fn draw_bili_home_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        self.bili_home.carousel_hovered = false;
        self.bili_home.carousel_waiting = false;
        y = self.draw_bili_home_header(r, x0, y, w);
        y = self.draw_bili_channel_strip(r, x0, y, w);
        y = self.draw_bili_tab_subbar(r, x0, y, w);

        if !self.bili_home.feed_items.is_empty() {
            let owned = std::mem::take(&mut self.bili_home.feed_items);
            y = self.draw_bili_home_feed_body(r, x0, y, w, &owned, true);
            self.bili_home.feed_items = owned;
        } else if self.bili_home.active_tab == BiliHomeTab::Recommend {
            let fallback: Vec<BiliFeedVideoItem> = self
                .home_sections
                .iter()
                .flat_map(|sec| sec.items.iter())
                .filter_map(bili_item_from_platform_card)
                .collect();
            y = self.draw_bili_home_feed_body(r, x0, y, w, &fallback, false);
        } else {
            y = self.draw_bili_home_feed_body(r, x0, y, w, &[], true);
        }

        // Extra bottom clearance for the floating MiniPlayer capsule.
        y + 110.0
    }

    /// Renders a single Bilibili 16:9 video card with scrim telemetry, hover actions, and UP meta.
    pub(in crate::app_ui) fn draw_bili_video_card(
        &mut self,
        r: &mut D2DRenderer,
        card_rect: RectF,
        item: &BiliFeedVideoItem,
        rank_badge: Option<usize>,
        key_prefix: &str,
    ) {
        self.draw_bili_video_card_with_action(r, card_rect, item, rank_badge, key_prefix, None);
    }

    pub(in crate::app_ui) fn draw_bili_video_card_with_action(
        &mut self,
        r: &mut D2DRenderer,
        card_rect: RectF,
        item: &BiliFeedVideoItem,
        rank_badge: Option<usize>,
        key_prefix: &str,
        custom_action: Option<UiAction>,
    ) {
        if card_rect.bottom() < -80.0 || card_rect.y > r.logical_height() + 120.0 {
            return;
        }
        let is_light = Theme::is_light();
        let cover_h = (card_rect.w * 9.0 / 16.0).round();
        let cover = RectF::new(card_rect.x, card_rect.y, card_rect.w, cover_h);
        let key_id = if item.bvid.is_empty() {
            item.track_input.id.as_str()
        } else {
            item.bvid.as_str()
        };
        let card_hov = self.bili_page_hover(card_rect);
        let cover_hov = self.bili_page_hover(cover);
        let playing = self.is_current_bili_card(item);
        let cov_t = self.eval_hover_alpha(fnv1a_hover_key(key_prefix, key_id), cover_hov);
        let ttl_t = self.eval_hover_alpha(fnv1a_hover_key("bv_ttl", key_id), card_hov);

        // 16:9 cover image.
        r.fill_rounded_rect(cover, 8.0, bili_pill_bg(is_light));
        let mut drew = false;
        if let Some(ref u) = item.cover_url {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                self.request_artwork_sized(r, trimmed, false, 480);
                drew = r.draw_rounded_artwork(trimmed, false, cover, 8.0, 1.0);
            }
        }
        if !drew {
            r.draw_icon(
                SfIcon::BiliTv,
                RectF::new(cover.center_x() - 16.0, cover.center_y() - 16.0, 32.0, 32.0),
                bili_text_muted(is_light).with_alpha(0.38),
            );
        }

        // Bottom gradient scrim with play/danmaku counts and duration.
        let show_stats = item.play_count > 0 || item.danmaku_count > 0;
        let show_dur = item.duration_sec > 0.0;
        if show_stats || show_dur {
            let scrim = RectF::new(cover.x, cover.bottom() - 34.0, cover.w, 34.0);
            r.fill_linear_gradient_rect(
                scrim,
                8.0,
                scrim.x,
                scrim.y,
                scrim.x,
                scrim.bottom(),
                Color::rgba(0, 0, 0, 0.0),
                Color::rgba(0, 0, 0, 0.72),
            );
            let white = Color::rgba(255, 255, 255, 0.94);
            let stat_y = cover.bottom() - 21.0;
            let mut sx = cover.x + 8.0;
            if show_stats {
                let play_s = format_bili_count(item.play_count);
                let pw = r.measure_single_line_text_width(&play_s, 11.2, 500);
                r.draw_icon(SfIcon::Play, RectF::new(sx, stat_y + 2.5, 11.0, 11.0), white);
                r.draw_text(
                    &play_s,
                    RectF::new(sx + 13.5, stat_y, pw + 2.0, 16.0),
                    11.2,
                    500,
                    white,
                    TextAlign::Left,
                    true,
                    false,
                );
                sx += 13.5 + pw + 9.0;
            }
            if item.danmaku_count > 0 && sx + 48.0 < cover.right() - if show_dur { 44.0 } else { 8.0 } {
                let dm_s = format_bili_count(item.danmaku_count);
                let dw = r.measure_single_line_text_width(&dm_s, 11.2, 500);
                r.draw_icon(SfIcon::Comment, RectF::new(sx, stat_y + 2.5, 11.0, 11.0), white);
                r.draw_text(
                    &dm_s,
                    RectF::new(sx + 13.5, stat_y, dw + 2.0, 16.0),
                    11.2,
                    500,
                    white,
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            if show_dur {
                let dur_s = format_bili_duration(item.duration_sec);
                r.draw_mono_text(
                    &dur_s,
                    RectF::new(cover.right() - 62.0, stat_y, 54.0, 16.0),
                    11.0,
                    500,
                    white,
                    TextAlign::Right,
                    true,
                );
            }
        }

        // Optional top-left ranking medal badge.
        if let Some(rank) = rank_badge {
            let badge_bg = match rank {
                1 => Color::rgb(255, 176, 39),
                2 => Color::rgb(154, 164, 178),
                3 => Color::rgb(217, 130, 69),
                _ => Color::rgba(20, 22, 28, 0.78),
            };
            let br = RectF::new(cover.x + 6.0, cover.y + 6.0, 24.0, 24.0);
            r.fill_rounded_rect(br, 6.0, badge_bg);
            r.draw_text(
                &rank.to_string(),
                br,
                11.8,
                700,
                Color::rgb(255, 255, 255),
                TextAlign::Center,
                true,
                false,
            );
        }

        if cov_t > 0.01 {
            r.fill_rounded_rect(cover, 8.0, Color::rgba(0, 0, 0, 0.18 * cov_t));
            let d = (cover.h * 0.34).clamp(34.0, 46.0);
            let play_r = RectF::new(cover.center_x() - d * 0.5, cover.center_y() - d * 0.5, d, d);
            self.draw_card_hover_action_circle(r, play_r, SfIcon::Play, d * 0.31, cov_t);
        }
        if playing {
            r.stroke_rounded_rect(cover, 8.0, BILI_PINK, 2.0);
            if rank_badge.is_none() {
                let chip = RectF::new(cover.x + 6.0, cover.y + 6.0, 26.0, 22.0);
                r.fill_rounded_rect(chip, 6.0, BILI_PINK);
                r.draw_icon(SfIcon::Visualizer, chip.inset(6.0, 4.0), Color::rgb(255, 255, 255));
            }
        } else {
            r.stroke_rounded_rect(cover, 8.0, bili_border(is_light), 0.75);
        }

        // Push cover + title click region before top-right corner buttons (reverse hit-testing).
        self.hit_regions.push(HitRegion {
            rect: RectF::new(card_rect.x, card_rect.y, card_rect.w, cover_h + 46.0),
            action: custom_action.unwrap_or_else(|| UiAction::PlayBiliVideo {
                track: item.track_input.clone(),
                open_stage: true,
            }),
        });

        // Subtle hover overlay buttons: audio-only (`♫`) and Watch Later (`+`).
        if cov_t > 0.01 {
            let (bvid, _) = if !item.bvid.trim().is_empty() {
                (item.bvid.trim().to_string(), item.cid)
            } else {
                extract_bvid_and_cid(&item.track_input.id, item.track_input.catalog_id.as_deref())
            };
            let has_bvid = !bvid.is_empty();
            let btn_sz = 28.0;
            let add_r = RectF::new(cover.right() - 6.0 - btn_sz, cover.y + 6.0, btn_sz, btn_sz);
            let audio_r = if has_bvid {
                RectF::new(add_r.x - 6.0 - btn_sz, add_r.y, btn_sz, btn_sz)
            } else {
                add_r
            };
            let a_hov = self.bili_page_hover(audio_r);
            r.fill_rounded_rect(
                audio_r,
                6.0,
                Color::rgba(14, 16, 22, (if a_hov { 0.86 } else { 0.68 }) * cov_t),
            );
            r.draw_icon(
                SfIcon::MusicNote,
                audio_r.inset(6.0, 6.0),
                Color::rgba(255, 255, 255, 0.96 * cov_t),
            );
            if cover_hov {
                self.hit_regions.push(HitRegion {
                    rect: audio_r,
                    action: UiAction::PlayBiliVideo {
                        track: item.track_input.clone(),
                        open_stage: false,
                    },
                });
            }
            if has_bvid {
                let p_hov = self.bili_page_hover(add_r);
                r.fill_rounded_rect(
                    add_r,
                    6.0,
                    Color::rgba(14, 16, 22, (if p_hov { 0.86 } else { 0.68 }) * cov_t),
                );
                r.draw_icon(
                    SfIcon::Plus,
                    add_r.inset(6.0, 6.0),
                    Color::rgba(255, 255, 255, 0.96 * cov_t),
                );
                if cover_hov {
                    self.hit_regions.push(HitRegion {
                        rect: add_r,
                        action: UiAction::AddBiliToView(bvid),
                    });
                }
            }
        }

        // 2-line wrapped video title (clipped so long titles never bleed into the meta row).
        let title_r = RectF::new(card_rect.x, cover.bottom() + 8.0, card_rect.w, 38.0);
        let title_col = bili_text_primary(is_light).lerp(
            if is_light { bili_blue_text(true) } else { BILI_PINK },
            ttl_t,
        );
        r.draw_text_wrapped_ellipsis(&item.title, title_r, 13.8, 500, title_col, TextAlign::Left);

        // Meta row: optional reason pill + outlined `UP` tag + author + optional date.
        let meta_r = RectF::new(card_rect.x, title_r.bottom() + 4.0, card_rect.w, 18.0);
        r.push_clip(meta_r);
        let mut mx = meta_r.x;
        let mut drew_reason = false;
        if let Some(reason) = item
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !bili_badge_is_excluded(s))
        {
            let tw = r.measure_single_line_text_width(reason, 10.0, 600);
            let pw = (tw + 12.0).min(80.0);
            let pr = RectF::new(mx, meta_r.y, pw, 18.0);
            r.fill_rounded_rect(pr, 4.0, Color::rgba(255, 127, 36, 0.14));
            let ptr = pr.inset(4.0, 0.0);
            r.push_clip(ptr);
            r.draw_text(
                reason,
                ptr,
                10.0,
                600,
                if is_light {
                    Color::rgb(212, 86, 0)
                } else {
                    Color::rgb(255, 159, 67)
                },
                TextAlign::Center,
                true,
                false,
            );
            r.pop_clip();
            mx += pw + 5.0;
            drew_reason = true;
        }

        let muted = bili_text_muted(is_light);
        let up_r = RectF::new(mx, meta_r.y + 2.0, 20.0, 14.0);
        r.stroke_rounded_rect(up_r, 3.0, muted.with_alpha(0.65), 1.0);
        r.draw_text("UP", up_r, 8.8, 600, muted, TextAlign::Center, true, false);
        mx += 24.0;

        let rem_w = (meta_r.right() - mx).max(0.0);
        if rem_w > 12.0 {
            let date_s = if !drew_reason && item.pubdate > 0 && rem_w > 76.0 {
                format_bili_pubdate(item.pubdate, None)
            } else {
                String::new()
            };
            let author = item.author.trim();
            let meta_text = if !date_s.is_empty() && !author.is_empty() {
                format!("{author} · {date_s}")
            } else if !author.is_empty() {
                author.to_string()
            } else {
                date_s
            };
            r.draw_text_raw(
                &meta_text,
                RectF::new(mx, meta_r.y, rem_w, meta_r.h),
                12.0,
                400,
                muted,
                TextAlign::Left,
                true,
                false,
            );
        }
        r.pop_clip();
    }

    /// Whether `item` is the video being played or listened to.
    fn is_current_bili_card(&self, item: &BiliFeedVideoItem) -> bool {
        let Some(cur) = self.smtc.adam_id.as_deref().and_then(|id| id.strip_prefix("bili:")) else {
            return false;
        };
        let bvid = item.bvid.trim();
        if bvid.is_empty() {
            return item.track_input.effective_adam_id_str().strip_prefix("bili:") == Some(cur);
        }
        let (cur_bvid, cur_cid) = extract_bvid_and_cid(cur, None);
        cur_bvid == bvid && (item.cid.is_none() || cur_cid.is_none() || item.cid == cur_cid)
    }

    /// Renders a responsive 16:9 grid of Bilibili track/video items, reusing a cached `Arc` queue
    /// instead of cloning the full track slice on every frame.
    pub(in crate::app_ui) fn draw_bili_video_track_grid(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        tracks: &[AgentTrackInput],
        key_prefix: &str,
    ) -> f32 {
        if tracks.is_empty() {
            return y;
        }
        let total_h = BiliGrid::new(w).height(tracks.len());
        let win_h = r.logical_height();
        if y + total_h < -80.0 || y > win_h + 120.0 {
            return y + total_h;
        }
        let queue = cached_bili_track_queue_arc(tracks);
        self.draw_bili_video_track_grid_arc(r, x0, y, w, &queue, key_prefix)
    }

    /// Renders a responsive 16:9 grid of Bilibili track/video items backed by a pre-shared `Arc`.
    pub(in crate::app_ui) fn draw_bili_video_track_grid_arc(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        queue: &std::sync::Arc<Vec<AgentTrackInput>>,
        key_prefix: &str,
    ) -> f32 {
        let tracks = queue.as_slice();
        if tracks.is_empty() {
            return y;
        }
        let grid = BiliGrid::new(w);
        let cols = grid.cols;
        let stride_y = grid.card_h + grid.gap_y;
        let total_rows = tracks.len().div_ceil(cols);
        let total_h = grid.height(tracks.len());
        let win_h = r.logical_height();
        if y + total_h < -80.0 || y > win_h + 120.0 {
            return y + total_h;
        }
        let first_row = (((-80.0 - y) / stride_y).floor() as isize).clamp(0, total_rows as isize) as usize;
        let end_row = ((((win_h + 120.0 - y) / stride_y).ceil() as isize) + 1)
            .clamp(first_row as isize, total_rows as isize) as usize;
        let start_i = (first_row * cols).min(tracks.len());
        let end_i = (end_row * cols).min(tracks.len());

        for (i, track) in tracks.iter().enumerate().take(end_i).skip(start_i) {
            let card_r = grid.card(x0, y, i);
            if card_r.bottom() < -80.0 || card_r.y > win_h + 120.0 {
                continue;
            }
            let item = bili_item_from_track(track);
            let act = UiAction::PlayBiliVideoQueue {
                tracks: std::sync::Arc::clone(queue),
                index: i,
            };
            self.draw_bili_video_card_with_action(r, card_r, &item, None, key_prefix, Some(act));
        }
        y + total_h
    }

    /// Renders `MediaCardItem` collections/playlists/videos as 16:9 cover cards in Bilibili Video Mode,
    /// while preserving circular avatars for artist (`bili-up`) entries.
    pub(in crate::app_ui) fn draw_bili_media_card_grid_16x9(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        items: &[MediaCardItem],
    ) -> f32 {
        if items.is_empty() {
            return y;
        }
        let is_light = Theme::is_light();
        let cols = bili_grid_columns(w);
        let gap_x = 16.0;
        let gap_y = 20.0;
        let col_w = ((w - gap_x * (cols - 1) as f32) / cols as f32).max(140.0);
        let cover_h = (col_w * 9.0 / 16.0).round();
        let card_h = cover_h + 54.0;
        let win_h = r.logical_height();

        for (i, item) in items.iter().enumerate() {
            let row = i / cols;
            let col = i % cols;
            let cx = x0 + col as f32 * (col_w + gap_x);
            let cy = y + row as f32 * (card_h + gap_y);
            if cy + card_h < -80.0 || cy > win_h + 120.0 {
                continue;
            }
            let is_artist = is_artist_media_kind(&item.kind);
            let art_r = if is_artist {
                let d = cover_h.min(col_w);
                RectF::new(cx + (col_w - d) * 0.5, cy, d, d)
            } else {
                RectF::new(cx, cy, col_w, cover_h)
            };
            let full_r = RectF::new(cx, cy, col_w, card_h);
            let is_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
                && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("bcard16", &item.id) ^ ((i as u64) << 32),
                is_hov,
            );
            let art_rad = if is_artist { art_r.w * 0.5 } else { 8.0 };

            if hov_t > 0.008 {
                r.fill_rounded_rect(
                    full_r.inset(-5.0, -5.0),
                    12.0,
                    Theme::ink(0.045 * hov_t),
                );
            }

            let mut drew = false;
            if let Some(ref u) = item.artwork_url {
                let trimmed = u.trim();
                if !trimmed.is_empty() {
                    self.request_artwork_sized(r, trimmed, false, 480);
                    drew = r.draw_rounded_artwork(trimmed, false, art_r, art_rad, 1.0);
                }
            }
            if !drew {
                r.fill_rounded_rect(art_r, art_rad, bili_pill_bg(is_light));
                r.draw_icon(
                    if is_artist {
                        SfIcon::PersonSquare
                    } else {
                        SfIcon::BiliTv
                    },
                    art_r.inset(art_r.w * 0.34, art_r.h * 0.28),
                    bili_text_muted(is_light).with_alpha(0.45),
                );
            }
            r.stroke_rounded_rect(
                art_r,
                art_rad,
                bili_border(is_light).lerp(BILI_PINK.with_alpha(0.35), hov_t),
                0.85,
            );

            let badge_txt = if !is_artist {
                match item.kind.as_str() {
                    "bili-season" => Some("合集"),
                    "bili-series" => Some("系列"),
                    "bili-fav" => Some("收藏夹"),
                    "bili-toview" => Some("稍后再看"),
                    "bili-radio" | "bili-hires" => Some("专区"),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(btxt) = badge_txt.map(ui_label) {
                let bw = (r.measure_single_line_text_width(&btxt, 10.0, 600) + 12.0).clamp(36.0, 74.0);
                let br = RectF::new(art_r.x + 6.0, art_r.y + 6.0, bw, 18.0);
                r.fill_rounded_rect(br, 4.0, Color::rgba(14, 16, 22, 0.72));
                r.draw_text(
                    &btxt,
                    br,
                    10.0,
                    600,
                    Color::rgb(255, 255, 255),
                    TextAlign::Center,
                    true,
                    false,
                );
            }

            let play_circle = RectF::new(art_r.right() - 36.0, art_r.bottom() - 36.0, 28.0, 28.0);
            self.draw_card_hover_action_circle(r, play_circle, SfIcon::Play, 7.0, hov_t);

            let title_r = RectF::new(cx, cy + cover_h + 7.0, col_w, 20.0);
            r.draw_text(
                &item.title,
                title_r,
                13.4,
                600,
                if hov_t > 0.5 {
                    bili_pink_text(is_light)
                } else {
                    bili_text_primary(is_light)
                },
                if is_artist {
                    TextAlign::Center
                } else {
                    TextAlign::Left
                },
                true,
                false,
            );
            r.draw_text(
                &item.subtitle,
                RectF::new(cx, cy + cover_h + 28.0, col_w, 17.0),
                11.8,
                400,
                bili_text_muted(is_light),
                if is_artist {
                    TextAlign::Center
                } else {
                    TextAlign::Left
                },
                true,
                false,
            );

            let click_act = if let Some(ref tr) = item.track_input {
                UiAction::PlayBiliVideo {
                    track: tr.clone(),
                    open_stage: true,
                }
            } else {
                UiAction::OpenContainerFromCard {
                    kind: item.kind.clone(),
                    id: item.id.clone(),
                    title_hint: item.title.clone(),
                    artwork_url: item.artwork_url.clone(),
                    motion_video_url: None,
                    card_rect: art_r,
                    card_radius: art_rad,
                }
            };
            self.hit_regions.push(HitRegion {
                rect: full_r,
                action: click_act,
            });
            if item.track_input.is_none() {
                self.hit_regions.push(HitRegion {
                    rect: play_circle,
                    action: UiAction::PlayContainer {
                        kind: item.kind.clone(),
                        id: item.id.clone(),
                        shuffle: false,
                    },
                });
            }
        }
        y + items.len().div_ceil(cols) as f32 * (card_h + gap_y)
    }
}

fn bili_track_slice_sig(tracks: &[AgentTrackInput]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (tracks.len() as u64);
    for t in tracks {
        for &b in t.id.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= t.duration_sec.to_bits();
        h = h.wrapping_mul(0x0100_0000_01b3);
        if let Some(ref u) = t.artwork_url {
            h ^= u.len() as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

pub(in crate::app_ui) fn cached_bili_track_queue_arc(
    tracks: &[AgentTrackInput],
) -> std::sync::Arc<Vec<AgentTrackInput>> {
    thread_local! {
        static CACHE: std::cell::RefCell<Vec<(u64, std::sync::Arc<Vec<AgentTrackInput>>)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    let sig = bili_track_slice_sig(tracks);
    CACHE.with(|cell| {
        let mut list = cell.borrow_mut();
        if let Some(pos) = list.iter().position(|(k, v)| {
            *k == sig
                && v.len() == tracks.len()
                && v.iter().zip(tracks.iter()).all(|(a, b)| {
                    a.id == b.id
                        && a.name == b.name
                        && a.artist_name == b.artist_name
                        && a.artwork_url == b.artwork_url
                        && a.duration_sec.to_bits() == b.duration_sec.to_bits()
                })
        }) {
            if pos > 0 {
                let entry = list.remove(pos);
                list.insert(0, entry);
            }
            return std::sync::Arc::clone(&list[0].1);
        }
        let arc = std::sync::Arc::new(tracks.to_vec());
        list.insert(0, (sig, std::sync::Arc::clone(&arc)));
        list.truncate(4);
        arc
    })
}

pub(in crate::app_ui) fn bili_video_grid_height(w: f32, count: usize, meta_h: f32) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let cols = bili_grid_columns(w);
    let gap_x = 16.0;
    let gap_y = 20.0;
    let col_w = ((w - gap_x * (cols - 1) as f32) / cols as f32).max(140.0);
    let cover_h = (col_w * 9.0 / 16.0).round();
    let card_h = cover_h + meta_h;
    count.div_ceil(cols) as f32 * (card_h + gap_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bili_count_tiers() {
        assert_eq!(format_bili_count(0), "0");
        assert_eq!(format_bili_count(842), "842");
        assert_eq!(format_bili_count(10_000), "1万");
        assert_eq!(format_bili_count(12_500), "1.2万");
        assert_eq!(format_bili_count(12_600), "1.3万");
        assert_eq!(format_bili_count(100_000_000), "1亿");
        assert_eq!(format_bili_count(250_000_000), "2.5亿");
    }

    #[test]
    fn format_bili_duration_formats_cleanly() {
        assert_eq!(format_bili_duration(0.0), "00:00");
        assert_eq!(format_bili_duration(f64::NAN), "00:00");
        assert_eq!(format_bili_duration(65.0), "01:05");
        assert_eq!(format_bili_duration(3661.0), "1:01:01");
    }

    #[test]
    fn format_bili_pubdate_handles_invalid_and_epoch() {
        assert_eq!(format_bili_pubdate(0, None), "");
        assert_eq!(format_bili_pubdate(-42, None), "");
        // 2020-01-01 00:00:00 UTC -> 2020-01-01 08:00:00 CST.
        assert_eq!(format_bili_pubdate(1_577_836_800, None), "2020-01-01");
    }

    #[test]
    fn bili_grid_columns_breakpoints() {
        assert_eq!(bili_grid_columns(420.0), 2);
        assert_eq!(bili_grid_columns(580.0), 3);
        assert_eq!(bili_grid_columns(840.0), 4);
        assert_eq!(bili_grid_columns(1220.0), 5);
    }

    #[test]
    fn visible_labels_exclude_forbidden_entries() {
        assert_eq!(BILI_CHANNELS.len(), 18);
        let forbidden = [
            "广告", "推广", "赞助", "会员购", "漫展", "周边", "创作中心", "投稿", "创作者",
            "大会员", "游戏中心", "下载客户端", "B币", "漫画",
        ];
        for label in bili_sidebar_visible_labels()
            .into_iter()
            .chain(bili_home_channel_labels())
            .chain(bili_header_visible_labels())
        {
            for bad in forbidden {
                assert!(!label.contains(bad), "label `{label}` matched excluded `{bad}`");
            }
        }
    }

    #[test]
    fn home_tab_cache_keys_are_distinct() {
        assert_eq!(BiliHomeTab::Recommend.cache_key(), "recommend");
        assert_eq!(BiliHomeTab::Popular.cache_key(), "popular");
        assert_eq!(BiliHomeTab::Ranking(3).cache_key(), "ranking:3");
        assert_eq!(
            BiliHomeTab::Partition { rid: 3, label: "音乐" }.cache_key(),
            "partition:3"
        );
    }
}
