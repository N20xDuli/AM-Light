use super::settings_model::TOP_BAR_GUARD_H;
use super::types::UiAction;
use crate::backends::PlaybackBackend;
use crate::d2d_renderer::SfIcon;
use crate::lyrics;
use crate::pace;
use crate::theme::{Color, RectF};

pub const SETTINGS_HOME_CARD_RADIUS: f32 = 16.0;
pub const SETTINGS_SUBPAGE_HEADER_H: f32 = 46.0;
pub const CATEGORY_GRID_TWO_COL_BREAKPOINT_W: f32 = 440.0;
pub const SETTINGS_WINDOW_INITIAL_WIDTH: f32 = 980.0;
pub const SETTINGS_WINDOW_INITIAL_HEIGHT: f32 = 720.0;
pub const SETTINGS_WINDOW_MIN_WIDTH: f32 = 760.0;
pub const SETTINGS_WINDOW_MIN_HEIGHT: f32 = 560.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum SettingsSectionId {
    General = 0,
    Sources = 1,
    Audio = 2,
    Library = 3,
    Appearance = 4,
    Lyrics = 5,
    Advanced = 6,
    About = 7,
}

impl SettingsSectionId {
    pub const COUNT: usize = 8;

    /// Order of the pages in the sidebar, which is also the order of the discriminants.
    pub const ALL: [SettingsSectionId; Self::COUNT] = [
        SettingsSectionId::General,
        SettingsSectionId::Sources,
        SettingsSectionId::Audio,
        SettingsSectionId::Library,
        SettingsSectionId::Appearance,
        SettingsSectionId::Lyrics,
        SettingsSectionId::Advanced,
        SettingsSectionId::About,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn full_title(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Sources => "音源与账号",
            Self::Audio => "播放",
            Self::Library => "资料库",
            Self::Appearance => "外观",
            Self::Lyrics => "歌词",
            Self::Advanced => "高级",
            Self::About => "关于",
        }
    }

    /// The title in the active language. As labels "常规" is a font weight and "播放" the play button.
    pub fn title_text(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::General => crate::i18n::translate_ui_text(self.full_title()),
            Self::Audio if crate::i18n::active_resolved_language() != crate::i18n::ResolvedLang::ZhCn => {
                crate::i18n::translate_ui_text("播放（设置页）")
            }
            _ => crate::i18n::ui_label(self.full_title()),
        }
    }

    #[inline]
    pub const fn icon(self) -> SfIcon {
        match self {
            Self::General => SfIcon::Gear,
            Self::Sources => SfIcon::MusicNote,
            Self::Audio => SfIcon::Speaker,
            Self::Library => SfIcon::Folder,
            Self::Appearance => SfIcon::SparklesOutline,
            Self::Lyrics => SfIcon::LyricsBubble,
            Self::Advanced => SfIcon::Layers,
            Self::About => SfIcon::Info,
        }
    }

    #[inline]
    pub const fn badge_accent(self, is_light: bool) -> Color {
        match self {
            Self::General => {
                if is_light {
                    Color::rgb(71, 85, 105)
                } else {
                    Color::rgb(148, 163, 184)
                }
            }
            Self::Sources => {
                if is_light {
                    Color::rgb(225, 45, 74)
                } else {
                    Color::rgb(255, 69, 96)
                }
            }
            Self::Appearance => {
                if is_light {
                    Color::rgb(88, 86, 214)
                } else {
                    Color::rgb(122, 118, 255)
                }
            }
            Self::Audio => {
                if is_light {
                    Color::rgb(0, 122, 255)
                } else {
                    Color::rgb(56, 152, 255)
                }
            }
            Self::Lyrics => {
                if is_light {
                    Color::rgb(217, 119, 6)
                } else {
                    Color::rgb(251, 176, 59)
                }
            }
            Self::Library => {
                if is_light {
                    Color::rgb(13, 148, 136)
                } else {
                    Color::rgb(45, 212, 191)
                }
            }
            Self::Advanced => {
                if is_light {
                    Color::rgb(22, 163, 74)
                } else {
                    Color::rgb(52, 211, 153)
                }
            }
            Self::About => {
                if is_light {
                    Color::rgb(100, 116, 139)
                } else {
                    Color::rgb(148, 163, 184)
                }
            }
        }
    }
}

/// Second-level pages, opened from an entry row on their parent page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsDetailPage {
    Hotkeys,
    Proxy,
    BiliPlayback,
    Diagnostics,
    CustomSources,
    SpatialAudio,
    CustomColors,
    AppBackground,
    Material,
    Typography,
    Motion,
    QualityBadge,
    DesktopLyrics,
    Cache,
    RefreshRates,
    Plugins,
    Supporters,
}

impl SettingsDetailPage {
    pub const ALL: [SettingsDetailPage; 17] = [
        SettingsDetailPage::Hotkeys,
        SettingsDetailPage::Proxy,
        SettingsDetailPage::BiliPlayback,
        SettingsDetailPage::Diagnostics,
        SettingsDetailPage::CustomSources,
        SettingsDetailPage::SpatialAudio,
        SettingsDetailPage::CustomColors,
        SettingsDetailPage::AppBackground,
        SettingsDetailPage::Material,
        SettingsDetailPage::Typography,
        SettingsDetailPage::Motion,
        SettingsDetailPage::QualityBadge,
        SettingsDetailPage::DesktopLyrics,
        SettingsDetailPage::Cache,
        SettingsDetailPage::RefreshRates,
        SettingsDetailPage::Plugins,
        SettingsDetailPage::Supporters,
    ];

    pub const fn parent(self) -> SettingsSectionId {
        match self {
            Self::Hotkeys | Self::Proxy => SettingsSectionId::General,
            Self::BiliPlayback | Self::Diagnostics | Self::CustomSources => {
                SettingsSectionId::Sources
            }
            Self::SpatialAudio => SettingsSectionId::Audio,
            Self::CustomColors | Self::AppBackground | Self::Material => {
                SettingsSectionId::Appearance
            }
            Self::Typography | Self::Motion | Self::QualityBadge | Self::DesktopLyrics => {
                SettingsSectionId::Lyrics
            }
            Self::Cache | Self::RefreshRates | Self::Plugins => SettingsSectionId::Advanced,
            Self::Supporters => SettingsSectionId::About,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Hotkeys => "全局媒体快捷键",
            Self::Proxy => "网络代理",
            Self::BiliPlayback => "B 站播放选项",
            Self::Diagnostics => "诊断与修复",
            Self::CustomSources => "自定义音源",
            Self::SpatialAudio => "空间音频",
            Self::CustomColors => "自定义配色",
            Self::AppBackground => "应用背景",
            Self::Material => "材质与窗口",
            Self::Typography => "字体与排版",
            Self::Motion => "动效",
            Self::QualityBadge => "音质标识",
            Self::DesktopLyrics => "桌面歌词",
            Self::Cache => "缓存",
            Self::RefreshRates => "刷新率与动态封面",
            Self::Plugins => "插件",
            Self::Supporters => "支持者与贡献者",
        }
    }

    pub fn title_text(self) -> std::borrow::Cow<'static, str> {
        crate::i18n::ui_label(self.title())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingStepStatus {
    Completed,
    Active,
    Pending,
}

#[derive(Clone, Debug)]
pub struct BackendOnboardingStep {
    pub step_num: u8,
    pub title: &'static str,
    pub detail: String,
    pub status: OnboardingStepStatus,
    pub action_label: Option<&'static str>,
    pub action: Option<UiAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendFaqItem {
    pub question: &'static str,
    pub answer: &'static str,
}

#[derive(Clone, Debug)]
pub struct BackendOnboardingPlan {
    pub backend: PlaybackBackend,
    pub headline: &'static str,
    pub ready: bool,
    pub completed_steps: usize,
    pub steps: [BackendOnboardingStep; 3],
    pub primary_cta_label: Option<&'static str>,
    pub primary_cta_action: Option<UiAction>,
    pub faqs: Vec<BackendFaqItem>,
}

/// Settings navigation state: a page from the sidebar and, above it, at most one second-level page.
/// `active_subpage == None` is the overview, which only the Settings route shows.
#[derive(Clone, Debug)]
pub struct SettingsNavState {
    pub active_subpage: Option<SettingsSectionId>,
    pub active_detail: Option<SettingsDetailPage>,
    /// Scroll position of the first-level page while a second-level page covers it.
    parent_scroll_y: f32,
    pub home_scroll_y: f32,
    pub subpage_trans_spring: lyrics::Spring1D,
    pub subpage_trans_dir: f32,
    pub category_card_rects: [RectF; SettingsSectionId::COUNT],
    pub category_grid_height: f32,
    pub lyrics_font_language_tag: String,
    pub lyrics_font_language_picker_open: bool,
    pub lyrics_font_show_all: bool,
    pub lyrics_font_language_query: String,
    pub lyrics_font_language_search_focused: bool,
}

impl Default for SettingsNavState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsNavState {
    pub fn new() -> Self {
        let mut spring = lyrics::Spring1D::paced(1.0, pace::PANEL);
        spring.snap(1.0);
        Self {
            active_subpage: None,
            active_detail: None,
            parent_scroll_y: 0.0,
            home_scroll_y: 0.0,
            subpage_trans_spring: spring,
            subpage_trans_dir: 1.0,
            category_card_rects: [RectF::default(); SettingsSectionId::COUNT],
            category_grid_height: 310.0,
            lyrics_font_language_tag: "ja".to_string(),
            lyrics_font_language_picker_open: false,
            lyrics_font_show_all: false,
            lyrics_font_language_query: String::new(),
            lyrics_font_language_search_focused: false,
        }
    }

    #[inline]
    pub fn is_on_home(&self) -> bool {
        self.active_subpage.is_none()
    }

    #[inline]
    pub fn active_subpage(&self) -> Option<SettingsSectionId> {
        self.active_subpage
    }

    pub(super) fn close_language_picker(&mut self) {
        self.lyrics_font_language_picker_open = false;
        self.lyrics_font_show_all = false;
        self.lyrics_font_language_search_focused = false;
        self.lyrics_font_language_query.clear();
    }

    /// Covers the first-level page with one of its second-level pages.
    pub fn open_detail(&mut self, page: SettingsDetailPage, scroll_y: f32) {
        if self.active_detail.is_none() && self.active_subpage == Some(page.parent()) {
            self.parent_scroll_y = scroll_y.max(0.0);
        } else {
            self.parent_scroll_y = 0.0;
        }
        self.close_language_picker();
        self.active_subpage = Some(page.parent());
        self.active_detail = Some(page);
    }

    /// Returns to the first-level page and gives back the scroll position it had.
    pub fn close_detail(&mut self) -> Option<f32> {
        self.active_detail.take()?;
        self.close_language_picker();
        Some(std::mem::take(&mut self.parent_scroll_y))
    }

    /// Computes the Settings Home category grid layout, indexed by `SettingsSectionId::index()`
    /// and arranged visually in `SettingsSectionId::ALL`.
    pub fn compute_category_grid_layout(
        cx: f32,
        top_y: f32,
        cw: f32,
    ) -> ([RectF; SettingsSectionId::COUNT], f32) {
        let width = cw.max(180.0);
        let right = cx + width;
        let mut rects = [RectF::default(); SettingsSectionId::COUNT];

        if width >= CATEGORY_GRID_TWO_COL_BREAKPOINT_W {
            let gap = 10.0f32;
            let card_h = 70.0f32;
            let last_h = 60.0f32;
            let col_w = ((width - gap) * 0.5).max(80.0);
            let is_odd = SettingsSectionId::COUNT % 2 == 1;
            let paired_count = if is_odd {
                SettingsSectionId::COUNT - 1
            } else {
                SettingsSectionId::COUNT
            };
            let paired_rows = paired_count / 2;
            for (vis_idx, &sec) in SettingsSectionId::ALL.iter().enumerate() {
                if vis_idx < paired_count {
                    let row = vis_idx / 2;
                    let col = vis_idx % 2;
                    let x = cx + (col as f32) * (col_w + gap);
                    let w = if col == 1 { (right - x).max(1.0) } else { col_w };
                    let y = top_y + (row as f32) * (card_h + gap);
                    rects[sec.index()] = RectF::new(x, y, w, card_h);
                } else {
                    let y = top_y + (paired_rows as f32) * (card_h + gap);
                    rects[sec.index()] = RectF::new(cx, y, width, last_h);
                }
            }
            let total = if is_odd {
                (paired_rows as f32) * (card_h + gap) + last_h
            } else if paired_rows > 0 {
                (paired_rows as f32) * card_h + ((paired_rows - 1) as f32) * gap
            } else {
                0.0
            };
            (rects, total)
        } else {
            let gap = 10.0f32;
            let card_h = 66.0f32;
            for (vis_idx, &sec) in SettingsSectionId::ALL.iter().enumerate() {
                let y = top_y + (vis_idx as f32) * (card_h + gap);
                rects[sec.index()] = RectF::new(cx, y, width, card_h);
            }
            let total = (SettingsSectionId::COUNT as f32) * card_h
                + ((SettingsSectionId::COUNT - 1) as f32) * gap;
            (rects, total)
        }
    }

    pub fn sync_category_grid_layout(
        &mut self,
        rects: [RectF; SettingsSectionId::COUNT],
        grid_h: f32,
    ) {
        self.category_card_rects = rects;
        self.category_grid_height = grid_h.max(64.0);
    }

    pub fn open_subpage(
        &mut self,
        section: SettingsSectionId,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) {
        if self.active_subpage.is_none() {
            self.home_scroll_y = (*scroll_y).max(0.0);
        }
        let changed = self.active_subpage != Some(section);
        self.close_language_picker();
        self.active_detail = None;
        self.active_subpage = Some(section);
        *scroll_y = 0.0;
        *scroll_target_y = 0.0;
        *scroll_vel_y = 0.0;
        if reduce_motion || !changed {
            self.subpage_trans_spring.snap(1.0);
        } else {
            self.subpage_trans_dir = 1.0;
            self.subpage_trans_spring = lyrics::Spring1D::paced(0.0, pace::PANEL);
            self.subpage_trans_spring.target = 1.0;
        }
    }

    pub fn open_subpage_instant(&mut self, section: SettingsSectionId) {
        self.close_language_picker();
        self.active_detail = None;
        self.active_subpage = Some(section);
        self.subpage_trans_dir = 1.0;
        self.subpage_trans_spring.snap(1.0);
    }

    pub fn navigate_root(
        &mut self,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) -> bool {
        if self.active_subpage.is_none() {
            return false;
        }
        self.active_subpage = None;
        let restored = self.home_scroll_y.max(0.0);
        self.close_language_picker();
        self.active_detail = None;
        *scroll_y = restored;
        *scroll_target_y = restored;
        *scroll_vel_y = 0.0;
        if reduce_motion {
            self.subpage_trans_spring.snap(1.0);
        } else {
            self.subpage_trans_dir = -1.0;
            self.subpage_trans_spring = lyrics::Spring1D::paced(0.0, pace::PANEL);
            self.subpage_trans_spring.target = 1.0;
        }
        true
    }

    pub fn reset_to_root_instant(&mut self) {
        self.active_subpage = None;
        self.active_detail = None;
        self.home_scroll_y = 0.0;
        self.subpage_trans_dir = 1.0;
        self.subpage_trans_spring.snap(1.0);
    }

    pub fn step(&mut self, dt_sec: f32, reduce_motion: bool) {
        if reduce_motion {
            self.subpage_trans_spring.snap(1.0);
            return;
        }
        let dt = dt_sec.clamp(0.0, 0.08);
        self.subpage_trans_spring.target = 1.0;
        self.subpage_trans_spring.step(dt);
        if self.subpage_trans_spring.is_settled_norm() {
            self.subpage_trans_spring.snap(1.0);
        }
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        !self.subpage_trans_spring.is_settled_norm()
    }

    #[inline]
    pub fn top_guard_bottom(&self) -> f32 {
        TOP_BAR_GUARD_H
    }

    pub fn on_leave_settings(&mut self) {
        self.subpage_trans_spring.snap(1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_grid_never_overlaps_or_overflows_across_widths() {
        for &win_w in &[1280.0f32, 960.0, 760.0, 560.0, 440.0, 420.0, 320.0] {
            let inner_w = (win_w - 64.0).max(200.0);
            let cw = inner_w.min(700.0);
            let cx = 32.0 + ((inner_w - cw) * 0.5).max(0.0);
            let top_y = 260.0f32;
            let (rects, grid_h) = SettingsNavState::compute_category_grid_layout(cx, top_y, cw);
            assert!(grid_h > 200.0);
            for i in 0..SettingsSectionId::COUNT {
                assert!(rects[i].w >= 80.0, "card {i} width too narrow at w={win_w}");
                assert!(rects[i].h >= 60.0, "card {i} height too small at w={win_w}");
                assert!(rects[i].x >= cx - 0.01);
                assert!(rects[i].right() <= cx + cw + 0.01);
                assert!(rects[i].y >= top_y - 0.01);
                assert!(rects[i].bottom() <= top_y + grid_h + 0.01);
                for j in (i + 1)..SettingsSectionId::COUNT {
                    let ox = rects[i].x < rects[j].right() - 0.5
                        && rects[j].x < rects[i].right() - 0.5;
                    let oy = rects[i].y < rects[j].bottom() - 0.5
                        && rects[j].y < rects[i].bottom() - 0.5;
                    assert!(!(ox && oy), "category cards {i} and {j} overlap at w={win_w}");
                }
            }
        }
    }

    #[test]
    fn open_subpage_and_navigate_root_preserve_home_scroll_and_settle() {
        let mut nav = SettingsNavState::new();
        assert!(nav.is_on_home());
        assert!(!nav.is_animating());

        let mut scroll_y = 148.0f32;
        let mut scroll_target_y = 148.0f32;
        let mut scroll_vel_y = 12.0f32;

        nav.open_subpage(
            SettingsSectionId::Appearance,
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            false,
        );
        assert_eq!(nav.active_subpage(), Some(SettingsSectionId::Appearance));
        assert!(!nav.is_on_home());
        assert!((nav.home_scroll_y - 148.0).abs() < 0.01);
        assert!(scroll_y.abs() < 0.01);
        assert!(scroll_target_y.abs() < 0.01);
        assert!(scroll_vel_y.abs() < 0.01);
        assert!(nav.is_animating());

        for _ in 0..90 {
            nav.step(0.016, false);
        }
        assert!(!nav.is_animating());
        assert!((nav.subpage_trans_spring.value - 1.0).abs() < 0.001);

        scroll_y = 420.0;
        scroll_target_y = 420.0;
        assert!(nav.navigate_root(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            false,
        ));
        assert!(nav.is_on_home());
        assert!((scroll_y - 148.0).abs() < 0.01);
        assert!((scroll_target_y - 148.0).abs() < 0.01);
        assert!(nav.is_animating());

        for _ in 0..90 {
            nav.step(0.016, false);
        }
        assert!(!nav.is_animating());
        assert!(!nav.navigate_root(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            false,
        ));
    }

    #[test]
    fn reduce_motion_snaps_subpage_transitions_immediately() {
        let mut nav = SettingsNavState::new();
        let mut scroll_y = 40.0;
        let mut scroll_target_y = 40.0;
        let mut scroll_vel_y = 0.0;

        nav.open_subpage(
            SettingsSectionId::Lyrics,
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            true,
        );
        assert_eq!(nav.active_subpage(), Some(SettingsSectionId::Lyrics));
        assert!(!nav.is_animating());
        assert!((nav.subpage_trans_spring.value - 1.0).abs() < 1e-4);

        assert!(nav.navigate_root(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            true,
        ));
        assert!(nav.is_on_home());
        assert!(!nav.is_animating());
        assert!((scroll_y - 40.0).abs() < 1e-4);
    }

    #[test]
    fn detail_page_returns_to_the_scroll_position_of_its_parent() {
        let mut nav = SettingsNavState::new();
        nav.open_subpage_instant(SettingsSectionId::Lyrics);
        nav.open_detail(SettingsDetailPage::DesktopLyrics, 212.0);
        assert_eq!(nav.active_detail, Some(SettingsDetailPage::DesktopLyrics));
        assert_eq!(nav.close_detail(), Some(212.0));
        assert_eq!(nav.active_subpage(), Some(SettingsSectionId::Lyrics));
        assert_eq!(nav.close_detail(), None);

        // Opened from another page: the parent was not on screen, so it starts at its top.
        nav.open_detail(SettingsDetailPage::Diagnostics, 212.0);
        assert_eq!(nav.active_subpage(), Some(SettingsSectionId::Sources));
        assert_eq!(nav.close_detail(), Some(0.0));

        // The sidebar always shows the first level.
        nav.open_detail(SettingsDetailPage::Plugins, 0.0);
        nav.open_subpage_instant(SettingsSectionId::Advanced);
        assert_eq!(nav.active_detail, None);
    }
}
