use super::settings_model::TOP_BAR_GUARD_H;
use crate::d2d_renderer::SfIcon;
use crate::lyrics;
use crate::theme::RectF;

/// Corner radius of Stage 1 Overview Bento cards (DIP).
pub const HERO_CARD_RADIUS: f32 = 14.0;
/// Corner radius of Stage 2 Docked pill buttons (DIP).
pub const DOCK_PILL_RADIUS: f32 = 15.0;
/// Corner radius of Stage 2 Docked Liquid Glass capsule shell (DIP).
pub const DOCK_BAR_RADIUS: f32 = 19.0;
/// Screen Y of Stage 2 Docked capsule (10px below floating top chrome `y = 14..48`).
pub const DOCK_BAR_Y: f32 = 58.0;
/// Height of Stage 2 Docked capsule (`y = 58..96`).
pub const DOCK_BAR_H: f32 = 38.0;
/// Top hit-test / hover guard height while Docked (`2px` below capsule bottom `96.0`).
pub const TOP_GUARD_DOCKED_H: f32 = 98.0;
/// Content-layer Y origin in `draw_main_content_layer` (`start_y` at `scroll_y = 0`).
pub const SETTINGS_CONTENT_START_Y: f32 = 62.0;
/// Vertical spacer above Section 1 in Docked mode (`62 + 46 = 108`, 12px below capsule bottom `96`).
/// Matches the `46px` Overview title block height so `Overview - Docked == hero_h + HERO_BOTTOM_GAP`.
pub const DOCKED_CONTENT_TOP_SPACER: f32 = 46.0;
/// Vertical gap between Stage 1 Bento Grid and Section 1 (DIP).
pub const HERO_BOTTOM_GAP: f32 = 16.0;
/// Downward scroll threshold (DIP) that auto-docks Overview into Stage 2.
pub const DOCK_SCROLL_THRESHOLD_Y: f32 = 52.0;
/// Minimum seconds spent Docked before an upward wheel at `scroll_y == 0` blooms back to Overview.
pub const WHEEL_BLOOM_COOLDOWN_SEC: f32 = 0.42;
/// Upward wheel pixel accumulation required at `scroll_y == 0` to bloom back to Overview.
pub const WHEEL_BLOOM_THRESHOLD_PX: f32 = 45.0;
/// Per-card spring stagger delay (seconds) during Overview <-> Docked flight.
pub const STAGGER_PER_CARD_SEC: f32 = 0.014;
/// Width breakpoint below which Overview switches from 3+4 Bento to 2x4 Compact grid.
pub const HERO_COMPACT_BREAKPOINT_W: f32 = 520.0;
/// Dock bar width breakpoint below which inactive pills drop icons so all 7 labels fit cleanly.
pub const DOCK_COMPACT_PILLS_BREAKPOINT_W: f32 = 560.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum SettingsSectionId {
    Sources = 0,
    Audio = 1,
    Appearance = 2,
    Performance = 3,
    Lyrics = 4,
    Visualizer = 5,
    About = 6,
}

impl SettingsSectionId {
    pub const COUNT: usize = 7;

    pub const ALL: [SettingsSectionId; Self::COUNT] = [
        SettingsSectionId::Sources,
        SettingsSectionId::Audio,
        SettingsSectionId::Appearance,
        SettingsSectionId::Performance,
        SettingsSectionId::Lyrics,
        SettingsSectionId::Visualizer,
        SettingsSectionId::About,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn short_title(self) -> &'static str {
        match self {
            Self::Sources => "音乐源",
            Self::Audio => "音频",
            Self::Appearance => "外观",
            Self::Performance => "性能",
            Self::Lyrics => "歌词",
            Self::Visualizer => "可视化",
            Self::About => "关于",
        }
    }

    #[inline]
    pub const fn icon(self) -> SfIcon {
        match self {
            Self::Sources => SfIcon::MusicNote,
            Self::Audio => SfIcon::Speaker,
            Self::Appearance => SfIcon::Sparkles,
            Self::Performance => SfIcon::Heartbeat,
            Self::Lyrics => SfIcon::LyricsBubble,
            Self::Visualizer => SfIcon::Visualizer,
            Self::About => SfIcon::Gear,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsDockMode {
    Overview,
    Docked,
}

#[derive(Clone, Debug)]
pub struct SettingsMorphFlight {
    pub to_mode: SettingsDockMode,
    pub elapsed_sec: f32,
    pub from_rects: [RectF; SettingsSectionId::COUNT],
    pub from_radii: [f32; SettingsSectionId::COUNT],
    pub springs: [lyrics::Spring1D; SettingsSectionId::COUNT],
}

impl SettingsMorphFlight {
    pub fn new(
        to_mode: SettingsDockMode,
        from_rects: [RectF; SettingsSectionId::COUNT],
        from_radii: [f32; SettingsSectionId::COUNT],
    ) -> Self {
        let mut springs = [lyrics::Spring1D::new(0.0, 1.0, 300.0, 28.0); SettingsSectionId::COUNT];
        for s in &mut springs {
            s.target = 1.0;
        }
        Self {
            to_mode,
            elapsed_sec: 0.0,
            from_rects,
            from_radii,
            springs,
        }
    }

    pub fn step(&mut self, dt_sec: f32) {
        let dt = dt_sec.clamp(0.0, 0.08);
        self.elapsed_sec += dt;
        for (i, sp) in self.springs.iter_mut().enumerate() {
            let delay = (i as f32) * STAGGER_PER_CARD_SEC;
            if self.elapsed_sec > delay {
                let active_dt = dt.min(self.elapsed_sec - delay);
                sp.step(active_dt);
                if sp.is_settled_norm() {
                    sp.snap(1.0);
                }
            }
        }
    }

    pub fn is_settled(&self) -> bool {
        let max_delay = ((SettingsSectionId::COUNT - 1) as f32) * STAGGER_PER_CARD_SEC;
        self.elapsed_sec >= 1.5
            || (self.elapsed_sec >= max_delay && self.springs.iter().all(|s| s.is_settled_norm()))
    }
}

#[derive(Clone, Debug)]
pub struct SettingsNavState {
    pub mode: SettingsDockMode,
    pub active_section: SettingsSectionId,
    pub dock_alpha_spring: lyrics::Spring1D,
    pub content_settle_spring: lyrics::Spring1D,
    pub flight: Option<SettingsMorphFlight>,
    pub hero_rects: [RectF; SettingsSectionId::COUNT],
    pub dock_bar_rect: RectF,
    pub dock_pill_rects: [RectF; SettingsSectionId::COUNT],
    pub overview_btn_rect: RectF,
    pub compact_pills: bool,
    pub hero_height: f32,
    pub section_offsets_y: [f32; SettingsSectionId::COUNT],
    pub section_offsets_valid: bool,
    pub pending_jump_section: Option<SettingsSectionId>,
    pub up_wheel_accum: f32,
    pub docked_elapsed_sec: f32,
    pub suppress_spy_until_scroll_settled: bool,
    last_spy_scroll_y: f32,
}

impl Default for SettingsNavState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsNavState {
    pub fn new() -> Self {
        Self {
            mode: SettingsDockMode::Overview,
            active_section: SettingsSectionId::Sources,
            dock_alpha_spring: lyrics::Spring1D::new(0.0, 1.0, 320.0, 34.0),
            content_settle_spring: lyrics::Spring1D::new(0.0, 1.0, 300.0, 34.0),
            flight: None,
            hero_rects: [RectF::default(); SettingsSectionId::COUNT],
            dock_bar_rect: RectF::default(),
            dock_pill_rects: [RectF::default(); SettingsSectionId::COUNT],
            overview_btn_rect: RectF::default(),
            compact_pills: false,
            hero_height: 128.0,
            section_offsets_y: [0.0; SettingsSectionId::COUNT],
            section_offsets_valid: false,
            pending_jump_section: None,
            up_wheel_accum: 0.0,
            docked_elapsed_sec: 0.0,
            suppress_spy_until_scroll_settled: false,
            last_spy_scroll_y: 0.0,
        }
    }

    /// Computes deterministic Stage 1 Overview Bento card rectangles and total grid height.
    /// - Regular (`cw >= 520.0`): Row 1 = 3 cards (`Sources`, `Audio`, `Appearance`),
    ///   Row 2 = 4 cards (`Performance`, `Lyrics`, `Visualizer`, `About`), `card_h = 60.0`, `gap = 8.0`, total `128.0`.
    /// - Compact (`cw < 520.0`): 2 columns x 4 rows (row 4 spans full `cw`), `card_h = 54.0`, `gap = 8.0`, total `240.0`.
    pub fn compute_hero_layout(
        cx: f32,
        top_y: f32,
        cw: f32,
    ) -> ([RectF; SettingsSectionId::COUNT], f32) {
        let gap = 8.0f32;
        let width = cw.max(180.0);
        let right = cx + width;
        let mut rects = [RectF::default(); SettingsSectionId::COUNT];

        if width >= HERO_COMPACT_BREAKPOINT_W {
            let card_h = 60.0f32;
            // Row 1: 3 equal cards
            let w1 = ((width - gap * 2.0) / 3.0).max(40.0);
            for i in 0..3 {
                let x = cx + (i as f32) * (w1 + gap);
                let w = if i == 2 { (right - x).max(1.0) } else { w1 };
                rects[i] = RectF::new(x, top_y, w, card_h);
            }
            // Row 2: 4 equal cards
            let y2 = top_y + card_h + gap;
            let w2 = ((width - gap * 3.0) / 4.0).max(40.0);
            for j in 0..4 {
                let x = cx + (j as f32) * (w2 + gap);
                let w = if j == 3 { (right - x).max(1.0) } else { w2 };
                rects[3 + j] = RectF::new(x, y2, w, card_h);
            }
            (rects, card_h * 2.0 + gap)
        } else {
            let card_h = 54.0f32;
            let col_w = ((width - gap) * 0.5).max(40.0);
            for i in 0..6 {
                let row = i / 2;
                let col = i % 2;
                let x = cx + (col as f32) * (col_w + gap);
                let w = if col == 1 { (right - x).max(1.0) } else { col_w };
                let y = top_y + (row as f32) * (card_h + gap);
                rects[i] = RectF::new(x, y, w, card_h);
            }
            let y_last = top_y + 3.0 * (card_h + gap);
            rects[6] = RectF::new(cx, y_last, width, card_h);
            (rects, card_h * 4.0 + gap * 3.0)
        }
    }

    /// Computes deterministic Stage 2 Docked horizontal capsule layout:
    /// `(bar_rect, overview_btn_rect, pill_rects, compact_pills)`.
    pub fn compute_dock_layout(
        content_area: RectF,
    ) -> (RectF, RectF, [RectF; SettingsSectionId::COUNT], bool) {
        let safe_area_w = content_area.w.max(200.0);
        let min_bar_w = 260.0f32.min(safe_area_w);
        let bar_w = (safe_area_w - 28.0).clamp(min_bar_w, 700.0).min(safe_area_w);
        let bar_x = content_area.x + ((safe_area_w - bar_w) * 0.5).max(0.0);
        let bar_rect = RectF::new(bar_x, DOCK_BAR_Y, bar_w, DOCK_BAR_H);

        let pad_x = 5.0f32;
        let item_h = 30.0f32;
        let item_y = bar_rect.y + (bar_rect.h - item_h) * 0.5;
        let overview_btn_rect = RectF::new(bar_rect.x + pad_x, item_y, 30.0, item_h);

        let compact_pills = bar_rect.w < DOCK_COMPACT_PILLS_BREAKPOINT_W;
        let pills_x0 = overview_btn_rect.right() + 11.0;
        let pills_right = (bar_rect.right() - pad_x).max(pills_x0 + 70.0);
        let pill_gap = if compact_pills { 2.0f32 } else { 4.0f32 };
        let usable_w = (pills_right - pills_x0 - pill_gap * 6.0).max(70.0);

        // Mild proportional weights (sum = 7.0) so longer English/CJK labels like "Appearance"
        // and "Performance" get comfortable breathing room while keeping rhythm uniform.
        const WEIGHTS: [f32; SettingsSectionId::COUNT] = [1.02, 0.90, 1.12, 1.14, 0.94, 1.06, 0.82];
        const WEIGHT_SUM: f32 = 7.0;

        let mut pill_rects = [RectF::default(); SettingsSectionId::COUNT];
        let mut cursor_x = pills_x0;
        for i in 0..SettingsSectionId::COUNT {
            let w = if i == SettingsSectionId::COUNT - 1 {
                (pills_right - cursor_x).max(10.0)
            } else {
                usable_w * (WEIGHTS[i] / WEIGHT_SUM)
            };
            pill_rects[i] = RectF::new(cursor_x, item_y, w, item_h);
            cursor_x += w + pill_gap;
        }

        (bar_rect, overview_btn_rect, pill_rects, compact_pills)
    }

    pub fn sync_dock_layout(&mut self, content_area: RectF) {
        let (bar, btn, pills, compact) = Self::compute_dock_layout(content_area);
        self.dock_bar_rect = bar;
        self.overview_btn_rect = btn;
        self.dock_pill_rects = pills;
        self.compact_pills = compact;
    }

    pub fn sync_hero_layout(&mut self, rects: [RectF; SettingsSectionId::COUNT], hero_h: f32) {
        self.hero_rects = rects;
        self.hero_height = hero_h.max(54.0);
    }

    #[inline]
    pub fn record_section_offset(&mut self, section: SettingsSectionId, offset_y: f32) {
        self.section_offsets_y[section.index()] = offset_y.max(0.0);
    }

    #[inline]
    pub fn finish_section_offsets(&mut self) {
        self.section_offsets_valid = true;
    }

    #[inline]
    pub fn flight_target_rects_and_radius(&self) -> (&[RectF; SettingsSectionId::COUNT], f32) {
        let target_mode = self
            .flight
            .as_ref()
            .map(|f| f.to_mode)
            .unwrap_or(self.mode);
        match target_mode {
            SettingsDockMode::Docked => (&self.dock_pill_rects, DOCK_PILL_RADIUS),
            SettingsDockMode::Overview => (&self.hero_rects, HERO_CARD_RADIUS),
        }
    }

    /// Samples live `(rect, radius, clamped_progress_t)` for all 7 morph surfaces during flight
    /// (used both for rendering and for zero-teleport mid-flight reversal).
    pub fn sample_flight_rects(
        &self,
        target_rects: &[RectF; SettingsSectionId::COUNT],
        target_radius: f32,
    ) -> [(RectF, f32, f32); SettingsSectionId::COUNT] {
        let Some(ref fl) = self.flight else {
            return std::array::from_fn(|i| (target_rects[i], target_radius, 1.0));
        };
        let arc_amp = match fl.to_mode {
            SettingsDockMode::Docked => -10.0f32,
            SettingsDockMode::Overview => 8.0f32,
        };
        std::array::from_fn(|i| {
            let raw_t = fl.springs[i].value;
            let t_norm = raw_t.clamp(0.0, 1.0);
            let from = fl.from_rects[i];
            let to = target_rects[i];
            let arc_dy = arc_amp * (std::f32::consts::PI * t_norm).sin();
            let x = from.x + (to.x - from.x) * raw_t;
            let y = from.y + (to.y - from.y) * raw_t + arc_dy;
            let w = (from.w + (to.w - from.w) * raw_t).max(1.0);
            let h = (from.h + (to.h - from.h) * raw_t).max(1.0);
            let rad = (fl.from_radii[i] + (target_radius - fl.from_radii[i]) * t_norm).max(0.0);
            (RectF::new(x, y, w, h), rad, t_norm)
        })
    }

    #[inline]
    pub fn is_animating(&self) -> bool {
        self.flight.is_some()
            || !self.dock_alpha_spring.is_settled_norm()
            || !self.content_settle_spring.is_settled()
    }

    #[inline]
    pub fn is_dock_bar_visible(&self) -> bool {
        self.mode == SettingsDockMode::Docked
            || self.dock_alpha_spring.value > 0.01
            || self.flight.is_some()
    }

    #[inline]
    pub fn top_guard_bottom(&self) -> f32 {
        if self.mode == SettingsDockMode::Docked && self.dock_alpha_spring.value > 0.25 {
            TOP_GUARD_DOCKED_H
        } else {
            TOP_BAR_GUARD_H
        }
    }

    fn capture_flight_origins(
        &self,
        to_mode: SettingsDockMode,
    ) -> Option<(
        [RectF; SettingsSectionId::COUNT],
        [f32; SettingsSectionId::COUNT],
    )> {
        if self.flight.is_some() {
            let (prev_targets, prev_rad) = self.flight_target_rects_and_radius();
            let samples = self.sample_flight_rects(prev_targets, prev_rad);
            let rects = std::array::from_fn(|i| samples[i].0);
            let radii = std::array::from_fn(|i| samples[i].1);
            if rects[0].w > 1.0 && rects[0].h > 1.0 {
                return Some((rects, radii));
            }
            return None;
        }
        match to_mode {
            SettingsDockMode::Docked => {
                if self.hero_rects[0].w > 1.0 && self.dock_pill_rects[0].w > 1.0 {
                    Some((self.hero_rects, [HERO_CARD_RADIUS; SettingsSectionId::COUNT]))
                } else {
                    None
                }
            }
            SettingsDockMode::Overview => {
                if self.dock_pill_rects[0].w > 1.0 && self.hero_rects[0].w > 1.0 {
                    Some((
                        self.dock_pill_rects,
                        [DOCK_PILL_RADIUS; SettingsSectionId::COUNT],
                    ))
                } else {
                    None
                }
            }
        }
    }

    fn begin_mode_transition(&mut self, to_mode: SettingsDockMode, reduce_motion: bool) {
        let target_alpha = match to_mode {
            SettingsDockMode::Docked => 1.0,
            SettingsDockMode::Overview => 0.0,
        };
        if reduce_motion {
            self.mode = to_mode;
            self.flight = None;
            self.dock_alpha_spring.snap(target_alpha);
            self.content_settle_spring.snap(0.0);
            return;
        }
        let origins = self.capture_flight_origins(to_mode);
        self.mode = to_mode;
        self.dock_alpha_spring.target = target_alpha;
        self.flight = origins.map(|(rects, radii)| SettingsMorphFlight::new(to_mode, rects, radii));
    }

    /// Auto-docks from `Overview` into `Docked` when scrolling down past `DOCK_SCROLL_THRESHOLD_Y`,
    /// absorbing the collapsed Bento height in `content_settle_spring` so Section 1 has 0px jump.
    pub fn dock_from_scroll(
        &mut self,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        reduce_motion: bool,
    ) -> bool {
        if self.mode != SettingsDockMode::Overview {
            return false;
        }
        if *scroll_target_y <= DOCK_SCROLL_THRESHOLD_Y && *scroll_y <= DOCK_SCROLL_THRESHOLD_Y {
            return false;
        }
        let removed_h = self.hero_height + HERO_BOTTOM_GAP;
        let old_sec1_y = SETTINGS_CONTENT_START_Y - *scroll_y
            + DOCKED_CONTENT_TOP_SPACER
            + removed_h
            + self.content_settle_spring.value;
        *scroll_y = (*scroll_y - removed_h).max(0.0);
        *scroll_target_y = (*scroll_target_y - removed_h).max(0.0);
        let new_base_sec1_y = SETTINGS_CONTENT_START_Y - *scroll_y + DOCKED_CONTENT_TOP_SPACER;
        let needed_settle = old_sec1_y - new_base_sec1_y;

        self.begin_mode_transition(SettingsDockMode::Docked, reduce_motion);
        if !reduce_motion {
            self.content_settle_spring.value = needed_settle;
            self.content_settle_spring.velocity = 0.0;
            self.content_settle_spring.target = 0.0;
        }
        self.docked_elapsed_sec = 0.0;
        self.up_wheel_accum = 0.0;
        self.last_spy_scroll_y = *scroll_y;
        true
    }

    /// Immediately docks without morph flight for deep-link scroll hooks (e.g. diagnostics / NAS).
    pub fn dock_instant(&mut self, section: SettingsSectionId) {
        self.mode = SettingsDockMode::Docked;
        self.active_section = section;
        self.flight = None;
        self.dock_alpha_spring.snap(1.0);
        self.content_settle_spring.snap(0.0);
        self.pending_jump_section = None;
        self.up_wheel_accum = 0.0;
        self.docked_elapsed_sec = WHEEL_BLOOM_COOLDOWN_SEC;
        self.suppress_spy_until_scroll_settled = true;
    }

    /// Jumps to a section from either a Stage 1 Bento card (docking with morph flight)
    /// or a Stage 2 Docked pill (smooth-scrolling directly).
    pub fn jump_to_section(
        &mut self,
        section: SettingsSectionId,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) {
        self.active_section = section;
        self.suppress_spy_until_scroll_settled = true;
        self.up_wheel_accum = 0.0;

        if self.mode == SettingsDockMode::Overview {
            let removed_h = self.hero_height + HERO_BOTTOM_GAP;
            let old_sec1_y = SETTINGS_CONTENT_START_Y - *scroll_y
                + DOCKED_CONTENT_TOP_SPACER
                + removed_h
                + self.content_settle_spring.value;
            *scroll_y = (*scroll_y - removed_h).max(0.0);
            let new_base_sec1_y = SETTINGS_CONTENT_START_Y - *scroll_y + DOCKED_CONTENT_TOP_SPACER;
            let needed_settle = old_sec1_y - new_base_sec1_y;

            self.begin_mode_transition(SettingsDockMode::Docked, reduce_motion);
            if !reduce_motion {
                self.content_settle_spring.value = needed_settle;
                self.content_settle_spring.velocity = 0.0;
                self.content_settle_spring.target = 0.0;
            }
            self.docked_elapsed_sec = 0.0;
        }

        if self.section_offsets_valid {
            let target = (self.section_offsets_y[section.index()] - 10.0).max(0.0);
            *scroll_target_y = target;
            if reduce_motion {
                *scroll_y = target;
                *scroll_vel_y = 0.0;
            }
            self.pending_jump_section = None;
        } else {
            self.pending_jump_section = Some(section);
        }
        self.last_spy_scroll_y = *scroll_y;
    }

    /// Resolves any queued section jump once `draw_settings_page` has populated `section_offsets_y`.
    pub fn resolve_pending_jump(
        &mut self,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) {
        if !self.section_offsets_valid {
            return;
        }
        if let Some(sec) = self.pending_jump_section.take() {
            let target = (self.section_offsets_y[sec.index()] - 10.0).max(0.0);
            *scroll_target_y = target;
            if reduce_motion {
                *scroll_y = target;
                *scroll_vel_y = 0.0;
            }
            self.last_spy_scroll_y = *scroll_y;
        }
    }

    /// Blooms from `Docked` back into `Overview` (via `[⊞]`, `Esc`, or upward wheel at top).
    pub fn expand_overview(
        &mut self,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) -> bool {
        if self.mode != SettingsDockMode::Docked {
            return false;
        }
        let removed_h = self.hero_height + HERO_BOTTOM_GAP;
        let old_sec1_y = SETTINGS_CONTENT_START_Y - *scroll_y
            + DOCKED_CONTENT_TOP_SPACER
            + self.content_settle_spring.value;
        *scroll_y = 0.0;
        *scroll_target_y = 0.0;
        *scroll_vel_y = 0.0;
        let new_base_sec1_y = SETTINGS_CONTENT_START_Y + DOCKED_CONTENT_TOP_SPACER + removed_h;
        let needed_settle = (old_sec1_y - new_base_sec1_y).clamp(-removed_h, 0.0);

        self.begin_mode_transition(SettingsDockMode::Overview, reduce_motion);
        if !reduce_motion {
            self.content_settle_spring.value = needed_settle;
            self.content_settle_spring.velocity = 0.0;
            self.content_settle_spring.target = 0.0;
        }
        self.up_wheel_accum = 0.0;
        self.docked_elapsed_sec = 0.0;
        self.pending_jump_section = None;
        self.suppress_spy_until_scroll_settled = false;
        self.last_spy_scroll_y = 0.0;
        true
    }

    /// Handles upward mouse wheel (`px > 0.0`) while `Docked` at the very top of Settings.
    /// Returns `true` if the threshold was crossed and Overview bloomed.
    pub fn on_upward_wheel_at_top(
        &mut self,
        px: f32,
        scroll_y: &mut f32,
        scroll_target_y: &mut f32,
        scroll_vel_y: &mut f32,
        reduce_motion: bool,
    ) -> bool {
        if self.mode != SettingsDockMode::Docked {
            self.up_wheel_accum = 0.0;
            return false;
        }
        if px <= 0.0 || *scroll_y > 1.5 || *scroll_target_y > 1.5 {
            self.up_wheel_accum = 0.0;
            return false;
        }
        if self.docked_elapsed_sec < WHEEL_BLOOM_COOLDOWN_SEC {
            return false;
        }
        self.up_wheel_accum += px;
        if self.up_wheel_accum >= WHEEL_BLOOM_THRESHOLD_PX {
            return self.expand_overview(scroll_y, scroll_target_y, scroll_vel_y, reduce_motion);
        }
        false
    }

    /// Advances springs, morph flight, cooldown timers, and Scroll-Spy each frame on Settings.
    pub fn step(
        &mut self,
        dt_sec: f32,
        reduce_motion: bool,
        scroll_y: f32,
        scroll_target_y: f32,
        scroll_vel_y: f32,
        max_scroll_y: f32,
    ) {
        let dt = dt_sec.clamp(0.0, 0.08);
        if self.mode == SettingsDockMode::Docked {
            self.docked_elapsed_sec = (self.docked_elapsed_sec + dt).min(10.0);
        } else {
            self.docked_elapsed_sec = 0.0;
        }

        if scroll_y > 1.5 || scroll_target_y > 1.5 {
            self.up_wheel_accum = 0.0;
        } else if self.up_wheel_accum > 0.0 {
            self.up_wheel_accum = (self.up_wheel_accum - dt * 60.0).max(0.0);
        }

        let target_alpha = match self.mode {
            SettingsDockMode::Docked => 1.0,
            SettingsDockMode::Overview => 0.0,
        };
        if reduce_motion {
            self.dock_alpha_spring.snap(target_alpha);
            self.content_settle_spring.snap(0.0);
            self.flight = None;
        } else {
            self.dock_alpha_spring.target = target_alpha;
            self.dock_alpha_spring.step(dt);
            if self.dock_alpha_spring.is_settled_norm() {
                self.dock_alpha_spring.snap(target_alpha);
            }
            self.content_settle_spring.target = 0.0;
            self.content_settle_spring.step(dt);
            if self.content_settle_spring.is_settled() {
                self.content_settle_spring.snap(0.0);
            }
            if let Some(ref mut fl) = self.flight {
                fl.step(dt);
                if fl.is_settled() {
                    self.flight = None;
                }
            }
        }

        if self.suppress_spy_until_scroll_settled {
            if (scroll_y - scroll_target_y).abs() < 4.0 {
                self.suppress_spy_until_scroll_settled = false;
                self.last_spy_scroll_y = scroll_y;
            }
        } else if self.mode == SettingsDockMode::Docked && self.section_offsets_valid {
            if (scroll_y - self.last_spy_scroll_y).abs() > 0.5 || scroll_vel_y.abs() > 0.5 {
                self.last_spy_scroll_y = scroll_y;
                self.active_section = self.section_for_scroll(scroll_y, max_scroll_y);
            }
        }
    }

    /// Computes which section corresponds to the current scroll offset in Docked mode.
    pub fn section_for_scroll(&self, scroll_y: f32, max_scroll_y: f32) -> SettingsSectionId {
        if max_scroll_y > 16.0 && scroll_y >= max_scroll_y - 4.0 {
            return SettingsSectionId::About;
        }
        let probe = scroll_y + 72.0;
        for &sec in SettingsSectionId::ALL.iter().rev() {
            if self.section_offsets_y[sec.index()] <= probe {
                return sec;
            }
        }
        SettingsSectionId::Sources
    }

    /// Cleans up transient flight & wheel accumulation when navigating away from Settings.
    pub fn on_leave_settings(&mut self) {
        self.flight = None;
        self.up_wheel_accum = 0.0;
        self.pending_jump_section = None;
        self.content_settle_spring.snap(0.0);
        let alpha = match self.mode {
            SettingsDockMode::Docked => 1.0,
            SettingsDockMode::Overview => 0.0,
        };
        self.dock_alpha_spring.snap(alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded_nav(content_area: RectF) -> SettingsNavState {
        let mut nav = SettingsNavState::new();
        let inner_w = (content_area.w - 64.0).max(200.0);
        let cw = inner_w.min(700.0);
        let cx = content_area.x + 32.0 + ((inner_w - cw) * 0.5).max(0.0);
        let (hero_rects, hero_h) = SettingsNavState::compute_hero_layout(
            cx,
            SETTINGS_CONTENT_START_Y + DOCKED_CONTENT_TOP_SPACER,
            cw,
        );
        nav.sync_hero_layout(hero_rects, hero_h);
        nav.sync_dock_layout(content_area);
        let offsets = [0.0, 420.0, 880.0, 1620.0, 2320.0, 2940.0, 3360.0];
        for (i, &off) in offsets.iter().enumerate() {
            nav.record_section_offset(SettingsSectionId::ALL[i], off);
        }
        nav.finish_section_offsets();
        nav
    }

    #[test]
    fn hero_and_dock_layouts_never_overlap_or_overflow_across_widths() {
        for &win_w in &[1280.0f32, 960.0, 760.0, 560.0, 420.0, 320.0] {
            let content_area = RectF::new(0.0, 0.0, win_w, 760.0);
            let inner_w = (win_w - 64.0).max(200.0);
            let cw = inner_w.min(700.0);
            let cx = 32.0 + ((inner_w - cw) * 0.5).max(0.0);
            let (hero, hero_h) = SettingsNavState::compute_hero_layout(cx, 108.0, cw);
            if cw >= HERO_COMPACT_BREAKPOINT_W {
                assert!((hero_h - 128.0).abs() < 0.01);
            } else {
                assert!((hero_h - 240.0).abs() < 0.01);
            }
            for i in 0..SettingsSectionId::COUNT {
                assert!(hero[i].x >= cx - 0.01);
                assert!(hero[i].right() <= cx + cw + 0.01);
                assert!(hero[i].y >= 108.0 - 0.01);
                assert!(hero[i].bottom() <= 108.0 + hero_h + 0.01);
                for j in (i + 1)..SettingsSectionId::COUNT {
                    let overlap_x = hero[i].x < hero[j].right() - 0.5 && hero[j].x < hero[i].right() - 0.5;
                    let overlap_y = hero[i].y < hero[j].bottom() - 0.5 && hero[j].y < hero[i].bottom() - 0.5;
                    assert!(!(overlap_x && overlap_y), "hero cards {i} and {j} overlap at w={win_w}");
                }
            }

            let (bar, btn, pills, compact) = SettingsNavState::compute_dock_layout(content_area);
            assert_eq!(compact, bar.w < DOCK_COMPACT_PILLS_BREAKPOINT_W);
            assert!(bar.x >= content_area.x - 0.01);
            assert!(bar.right() <= content_area.right() + 0.01);
            assert!((bar.y - DOCK_BAR_Y).abs() < 0.01);
            assert!((bar.h - DOCK_BAR_H).abs() < 0.01);
            assert!(btn.h >= 28.0 && btn.x >= bar.x && btn.right() < pills[0].x);
            for i in 0..SettingsSectionId::COUNT {
                assert!(pills[i].h >= 28.0, "pill {i} height < 28px at w={win_w}");
                assert!(pills[i].w >= 10.0, "pill {i} collapsed at w={win_w}");
                assert!(pills[i].right() <= bar.right() - 4.9, "pill {i} overflowed bar at w={win_w}");
                if i + 1 < SettingsSectionId::COUNT {
                    assert!(
                        pills[i].right() <= pills[i + 1].x + 0.01,
                        "pill {i} overlaps pill {} at w={win_w}",
                        i + 1
                    );
                }
            }
        }
    }

    #[test]
    fn scroll_dock_preserves_exact_section1_screen_y_with_zero_jump() {
        let mut nav = seeded_nav(RectF::new(264.0, 0.0, 1016.0, 820.0));
        let mut scroll_y = 60.0f32;
        let mut scroll_target_y = 110.0f32;
        let removed_h = nav.hero_height + HERO_BOTTOM_GAP;
        let sec1_before = SETTINGS_CONTENT_START_Y - scroll_y
            + DOCKED_CONTENT_TOP_SPACER
            + removed_h
            + nav.content_settle_spring.value;

        assert!(nav.dock_from_scroll(&mut scroll_y, &mut scroll_target_y, false));
        assert_eq!(nav.mode, SettingsDockMode::Docked);
        assert!(nav.flight.is_some());

        let sec1_after = SETTINGS_CONTENT_START_Y - scroll_y
            + DOCKED_CONTENT_TOP_SPACER
            + nav.content_settle_spring.value;
        assert!(
            (sec1_after - sec1_before).abs() < 0.01,
            "Section 1 jumped from {sec1_before} to {sec1_after}"
        );

        // Step until settled
        for _ in 0..120 {
            nav.step(0.016, false, scroll_y, scroll_target_y, 0.0, 3500.0);
        }
        assert!(!nav.is_animating());
        assert!(nav.flight.is_none());
        assert!((nav.dock_alpha_spring.value - 1.0).abs() < 0.001);
        assert!(nav.content_settle_spring.value.abs() < 0.05);
        assert!((nav.top_guard_bottom() - TOP_GUARD_DOCKED_H).abs() < 0.01);
    }

    #[test]
    fn bento_card_click_docks_and_jumps_with_scroll_spy_suppression() {
        let mut nav = seeded_nav(RectF::new(264.0, 0.0, 1016.0, 820.0));
        let mut scroll_y = 0.0f32;
        let mut scroll_target_y = 0.0f32;
        let mut scroll_vel_y = 0.0f32;

        nav.jump_to_section(
            SettingsSectionId::Lyrics,
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            false,
        );
        assert_eq!(nav.mode, SettingsDockMode::Docked);
        assert_eq!(nav.active_section, SettingsSectionId::Lyrics);
        assert!(nav.suppress_spy_until_scroll_settled);
        assert!((scroll_target_y - 2310.0).abs() < 0.01);
        assert!(nav.flight.is_some());

        // While scrolling toward Lyrics, scroll-spy must NOT clobber active_section back to Sources
        scroll_y = 400.0;
        nav.step(0.016, false, scroll_y, scroll_target_y, 1200.0, 3500.0);
        assert_eq!(nav.active_section, SettingsSectionId::Lyrics);
        assert!(nav.suppress_spy_until_scroll_settled);

        // Once settled at Lyrics, suppression clears cleanly
        scroll_y = scroll_target_y;
        nav.step(0.016, false, scroll_y, scroll_target_y, 0.0, 3500.0);
        assert!(!nav.suppress_spy_until_scroll_settled);
        assert_eq!(nav.active_section, SettingsSectionId::Lyrics);

        // Subsequent manual scroll updates active_section via scroll-spy
        scroll_y = 900.0;
        scroll_target_y = 900.0;
        nav.step(0.016, false, scroll_y, scroll_target_y, -200.0, 3500.0);
        assert_eq!(nav.active_section, SettingsSectionId::Appearance);
    }

    #[test]
    fn mid_flight_reversal_preserves_exact_live_card_positions() {
        let mut nav = seeded_nav(RectF::new(264.0, 0.0, 1016.0, 820.0));
        let mut scroll_y = 0.0f32;
        let mut scroll_target_y = 0.0f32;
        let mut scroll_vel_y = 0.0f32;

        nav.jump_to_section(
            SettingsSectionId::Audio,
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            false,
        );
        // Advance 6 frames into Overview -> Docked flight
        for _ in 0..6 {
            nav.step(0.016, false, scroll_y, scroll_target_y, 0.0, 3500.0);
        }
        assert!(nav.flight.is_some());
        let (prev_targets, prev_rad) = nav.flight_target_rects_and_radius();
        let before_rev = nav.sample_flight_rects(prev_targets, prev_rad);

        // Reverse mid-flight back to Overview
        assert!(nav.expand_overview(&mut scroll_y, &mut scroll_target_y, &mut scroll_vel_y, false));
        assert_eq!(nav.mode, SettingsDockMode::Overview);
        let fl = nav.flight.as_ref().expect("reverse flight active");
        assert_eq!(fl.to_mode, SettingsDockMode::Overview);
        let after_rev = nav.sample_flight_rects(&nav.hero_rects, HERO_CARD_RADIUS);

        for i in 0..SettingsSectionId::COUNT {
            assert!((after_rev[i].0.x - before_rev[i].0.x).abs() < 0.01);
            assert!((after_rev[i].0.y - before_rev[i].0.y).abs() < 0.01);
            assert!((after_rev[i].0.w - before_rev[i].0.w).abs() < 0.01);
            assert!((after_rev[i].0.h - before_rev[i].0.h).abs() < 0.01);
            assert!((after_rev[i].1 - before_rev[i].1).abs() < 0.01);
        }

        // Complete bloom flight back to Overview
        for _ in 0..120 {
            nav.step(0.016, false, scroll_y, scroll_target_y, 0.0, 3500.0);
        }
        assert!(!nav.is_animating());
        assert!(!nav.is_dock_bar_visible());
    }

    #[test]
    fn upward_wheel_at_top_respects_cooldown_and_threshold() {
        let mut nav = seeded_nav(RectF::new(264.0, 0.0, 1016.0, 820.0));
        let mut scroll_y = 60.0f32;
        let mut scroll_target_y = 60.0f32;
        let mut scroll_vel_y = 0.0f32;
        assert!(nav.dock_from_scroll(&mut scroll_y, &mut scroll_target_y, false));
        scroll_y = 0.0;
        scroll_target_y = 0.0;

        // Before 0.42s cooldown expires, upward wheel must NOT bloom or accumulate
        nav.step(0.08, false, 0.0, 0.0, 0.0, 3500.0);
        assert!(!nav.on_upward_wheel_at_top(84.0, &mut scroll_y, &mut scroll_target_y, &mut scroll_vel_y, false));
        assert_eq!(nav.mode, SettingsDockMode::Docked);
        assert!(nav.up_wheel_accum.abs() < 0.01);

        // Advance past 0.42s cooldown
        for _ in 0..6 {
            nav.step(0.08, false, 0.0, 0.0, 0.0, 3500.0);
        }
        assert!(nav.docked_elapsed_sec >= WHEEL_BLOOM_COOLDOWN_SEC);

        // Small upward wheel below 45px accumulates without blooming yet
        assert!(!nav.on_upward_wheel_at_top(25.0, &mut scroll_y, &mut scroll_target_y, &mut scroll_vel_y, false));
        assert_eq!(nav.mode, SettingsDockMode::Docked);
        assert!((nav.up_wheel_accum - 25.0).abs() < 0.01);

        // Second upward wheel pushes total >= 45px -> blooms back to Overview!
        assert!(nav.on_upward_wheel_at_top(25.0, &mut scroll_y, &mut scroll_target_y, &mut scroll_vel_y, false));
        assert_eq!(nav.mode, SettingsDockMode::Overview);
        assert!(nav.flight.is_some());
    }

    #[test]
    fn reduce_motion_skips_flight_and_snaps_springs_immediately() {
        let mut nav = seeded_nav(RectF::new(264.0, 0.0, 1016.0, 820.0));
        let mut scroll_y = 0.0f32;
        let mut scroll_target_y = 0.0f32;
        let mut scroll_vel_y = 0.0f32;

        nav.jump_to_section(
            SettingsSectionId::Performance,
            &mut scroll_y,
            &mut scroll_target_y,
            &mut scroll_vel_y,
            true,
        );
        assert_eq!(nav.mode, SettingsDockMode::Docked);
        assert!(nav.flight.is_none());
        assert!(!nav.is_animating());
        assert!((nav.dock_alpha_spring.value - 1.0).abs() < 1e-4);
        assert!((scroll_y - 1610.0).abs() < 0.01);
        assert!((scroll_target_y - 1610.0).abs() < 0.01);

        assert!(nav.expand_overview(&mut scroll_y, &mut scroll_target_y, &mut scroll_vel_y, true));
        assert_eq!(nav.mode, SettingsDockMode::Overview);
        assert!(nav.flight.is_none());
        assert!(!nav.is_animating());
        assert!(nav.dock_alpha_spring.value.abs() < 1e-4);
        assert!(scroll_y.abs() < 1e-4);
    }
}
