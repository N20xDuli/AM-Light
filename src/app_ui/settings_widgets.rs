use super::*;

/// Compile-time unique animation key for every iOS toggle switch in Settings.
/// Using a typed enum instead of raw integer literals makes cross-row `toggle_slide_anims`
/// key collisions (which cause switches to oscillate and pin the render loop at 100% FPS)
/// impossible by construction.
#[repr(u64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::app_ui) enum SettingsToggleId {
    AudioSoundCheck = 101,
    AudioCrossfade = 102,
    AudioSmtcPublish = 103,
    AudioAmExclusive = 104,
    AudioAmExclusiveResample = 105,
    AudioGlobalHotkeys = 106,
    AudioLocalBitPerfect = 107,

    AppearanceReduceMotion = 203,
    AppearanceCustomBgGradient = 204,
    PlaybackProxy = 205,
    AppearanceLiquidGlassShadow = 206,
    AppearanceSidebarButtonsRecessed = 207,
    AppearanceSidebarFooterShowUserProfile = 211,
    AppearanceSidebarFooterCapsuleButton = 212,
    AppearancePlayerBarShowProgressTime = 213,
    AppearancePlayerBarVolumeExpanded = 214,
    AppearanceSearchBarGlass = 208,
    AppearanceSearchBarRecessed = 209,
    AppearanceLiquidGlassButtonHover = 210,


    PerfPageCache = 301,
    UpdateProxy = 703,
    PerfAggressiveMemTrim = 302,

    LyricsLimitUnfocusedFps = 401,
    LyricsImmersive = 402,
    LyricsFreeBlur = 403,
    LyricsLatinByWord = 404,
    LyricsAutoEmphasis = 405,
    LyricsFrontierWave = 406,
    LyricsEndHoldGlow = 407,
    LyricsBlurDownsample = 408,
    LyricsCjkShear = 409,
    LyricsLatinFloat = 410,
    LyricsHideTradTrans = 411,
    LyricsItalic = 412,
    LyricsDesktopOverlay = 413,
    LyricsDesktopLocked = 414,
    LyricsDesktopAboveTaskbar = 415,
    LyricsDesktopFloat = 416,
    LyricsDesktopGlow = 417,
    LyricsDesktopMultiVocal = 418,
    LyricsDesktopTranslation = 419,
    LyricsDesktopOutline = 420,
    LyricsAudioQualityBadge = 421,
    LyricsHiResIconGold = 422,
    LyricsQualityShowIcon = 423,
    LyricsQualityShowBorder = 424,
    LyricsAntialiasingEnabled = 425,

    VisualLiveEqIcon = 501,
    VisualMotionArtwork = 502,

    SpatialHrtf = 601,

    UpdaterAutoCheck = 701,
    UpdaterAutoDownload = 702,

    BackendNetEaseScrobble = 801,
    BackendBiliPreferDolby = 802,
    BackendBiliSyncHistory = 803,
    BackendBiliVideoHwAccel = 804,

    CompanionGateway = 901,
}

/// Where a row stands in its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum RowKind {
    First,
    Next,
    /// Only applies through the row above it: one step in, smaller, in the secondary colour.
    Dependent,
}

pub(in crate::app_ui) const SETTINGS_ROW_H: f32 = 50.0;
/// Row with a line of explanation under its label.
pub(in crate::app_ui) const SETTINGS_NOTE_ROW_H: f32 = 58.0;
pub(in crate::app_ui) const SETTINGS_DEPENDENT_ROW_H: f32 = 44.0;
const DEPENDENT_INDENT: f32 = 24.0;

#[cfg(test)]
thread_local! {
    pub(in crate::app_ui) static DRAWN_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl AppUi {
    /// Header (if any) and background of a settings card. Returns the top of its first row.
    pub(in crate::app_ui) fn draw_settings_card(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        header: &str,
        h: f32,
    ) -> f32 {
        let top = if header.is_empty() {
            y
        } else {
            Self::draw_ipad_section_header(r, cx, y, cw, header)
        };
        Self::draw_ipad_card_box(r, RectF::new(cx, top, cw, h), h <= SETTINGS_ROW_H);
        top
    }

    /// Divider and label shared by every settings row. Returns the left edge of the label.
    pub(in crate::app_ui) fn draw_settings_row(
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
    ) -> f32 {
        Self::draw_settings_row_text(r, row, kind, title, "", row.right() - 18.0)
    }

    /// As `draw_settings_row`, with a line of explanation and the right edge of both texts.
    pub(in crate::app_ui) fn draw_settings_row_text(
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        note: &str,
        right: f32,
    ) -> f32 {
        #[cfg(test)]
        DRAWN_ROWS.with(|n| n.set(n.get() + 1));
        let dependent = kind == RowKind::Dependent;
        let indent = if dependent { DEPENDENT_INDENT } else { 0.0 };
        if kind != RowKind::First {
            Self::draw_ipad_divider(r, row.x + indent, row.w - indent, row.y);
        }
        let x = row.x + 18.0 + indent;
        let w = (right - x).max(60.0);
        let (title_r, note_r) = if note.is_empty() {
            (RectF::new(x, row.y, w, row.h), RectF::default())
        } else {
            let top = row.center_y() - 20.0;
            (RectF::new(x, top, w, 20.0), RectF::new(x, top + 21.0, w, 18.0))
        };
        let (title, note) = (i18n::ui_label(title), i18n::ui_label(note));
        let size = if dependent { 13.0 } else { 14.5 };
        let title_size = Self::fitting_size(r, &title, size, 400, w, 11.5);
        let note_size = Self::fitting_size(r, &note, 11.6, 400, w, 10.0);
        r.draw_text(
            &title,
            title_r,
            title_size,
            400,
            if dependent {
                Theme::text_secondary()
            } else {
                Theme::text_primary()
            },
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &note,
            note_r,
            note_size,
            400,
            Self::settings_note_color(),
            TextAlign::Left,
            true,
            false,
        );
        x
    }

    /// The font size at which `text` fits into `max_w`, not below `min`.
    pub(in crate::app_ui) fn fitting_size(
        r: &mut D2DRenderer,
        text: &str,
        size: f32,
        weight: u16,
        max_w: f32,
        min: f32,
    ) -> f32 {
        let w = r.measure_single_line_text_width(text, size, weight);
        if w <= max_w {
            size
        } else {
            (size * max_w / w * 10.0).floor().max(min * 10.0) / 10.0
        }
    }

    /// Explanations and states inside the cards.
    pub(in crate::app_ui) fn settings_note_color() -> Color {
        if Theme::is_light() {
            Theme::text_secondary()
        } else {
            Color::rgba(255, 255, 255, 0.50)
        }
    }

    pub(in crate::app_ui) fn settings_row_label_right(r: &mut D2DRenderer, x: f32, kind: RowKind, title: &str) -> f32 {
        let size = if kind == RowKind::Dependent { 13.0 } else { 14.5 };
        x + r.measure_single_line_text_width(&i18n::ui_label(title), size, 400)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_settings_toggle_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        toggle_id: SettingsToggleId,
        title: &str,
        note: &str,
        is_on: bool,
        action: UiAction,
    ) {
        if kind != RowKind::Dependent {
            Self::draw_settings_row(r, row, kind, "");
            self.draw_ipad_toggle_row(r, row, toggle_id, title, note, is_on, action);
            return;
        }
        let hov = self.mouse_pos.1 >= self.settings_top_guard_y()
            && row.contains(self.mouse_pos.0, self.mouse_pos.1);
        if hov {
            r.fill_rounded_rect(row.inset(4.0, 4.0), 12.0, Theme::row_hover());
        }
        Self::draw_settings_row_text(r, row, kind, title, note, row.right() - 74.0);
        self.draw_ipad_switch(r, row, toggle_id, is_on, hov);
        self.hit_regions.push(HitRegion { rect: row, action });
    }

    /// Row that opens a second-level page, with its current state in grey.
    pub(in crate::app_ui) fn draw_settings_entry_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        page: settings_nav::SettingsDetailPage,
        state: &str,
    ) {
        Self::draw_settings_row(r, row, kind, "");
        self.draw_ipad_value_row(
            r,
            row,
            &page.title_text(),
            &i18n::ui_label(state),
            Some(SfIcon::ChevronRight),
            Some(UiAction::OpenSettingsDetail(page)),
        );
    }

    /// Label with a right-aligned segmented control of at most `want_w`.
    pub(in crate::app_ui) fn draw_settings_segmented_row<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        want_w: f32,
        items: [(&str, bool, UiAction); N],
    ) {
        let x = Self::draw_settings_row(r, row, kind, title);
        let left = Self::settings_row_label_right(r, x, kind, title) + 16.0;
        let right = row.right() - 18.0;
        let w = want_w.min(right - left).max(N as f32 * 34.0);
        let widest = items
            .iter()
            .map(|(label, ..)| r.measure_single_line_text_width(&i18n::ui_label(label), 12.0, 600))
            .fold(1.0f32, f32::max);
        let room = (w - 6.0) / N as f32 - 10.0;
        let size = (12.0 * room / widest).clamp(9.5, 12.0);
        self.draw_ipad_segmented(
            r,
            RectF::new(right - w, row.center_y() - 16.0, w, 32.0),
            items,
            size,
            false,
        );
    }

    /// Label, slider and value on one line, the value between step buttons if there are any.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_settings_slider_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        value: &str,
        norm: f32,
        dragging: bool,
        steps: Option<(UiAction, UiAction)>,
        action: fn(RectF) -> UiAction,
    ) {
        let mut right = row.right() - 18.0;
        let val_w_est = if steps.is_some() { 106.0 } else { 54.0 };
        let slider_right = right - val_w_est;
        let left = (row.x + row.w * 0.42).min(slider_right - 94.0);
        Self::draw_settings_row_text(r, row, kind, title, "", left - 12.0);
        if let Some((down, up)) = steps {
            let mid = row.center_y();
            let inc = RectF::new(right - 26.0, mid - 12.0, 26.0, 24.0);
            let val = RectF::new(inc.x - 52.0, row.y, 50.0, row.h);
            let dec = RectF::new(val.x - 28.0, mid - 12.0, 26.0, 24.0);
            self.draw_ipad_pill_btn(r, dec, "-", None, false, Some(down));
            self.draw_ipad_pill_btn(r, inc, "+", None, false, Some(up));
            r.draw_mono_text(value, val, 12.6, 500, Theme::text_secondary(), TextAlign::Center, true);
            right = dec.x;
        } else {
            let val = RectF::new(right - 54.0, row.y, 54.0, row.h);
            r.draw_mono_text(value, val, 12.6, 500, Theme::text_secondary(), TextAlign::Right, true);
            right = val.x;
        }
        let bar = RectF::new(left, row.center_y() - 2.0, right - 14.0 - left, 4.0);
        let hit = RectF::new(bar.x - 8.0, row.y + 6.0, bar.w + 16.0, row.h - 12.0);
        self.draw_ipad_slider(r, bar, hit, norm, dragging, action(bar));
    }

    /// Row whose controls are text buttons at its right end, given in reading order.
    pub(in crate::app_ui) fn draw_settings_button_row<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        note: &str,
        buttons: [(&str, Option<UiAction>); N],
    ) {
        let mut right = row.right() - 18.0;
        for (label, action) in buttons.into_iter().rev() {
            let w = Self::settings_button_width(r, label);
            let rect = RectF::new(right - w, row.center_y() - 14.0, w, 28.0);
            let destructive = matches!(action, Some(UiAction::AskBefore(_)));
            self.draw_ipad_pill_btn(r, rect, label, None, destructive, action);
            right = rect.x - 8.0;
        }
        Self::draw_settings_row_text(r, row, kind, title, note, right - 6.0);
    }

    pub(in crate::app_ui) fn settings_button_width(r: &mut D2DRenderer, label: &str) -> f32 {
        (r.measure_single_line_text_width(&i18n::ui_label(label), 12.0, 600).ceil() + 26.0)
            .max(54.0)
    }

    // ========================================================================
    // Settings Page (Authentic Dark iPadOS 26 Inset-Grouped UI + Live Liquid Glass Chrome)
    // ========================================================================
    pub(in crate::app_ui) fn draw_ipad_section_header(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        title: &str,
    ) -> f32 {
        let tr = RectF::new(cx + 18.0, y, cw - 36.0, 20.0);
        let is_light = Theme::is_light();
        if !is_light {
            r.draw_text(
                &i18n::ui_label(title),
                RectF::new(tr.x, tr.y + 1.0, tr.w, tr.h),
                12.5,
                600,
                Color::rgba(0, 0, 0, 0.42),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.draw_text(
            &i18n::ui_label(title),
            tr,
            12.5,
            600,
            if is_light {
                Theme::text_secondary()
            } else {
                Color::rgba(255, 255, 255, 0.72)
            },
            TextAlign::Left,
            true,
            false,
        );
        y + 27.0
    }

    /// Height for `draw_ipad_section_footer` that holds the whole text.
    pub(in crate::app_ui) fn settings_footer_height(r: &mut D2DRenderer, text: &str, cw: f32) -> f32 {
        let w = r.measure_single_line_text_width(&i18n::ui_label(text), 11.8, 400);
        // Lines break at words, so they do not fill the width.
        if w <= cw - 36.0 {
            20.0
        } else {
            4.0 + 16.0 * (w * 1.08 / (cw - 36.0)).ceil()
        }
    }

    pub(in crate::app_ui) fn draw_ipad_section_footer(
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        text: &str,
        box_h: f32,
    ) -> f32 {
        let tr = RectF::new(cx + 18.0, y + 6.0, cw - 36.0, box_h);
        let is_light = Theme::is_light();
        if !is_light {
            r.draw_text(
                &i18n::ui_label(text),
                RectF::new(tr.x, tr.y + 1.0, tr.w, tr.h),
                11.8,
                400,
                Color::rgba(0, 0, 0, 0.38),
                TextAlign::Left,
                false,
                true,
            );
        }
        r.draw_text(
            &i18n::ui_label(text),
            tr,
            11.8,
            400,
            if is_light {
                Theme::text_muted()
            } else {
                Color::rgba(255, 255, 255, 0.64)
            },
            TextAlign::Left,
            false,
            true,
        );
        y + 6.0 + box_h + 14.0
    }

    pub(in crate::app_ui) fn draw_ipad_card_box(r: &mut D2DRenderer, rect: RectF, single_row: bool) {
        let rad = if single_row { 18.0 } else { 16.0 };
        if Theme::is_light() && r.surface_style() != UiSurfaceStyle::FrostedGlass {
            r.draw_light_ambient_shadow(rect, rad, 0.0, 0.0, 0.72);
        }
        r.fill_rounded_rect(rect, rad, Theme::card_surface());
        r.stroke_rounded_rect_inset(rect, rad, Theme::card_border(), 1.0);
    }

    pub(in crate::app_ui) fn draw_ipad_divider(r: &mut D2DRenderer, cx: f32, cw: f32, div_y: f32) {
        r.draw_line(
            cx + 18.0,
            div_y,
            // The stroke has a round cap: stop before the 1 px card border so it does not poke out.
            cx + cw - 1.5,
            div_y,
            Theme::ink(0.085),
            1.0,
        );
    }

    #[inline]
    pub(in crate::app_ui) fn settings_top_guard_y(&self) -> f32 {
        if self.settings_window_view {
            if self.settings_nav.active_detail == Some(settings_nav::SettingsDetailPage::Plugins) {
                94.0
            } else {
                64.0
            }
        } else if self.route == PageRoute::Settings {
            self.settings_nav.top_guard_bottom()
        } else {
            TOP_BAR_GUARD_H
        }
    }

    pub(in crate::app_ui) fn draw_ipad_pill_btn(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        label: &str,
        accent_opt: Option<Color>,
        destructive: bool,
        action: Option<UiAction>,
    ) {
        let hov = action.is_some()
            && self.mouse_pos.1 >= self.settings_top_guard_y()
            && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        let pill_key = fnv1a_hover_key("ipad_pill", label)
            ^ (((rect.x.round() as i32 as u64) & 0xFFFF) << 16)
            ^ (((rect.y + self.scroll_y).round() as i32 as u64) & 0xFFFF);
        let hov_t = self.eval_hover_alpha(pill_key, hov);
        let pressed = hov && self.mouse_down;
        let (bg, fg, weight) = if let Some(acc) = accent_opt {
            let a = if pressed {
                0.76
            } else {
                0.86 + 0.12 * hov_t
            };
            // WCAG 2.1 AA luminance-aware foreground (>= 4.5:1 on bright accents like Teal #14B8A6 / Green #1ED760)
            let fg_col = if acc.relative_luminance() > 0.34 {
                Theme::HERO_PLAY_FG
            } else {
                Color::rgb(255, 255, 255)
            };
            (acc.with_alpha(a), fg_col, 600)
        } else if destructive {
            let a = if pressed {
                0.26
            } else {
                0.12 + 0.08 * hov_t
            };
            if Theme::is_light() {
                (Color::rgba(255, 59, 48, a), Color::rgb(215, 0, 21), 500)
            } else {
                (Color::rgba(255, 69, 58, a + 0.01), Color::rgb(255, 92, 82), 500)
            }
        } else {
            let bg_col = if Theme::is_light() {
                if pressed {
                    Color::rgba(118, 118, 128, 0.24)
                } else {
                    Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t)
                }
            } else {
                let a = if pressed {
                    0.20
                } else {
                    0.09 + 0.06 * hov_t
                };
                Color::rgba(255, 255, 255, a)
            };
            (
                bg_col,
                if action.is_some() {
                    Theme::text_primary()
                } else {
                    Theme::text_muted()
                },
                if hov_t > 0.5 { 600 } else { 500 },
            )
        };
        // Fast borderless native pill inside Settings (zero scroll-key `glass_anim_states` thrash
        // and zero spurious Light Mode dark outlines).
        let pill_r = if self.settings_window_view {
            rect.h.min(24.0) * 0.5
        } else {
            8.5
        };
        r.fill_rounded_rect(rect, pill_r, bg);
        let label = i18n::ui_label(label);
        let size = Self::fitting_size(r, &label, 12.0, 600, rect.w - 10.0, 9.5);
        r.draw_text(
            &label,
            rect.inset(4.0, 0.0),
            size,
            weight,
            fg,
            TextAlign::Center,
            true,
            false,
        );
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_segmented<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        items: [(&str, bool, UiAction); N],
        font_size: f32,
        mono: bool,
    ) {
        let with_icons = items.map(|(lbl, sel, act)| (None, lbl, sel, act));
        self.draw_ipad_segmented_icons(r, rect, with_icons, font_size, mono);
    }

    /// Unified Reference Image 1 full-capsule pill segmented control with sliding active thumb,
    /// zero vertical dividers, smooth hover tint, and optional per-segment `SfIcon` glyphs.
    pub(in crate::app_ui) fn draw_ipad_segmented_icons<const N: usize>(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        items: [(Option<SfIcon>, &str, bool, UiAction); N],
        font_size: f32,
        mono: bool,
    ) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let is_light = Theme::is_light();
        // Guarantee comfortable 34..38 DIP capsule hit height (Apple HIG segmented control touch/click target)
        let norm_h = rect.h.max(34.0);
        let rect = RectF::new(rect.x, rect.center_y() - norm_h * 0.5, rect.w, norm_h);
        let outer_rad = rect.h * 0.5;
        let track_fill = if is_light {
            Color::rgba(238, 242, 247, 0.92)
        } else {
            Color::rgba(255, 255, 255, 0.08)
        };
        r.fill_rounded_rect(rect, outer_rad, track_fill);
        if !is_light {
            r.stroke_rounded_rect_inset(rect, outer_rad, Color::rgba(255, 255, 255, 0.12), 1.0);
        }

        if N == 0 {
            return;
        }

        let pad = 3.0f32;
        let seg_w = ((rect.w - pad * 2.0) / (N as f32)).max(12.0);
        let seg_h = (rect.h - pad * 2.0).max(16.0);
        let font_size = items.iter().fold(font_size, |size, (_, lbl, ..)| {
            Self::fitting_size(r, &i18n::ui_label(lbl), size, 600, seg_w - 6.0, 8.8)
        });
        let pill_rad = seg_h * 0.5;

        let mut sel_idx: Option<usize> = None;
        let mut ctrl_hasher = DefaultHasher::new();
        N.hash(&mut ctrl_hasher);
        std::mem::discriminant(&items[0].3).hash(&mut ctrl_hasher);
        for (i, &(ic, lbl, sel, _)) in items.iter().enumerate() {
            lbl.hash(&mut ctrl_hasher);
            ic.is_some().hash(&mut ctrl_hasher);
            if sel {
                sel_idx = Some(i);
            }
        }
        let seg_ctrl_key = ctrl_hasher.finish();

        // Pass 1: Evaluate hover state & paint soft pill hover tint on inactive segments
        let mut hov_alphas = [0.0f32; N];
        let top_guard = self.settings_top_guard_y();
        for i in 0..N {
            let sr = RectF::new(
                rect.x + pad + (i as f32) * seg_w,
                rect.y + pad,
                seg_w,
                seg_h,
            );
            let sel = sel_idx == Some(i);
            let hov = self.mouse_pos.1 >= top_guard
                && sr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let seg_key = seg_ctrl_key.rotate_left((i as u32) * 5 + 3) ^ ((i as u64) + 1);
            let hov_t = self.eval_hover_alpha(seg_key, !sel && hov);
            hov_alphas[i] = hov_t;
            if !sel && hov_t > 0.005 {
                let hover_fill = if is_light {
                    Color::rgba(15, 23, 42, 0.055 * hov_t)
                } else {
                    Color::rgba(255, 255, 255, 0.065 * hov_t)
                };
                r.fill_rounded_rect(sr, pill_rad, hover_fill);
            }
        }

        // Pass 2: Sliding full-capsule active thumb (exponential spring, instant under reduce_motion)
        if let Some(idx) = sel_idx {
            let target = idx as f32;
            let entry = self.seg_slide_anims.entry(seg_ctrl_key).or_insert(target);
            let anim_pos = if self.settings.reduce_motion {
                *entry = target;
                target
            } else if (*entry - target).abs() < 0.004 {
                *entry = target;
                target
            } else {
                let k = (1.0 - (-22.0 * self.frame_dt).exp()).clamp(0.08, 1.0);
                *entry += (target - *entry) * k;
                if (*entry - target).abs() < 0.004 {
                    *entry = target;
                } else {
                    self.has_settling_toggle = true;
                }
                *entry
            };
            let clamped_pos = anim_pos.clamp(0.0, (N.saturating_sub(1)) as f32);
            let thumb = RectF::new(
                rect.x + pad + clamped_pos * seg_w,
                rect.y + pad,
                seg_w,
                seg_h,
            );
            if is_light {
                if self.surface_style() != UiSurfaceStyle::FrostedGlass {
                    r.fill_rounded_rect(
                        RectF::new(thumb.x, thumb.y + 1.2, thumb.w, thumb.h),
                        pill_rad,
                        Color::rgba(15, 23, 42, 0.055),
                    );
                    r.fill_rounded_rect(
                        RectF::new(thumb.x, thumb.y + 0.5, thumb.w, thumb.h),
                        pill_rad,
                        Color::rgba(15, 23, 42, 0.03),
                    );
                }
                r.fill_rounded_rect(thumb, pill_rad, Color::rgb(255, 255, 255));
            } else {
                r.fill_rounded_rect(thumb, pill_rad, Color::rgba(255, 255, 255, 0.18));
                r.stroke_rounded_rect_inset(thumb, pill_rad, Color::rgba(255, 255, 255, 0.22), 1.0);
            }
        } else {
            self.seg_slide_anims.remove(&seg_ctrl_key);
        }

        // Pass 3: Crisp segment icons + labels + hit regions
        let active_fg = if is_light {
            Color::rgb(15, 23, 42)
        } else {
            Color::rgb(255, 255, 255)
        };
        let inactive_fg = if is_light {
            Color::rgb(82, 96, 116)
        } else {
            Color::rgba(255, 255, 255, 0.68)
        };

        for (i, (icon_opt, lbl, sel, act)) in items.into_iter().enumerate() {
            let lbl_tr = i18n::ui_label(lbl);
            let lbl: &str = &lbl_tr;
            let sr = RectF::new(
                rect.x + pad + (i as f32) * seg_w,
                rect.y + pad,
                seg_w,
                seg_h,
            );
            let hov_t = hov_alphas[i];
            let fg = if sel {
                active_fg
            } else {
                inactive_fg.lerp(active_fg, hov_t)
            };
            let weight = if sel { 600 } else { 500 };

            if let Some(icon) = icon_opt {
                let text_w = r.measure_single_line_text_width(lbl, font_size, weight);
                let icon_sz = (font_size + 1.8).clamp(12.5, 15.0);
                let gap = 5.5f32;
                let cluster_w = icon_sz + gap + text_w;
                if cluster_w + 10.0 <= sr.w {
                    let start_x = sr.center_x() - cluster_w * 0.5;
                    r.draw_icon(
                        icon,
                        RectF::new(start_x, sr.center_y() - icon_sz * 0.5, icon_sz, icon_sz),
                        fg,
                    );
                    let tx = start_x + icon_sz + gap;
                    let tw = (sr.right() - 4.0 - tx).max(12.0);
                    if mono {
                        r.draw_mono_text(
                            lbl,
                            RectF::new(tx, sr.y, tw, sr.h),
                            font_size,
                            weight,
                            fg,
                            TextAlign::Left,
                            true,
                        );
                    } else {
                        r.draw_text(
                            &i18n::ui_label(lbl),
                            RectF::new(tx, sr.y, tw, sr.h),
                            font_size,
                            weight,
                            fg,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                } else if mono {
                    r.draw_mono_text(
                        lbl,
                        sr.inset(3.0, 0.0),
                        font_size,
                        weight,
                        fg,
                        TextAlign::Center,
                        true,
                    );
                } else {
                    r.draw_text(
                        &i18n::ui_label(lbl),
                        sr.inset(2.0, 0.0),
                        font_size,
                        weight,
                        fg,
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
            } else if mono {
                r.draw_mono_text(
                    lbl,
                    sr.inset(3.0, 0.0),
                    font_size,
                    weight,
                    fg,
                    TextAlign::Center,
                    true,
                );
            } else {
                r.draw_text(
                    &i18n::ui_label(lbl),
                    sr.inset(2.0, 0.0),
                    font_size,
                    weight,
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            }

            self.hit_regions.push(HitRegion {
                rect: sr,
                action: act,
            });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_slider(
        &mut self,
        r: &mut D2DRenderer,
        bar: RectF,
        hit: RectF,
        norm: f32,
        is_dragging: bool,
        action: UiAction,
    ) {
        self.draw_ipad_slider_tinted(
            r,
            bar,
            hit,
            norm,
            is_dragging,
            Color::rgb(10, 132, 255),
            action,
        );
    }

    pub(in crate::app_ui) fn draw_ipad_slider_tinted(
        &mut self,
        r: &mut D2DRenderer,
        bar: RectF,
        hit: RectF,
        norm: f32,
        is_dragging: bool,
        fill_color: Color,
        action: UiAction,
    ) {
        let n = norm.clamp(0.0, 1.0);
        let hov = is_dragging
            || (self.mouse_pos.1 >= self.settings_top_guard_y()
                && hit.contains(self.mouse_pos.0, self.mouse_pos.1));
        let sld_key = fnv1a_hover_key("ipad_sld", "knob")
            ^ (((bar.x.round() as i32 as u64) & 0xFFFF) << 16)
            ^ (((bar.y + self.scroll_y).round() as i32 as u64) & 0xFFFF);
        let hov_t = self.eval_hover_alpha(sld_key, hov);
        let is_light = Theme::is_light();
        r.fill_rounded_rect(
            bar,
            bar.h * 0.5,
            if is_light {
                Color::rgba(118, 118, 128, 0.20)
            } else {
                Color::rgba(255, 255, 255, 0.16)
            },
        );
        if n > 0.004 {
            r.fill_rounded_rect(
                RectF::new(bar.x, bar.y, (bar.w * n).max(bar.h), bar.h),
                bar.h * 0.5,
                fill_color,
            );
        }
        let cx = bar.x + bar.w * n;
        let cy = bar.center_y();
        let rad = 8.0 + 1.2 * hov_t;
        if r.surface_style() != UiSurfaceStyle::FrostedGlass {
            r.fill_circle(
                cx,
                cy + 1.2,
                rad + 0.8,
                Color::rgba(0, 0, 0, if is_light { 0.08 } else { 0.34 }),
            );
        }
        r.fill_circle(cx, cy, rad, Color::rgb(255, 255, 255));
        self.hit_regions.push(HitRegion { rect: hit, action });
    }


    pub(in crate::app_ui) fn draw_ipad_toggle_row(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        toggle_id: SettingsToggleId,
        title: &str,
        subtitle: &str,
        is_on: bool,
        action: UiAction,
    ) {
        let is_light = Theme::is_light();
        let hov = self.mouse_pos.1 >= self.settings_top_guard_y()
            && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        if hov {
            r.fill_rounded_rect(
                rect.inset(4.0, 4.0),
                12.0,
                Theme::row_hover(),
            );
        }

        let text_x = rect.x + 18.0;
        let text_w = (rect.w - 92.0).max(80.0);
        if subtitle.is_empty() {
            r.draw_text(
                &i18n::ui_label(title),
                RectF::new(text_x, rect.y, text_w, rect.h),
                14.5,
                400,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
        } else {
            // A 54 DIP row still holds two subtitle lines once title and subtitle move closer.
            let wrap = rect.h >= 54.0
                && r.measure_single_line_text_width(
                    &i18n::ui_label(subtitle),
                    11.6,
                    400,
                ) > text_w;
            let (title_y, sub_y, sub_h) = if wrap { (2.0, 21.0, 31.0) } else { (7.0, 27.0, 18.0) };
            r.draw_text(
                &i18n::ui_label(title),
                RectF::new(text_x, rect.y + title_y, text_w, 20.0),
                14.2,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                &i18n::ui_label(subtitle),
                RectF::new(text_x, rect.y + sub_y, text_w, sub_h),
                11.6,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.46)
                },
                TextAlign::Left,
                true,
                wrap,
            );
        }

        self.draw_ipad_switch(r, rect, toggle_id, is_on, hov);

        self.hit_regions.push(HitRegion { rect, action });
    }

    fn draw_ipad_switch(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        toggle_id: SettingsToggleId,
        is_on: bool,
        hov: bool,
    ) {
        let anim_key = toggle_id as u64;
        #[cfg(test)]
        assert!(
            self.seen_toggle_ids_this_frame.insert(anim_key),
            "Duplicate SettingsToggleId::{toggle_id:?} (key={anim_key}) drawn twice in one frame! \
             Sharing a toggle anim key causes switches to fight/oscillate and burn CPU."
        );
        let is_light = Theme::is_light();
        // Smooth animated iOS 48x28 green pill switch (`#34C759`), 0 idle CPU once settled!
        let tgt = if is_on { 1.0f32 } else { 0.0f32 };
        let entry = self.toggle_slide_anims.entry(anim_key).or_insert(tgt);
        let pos = if self.settings.reduce_motion {
            *entry = tgt;
            tgt
        } else if (*entry - tgt).abs() < 0.004 {
            *entry = tgt;
            tgt
        } else {
            let k = (1.0 - (-22.0 * self.frame_dt).exp()).clamp(0.08, 1.0);
            *entry += (tgt - *entry) * k;
            if (*entry - tgt).abs() < 0.004 {
                *entry = tgt;
            } else {
                self.has_settling_toggle = true;
            }
            *entry
        };

        let sw = RectF::new(rect.right() - 18.0 - 48.0, rect.center_y() - 14.0, 48.0, 28.0);
        let off_col = if is_light {
            if hov {
                Color::rgba(120, 120, 128, 0.32)
            } else {
                Color::rgba(120, 120, 128, 0.22)
            }
        } else if hov {
            Color::rgba(134, 134, 142, 0.44)
        } else {
            Color::rgba(120, 120, 128, 0.36)
        };
        let on_col = Color::rgb(52, 199, 89);
        let track_col = off_col.lerp(on_col, pos);
        r.fill_rounded_rect(sw, 14.0, track_col);

        let knob_x = sw.x + 14.0 + pos * (sw.w - 28.0);
        let knob_y = sw.center_y();
        if r.surface_style() != UiSurfaceStyle::FrostedGlass {
            r.fill_circle(
                knob_x,
                knob_y + 1.0,
                11.8,
                Color::rgba(0, 0, 0, if is_light { 0.07 } else { 0.24 }),
            );
        }
        r.fill_circle(knob_x, knob_y, 11.5, Color::rgb(255, 255, 255));

    }

    pub(in crate::app_ui) fn draw_ipad_action_link_row(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        title: &str,
        right_detail: &str,
        link_color: Color,
        show_chevron: bool,
        action: Option<UiAction>,
    ) {
        let is_light = Theme::is_light();
        let hov = action.is_some()
            && self.mouse_pos.1 >= self.settings_top_guard_y()
            && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        if hov {
            r.fill_rounded_rect(
                rect.inset(4.0, 4.0),
                12.0,
                Theme::row_hover(),
            );
        }
        let right_pad = if show_chevron { 38.0 } else { 18.0 };
        let title = i18n::ui_label(title);
        let detail_w = if right_detail.is_empty() {
            0.0
        } else {
            let title_w = r.measure_single_line_text_width(&title, 14.5, 400).ceil();
            (rect.w - 36.0 - right_pad - title_w).clamp(80.0, 300.0)
        };
        let detail = i18n::ui_label(right_detail);
        let detail_size = Self::fitting_size(r, &detail, 13.0, 400, detail_w, 11.0);
        r.draw_text(
            &title,
            RectF::new(
                rect.x + 18.0,
                rect.y,
                (rect.w - 36.0 - detail_w - if show_chevron { 18.0 } else { 0.0 }).max(100.0),
                rect.h,
            ),
            14.5,
            400,
            if action.is_some() {
                link_color
            } else {
                Theme::ink(0.42)
            },
            TextAlign::Left,
            true,
            false,
        );
        if !right_detail.is_empty() {
            r.draw_text(
                &detail,
                RectF::new(
                    rect.right() - right_pad - detail_w,
                    rect.y,
                    detail_w,
                    rect.h,
                ),
                detail_size,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.46)
                },
                TextAlign::Right,
                true,
                false,
            );
        }
        if show_chevron {
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(rect.right() - 28.0, rect.center_y() - 6.5, 13.0, 13.0),
                Theme::ink(0.34),
            );
        }
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    pub(in crate::app_ui) fn draw_ipad_value_row(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        title: &str,
        value: &str,
        chevron: Option<SfIcon>,
        action: Option<UiAction>,
    ) {
        let is_light = Theme::is_light();
        let hov = action.is_some()
            && self.mouse_pos.1 >= self.settings_top_guard_y()
            && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        if hov {
            r.fill_rounded_rect(
                rect.inset(4.0, 4.0),
                12.0,
                Theme::row_hover(),
            );
        }
        let has_chev = chevron.is_some();
        let right_edge = rect.right() - if has_chev { 36.0 } else { 18.0 };
        let title = i18n::ui_label(title);
        let room = right_edge - rect.x - 18.0;
        let title_w = if value.is_empty() {
            room
        } else {
            (r.measure_single_line_text_width(&title, 14.5, 400).ceil() + 2.0).min(room * 0.72)
        };
        let title_size = Self::fitting_size(r, &title, 14.5, 400, title_w, 11.5);
        r.draw_text(
            &title,
            RectF::new(rect.x + 18.0, rect.y, title_w, rect.h),
            title_size,
            400,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if !value.is_empty() {
            let val_x = rect.x + 18.0 + title_w + 8.0;
            let val_w = (right_edge - val_x).max(60.0);
            r.draw_text(
                &i18n::ui_label(value),
                RectF::new(val_x, rect.y, val_w, rect.h),
                13.2,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.50)
                },
                TextAlign::Right,
                true,
                false,
            );
        }
        if let Some(ic) = chevron {
            r.draw_icon(
                ic,
                RectF::new(rect.right() - 28.0, rect.center_y() - 6.5, 13.0, 13.0),
                if hov {
                    Theme::ink(0.65)
                } else {
                    Theme::ink(0.34)
                },
            );
        }
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    /// Formats the Settings Row 2 (`音频输出设备`) display value, respecting `follow_system_default_output`.
    pub fn output_device_row_display_value(&self) -> String {
        let sys_default = self.devices.iter().find(|d| d.is_default);
        if self.settings.follow_system_default_output {
            if let Some(d) = sys_default {
                format!("跟随系统默认 ({})", d.name)
            } else {
                "跟随系统默认".to_string()
            }
        } else {
            let pref_id = self.settings.preferred_output_device_id.trim();
            let active_dev = if !pref_id.is_empty() {
                self.devices.iter().find(|d| d.id == pref_id)
            } else {
                None
            }
            .or(sys_default);
            if let Some(d) = active_dev {
                format!(
                    "{} ({:.1}kHz/{}bit)",
                    d.name,
                    d.sample_rate as f32 / 1000.0,
                    d.bit_depth
                )
            } else {
                "系统默认输出设备".to_string()
            }
        }
    }
}
