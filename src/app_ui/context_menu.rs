use super::*;

const DL_LOCKED_HINT: &str = "已锁定（鼠标穿透）";
/// Measures of the menu that switches the source.
/// Width of the column for check marks, in menus that have any.
const MENU_MARK_W: f32 = 20.0;
/// Minus, value and plus of the row for the lyrics offset.
const STEPPER_W: f32 = 128.0;
const FOOTER_MENU_PAD: f32 = 8.0;
const FOOTER_MENU_ROW_H: f32 = 30.0;
const FOOTER_MENU_MIN_ROW_H: f32 = 26.0;
const FOOTER_MENU_TITLE_H: f32 = 24.0;
const FOOTER_MENU_DIVIDER_H: f32 = 9.0;
const FOOTER_MENU_SETTINGS_H: f32 = 44.0;

/// Computes the screen-clamped rectangle and horizontal opening side (`true` = right of parent)
/// for a cascading floating submenu anchored to `anchor_row` inside `parent_rect`.
pub fn compute_cascading_submenu_rect(
    parent_rect: RectF,
    anchor_row: RectF,
    sub_w: f32,
    sub_h: f32,
    win_rect: RectF,
) -> (RectF, bool) {
    const GAP: f32 = 4.0;
    const MARGIN: f32 = 12.0;
    let w = sub_w.min((win_rect.w - MARGIN * 2.0).max(120.0));
    let h = sub_h.min((win_rect.h - MARGIN * 2.0).max(60.0));
    let right_x = parent_rect.right() + GAP;
    let left_x = parent_rect.x - GAP - w;
    let fits_right = right_x + w <= win_rect.right() - MARGIN;
    let fits_left = left_x >= win_rect.x + MARGIN;
    let opened_right = if fits_right {
        true
    } else if fits_left {
        false
    } else {
        (win_rect.right() - parent_rect.right()) >= (parent_rect.x - win_rect.x)
    };
    let min_x = win_rect.x + MARGIN;
    let max_x = (win_rect.right() - w - MARGIN).max(min_x);
    let x = (if opened_right { right_x } else { left_x }).clamp(min_x, max_x);
    let min_y = win_rect.y + MARGIN;
    let max_y = (win_rect.bottom() - h - MARGIN).max(min_y);
    let y = (anchor_row.y - 6.0).clamp(min_y, max_y);
    (RectF::new(x, y, w, h), opened_right)
}

/// Returns `true` when `pt` is inside `anchor_row`, inside `sub_rect`, crossing the horizontal
/// gap between them, or inside the diagonal aim-triangle gliding from `anchor_row` toward
/// `sub_rect`'s top/bottom edges so users can reach any child row without prematurely closing it.
pub fn is_in_submenu_hover_corridor(pt: (f32, f32), anchor_row: RectF, sub_rect: RectF) -> bool {
    if sub_rect.w <= 1.0 || sub_rect.h <= 1.0 || anchor_row.w <= 1.0 {
        return false;
    }
    if sub_rect.contains(pt.0, pt.1) || anchor_row.contains(pt.0, pt.1) {
        return true;
    }
    let opened_right = sub_rect.center_x() >= anchor_row.center_x();
    let pad = 6.0f32;
    let (gap_x0, gap_x1) = if opened_right {
        (anchor_row.right() - 2.0, sub_rect.x + 2.0)
    } else {
        (sub_rect.right() - 2.0, anchor_row.x + 2.0)
    };
    if pt.0 >= gap_x0
        && pt.0 <= gap_x1
        && pt.1 >= anchor_row.y.min(sub_rect.y) - pad
        && pt.1 <= anchor_row.bottom().max(sub_rect.bottom()) + pad
    {
        return true;
    }
    let apex = (
        if opened_right {
            anchor_row.x + anchor_row.w * 0.35
        } else {
            anchor_row.right() - anchor_row.w * 0.35
        },
        anchor_row.center_y(),
    );
    let near_x = if opened_right {
        sub_rect.x
    } else {
        sub_rect.right()
    };
    let b = (near_x, sub_rect.y - pad);
    let c = (near_x, sub_rect.bottom() + pad);
    let sign = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
        (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
    };
    let d1 = sign(pt, apex, b);
    let d2 = sign(pt, b, c);
    let d3 = sign(pt, c, apex);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

enum CascadingSubmenuItem {
    Option {
        label: String,
        action: UiAction,
        selected: bool,
    },
    /// Named by the user or the catalog: never translated.
    Named {
        icon: SfIcon,
        label: String,
        action: UiAction,
    },
    Note(&'static str),
    LyricsOffsetStepper,
    PrefixNote {
        prefix: &'static str,
        value: String,
    },
    IconOption {
        icon: SfIcon,
        label: String,
        action: UiAction,
        selected: bool,
        toggle_state: Option<bool>,
        disabled: bool,
        chevron: Option<bool>,
    },
    Divider,
}

/// Glyph for an output device, judged by the name Windows gives it.
pub(in crate::app_ui) fn output_device_icon(name: &str) -> SfIcon {
    let name = name.to_lowercase();
    let is = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if is(&[
        "headphone", "headset", "earphone", "airpods", "buds", "hands-free", "耳机", "耳機",
        "头戴", "ヘッドホン", "ヘッドセット", "イヤホン", "헤드폰", "헤드셋", "이어폰",
    ]) {
        SfIcon::Headphones
    } else if is(&["hdmi", "display", "monitor", "显示", "顯示", "ディスプレイ", "디스플레이"]) {
        SfIcon::Monitor
    } else {
        SfIcon::Speaker
    }
}

impl AppUi {
    // ========================================================================
    // Floating Popovers (Up Next Queue & Volume/Output Quick Popover) + Banner
    // ========================================================================
    /// The compact popover listing the artists of the current track, anchored to the
    /// player-bar artist link.
    fn draw_more_artist_menu(
        &mut self,
        r: &mut D2DRenderer,
        area: RectF,
        is_closing: bool,
        open_t: f32,
    ) {
        let artists = self.more_popover_artists_only.clone();
        if artists.is_empty() {
            return;
        }
        let row_h = 36.0f32;
        let raw_h = 10.0 + 22.0 + 8.0 + row_h * artists.len() as f32 + 8.0;
        let pop_h = raw_h.min((area.h - 100.0).max(160.0));
        let mut pop_w = 168.0f32;
        for name in &artists {
            let tw = r.measure_single_line_text_width(name, 13.0, 500).ceil();
            pop_w = pop_w.max((16.0 + 36.0 + tw + 16.0).clamp(168.0, 280.0));
        }
        let anchor = if self.more_popover_anchor.w > 4.0 && self.more_popover_anchor.h > 4.0 {
            self.more_popover_anchor
        } else {
            RectF::new(
                area.center_x() - 16.0,
                area.bottom() - Theme::MINI_PLAYER_HEIGHT - Theme::MINI_PLAYER_BOTTOM_MARGIN,
                32.0,
                32.0,
            )
        };
        let min_x = area.x + 24.0;
        let max_x = (area.right() - pop_w - 24.0).max(min_x);
        let pop_x = (anchor.center_x() - pop_w * 0.5).clamp(min_x, max_x);
        let computed_pop = popover_above_bar(area, pop_x, pop_w, pop_h);
        let pop = if is_closing
            && self.more_popover_rect.w > 10.0
            && self.more_popover_rect.h > 10.0
        {
            self.more_popover_rect
        } else {
            self.more_popover_rect = computed_pop;
            computed_pop
        };
        let hit_mark = self.hit_regions.len();
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: pop,
                action: UiAction::SwallowClick,
            });
        }
        let Some((morph_guard, _settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::More,
            !is_closing,
            pop,
            anchor,
            r.menu_radius(22.0),
            open_t,
            is_closing,
            self.menu_turns.more,
            None,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }
        r.draw_text(
            "选择要前往的艺人",
            RectF::new(pop.x + 16.0, pop.y + 10.0, pop.w - 32.0, 20.0),
            12.0,
            600,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let list_rect = RectF::new(
            pop.x + 6.0,
            pop.y + 36.0,
            pop.w - 12.0,
            (pop.h - 44.0).max(20.0),
        );
        let clipped = raw_h > pop_h + 0.5;
        if clipped {
            r.push_clip(list_rect);
        }
        let max_scroll = (raw_h - pop_h).max(0.0);
        self.more_popover_submenu_max_scroll_y = max_scroll;
        let scroll = self.more_popover_submenu_scroll_y.clamp(0.0, max_scroll);
        let mut ry = list_rect.y - scroll;
        for name in &artists {
            let rr = RectF::new(pop.x + 8.0, ry, pop.w - 16.0, row_h - 2.0);
            ry += row_h;
            let hit_r = if clipped {
                let y0 = rr.y.max(list_rect.y);
                let y1 = rr.bottom().min(list_rect.bottom());
                (y1 - y0 > 2.0).then(|| RectF::new(rr.x, y0, rr.w, y1 - y0))
            } else {
                Some(rr)
            };
            let Some(hr) = hit_r else { continue };
            if hr.bottom() <= list_rect.y || hr.y >= list_rect.bottom() {
                continue;
            }
            let hov = hr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("more_art_pick", name), hov);
            if hov_t > 0.005 {
                let fill = if Theme::is_light() {
                    Color::rgba(0, 0, 0, 0.065 * hov_t)
                } else {
                    Color::rgba(255, 255, 255, 0.095 * hov_t)
                };
                r.fill_menu_row(rr, fill);
            }
            r.draw_icon(
                SfIcon::Mic,
                RectF::new(rr.x + 12.0, rr.center_y() - 8.0, 16.0, 16.0),
                Theme::text_primary().with_alpha(0.86),
            );
            r.draw_text(
                name,
                RectF::new(rr.x + 38.0, rr.y, (rr.w - 50.0).max(40.0), rr.h),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: hr,
                action: UiAction::GoToArtistExact(name.clone()),
            });
        }
        if clipped {
            r.pop_clip();
        }
        Self::end_popover_morph_content(r, morph_guard);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    pub(in crate::app_ui) fn draw_more_popover(&mut self, r: &mut D2DRenderer, area: RectF) {
        let is_closing = !self.show_more_popover;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.more_popover_anim_t
        };
        if open_t <= 0.008
            && (self.glass_off() || (is_closing && !self.blossom_menus.more.is_active()))
        {
            return;
        }
        if !self.more_popover_artists_only.is_empty() {
            self.draw_more_artist_menu(r, area, is_closing, open_t);
            return;
        }
        let has_track = !self.smtc.title.trim().is_empty();
        let has_album = !self.smtc.album.trim().is_empty();
        let parsed_artists = if self.smtc.artist.trim().is_empty() {
            Vec::new()
        } else {
            backends::split_artist_names(&self.smtc.artist, Some(&self.smtc.title))
        };
        let np_tr = AgentTrackInput {
            id: self.smtc.adam_id.clone().unwrap_or_default(),
            catalog_id: self.smtc.adam_id.clone(),
            kind: None,
            name: self.smtc.title.clone(),
            artist_name: self.smtc.artist.clone(),
            album_name: self.smtc.album.clone(),
            duration_sec: self.smtc.duration_sec,
            artwork_url: self.smtc.artwork_url.clone(),
            audio_traits: Vec::new(),
        };
        let np_add_to_lib_aid = self.smtc.adam_id.clone().filter(|aid| {
            !aid.is_empty()
                && !self.can_remove_song_from_library(aid)
                && self.settings.playback_backend.is_apple_music()
                && !Self::is_foreign_am_track_id(aid)
        });
        let can_goto = has_track || has_album || !parsed_artists.is_empty();
        let can_like_now = self.can_like_current_netease_or_am_track();
        let can_add_to = has_track
            && (can_like_now || np_add_to_lib_aid.is_some() || !np_tr.id.trim().is_empty());

        self.more_popover_artist_row_rect = RectF::default();
        self.more_popover_devices_row_rect = RectF::default();
        self.more_popover_sleep_row_rect = RectF::default();
        self.more_popover_add_to_row_rect = RectF::default();

        let mut content_w = 224.0f32;
        let mut extra_items: Vec<(SfIcon, String, UiAction, Option<MorePopoverSubmenu>)> =
            Vec::with_capacity(4);
        if can_goto {
            extra_items.push((
                SfIcon::Share,
                "前往".to_string(),
                UiAction::ToggleMorePopoverGotoSubmenu,
                Some(MorePopoverSubmenu::GoTo),
            ));
        }
        if can_add_to {
            extra_items.push((
                SfIcon::PlaylistNote,
                "添加到".to_string(),
                UiAction::ToggleMorePopoverAddToSubmenu,
                Some(MorePopoverSubmenu::AddTo),
            ));
        }
        if has_track {
            if let Some(aid) = self.smtc.adam_id.clone().filter(|s| !s.is_empty()) {
                if self.can_remove_song_from_library(&aid) {
                    extra_items.push((
                        SfIcon::Trash,
                        "从资料库移除".to_string(),
                        UiAction::RemoveSongFromLibrary {
                            id: aid,
                            title: self.smtc.title.clone(),
                        },
                        None,
                    ));
                }
            }
            if self.is_track_downloadable(&np_tr) {
                extra_items.push((
                    SfIcon::DownloadCircle,
                    "下载歌曲".to_string(),
                    UiAction::DownloadTrack(np_tr.clone()),
                    None,
                ));
            }
        }
        let extra_rows = extra_items.len();
        let show_am_exclusive = self.is_am_exclusive_ui_eligible();
        let show_local_bitperfect = !show_am_exclusive && self.is_local_bitperfect_ui_eligible();
        // Only titles may widen the popover past its compact 256; longer status text wraps.
        let text_w = |r: &mut D2DRenderer, zh: &str, size: f32, weight: u16| {
            r.measure_single_line_text_width(&i18n::translate_ui_text(zh), size, weight).ceil() + 1.0
        };
        let exclusive_row = if show_am_exclusive {
            let (s, c) = self.am_exclusive_status_summary();
            Some((
                "WASAPI 独占输出",
                s,
                c,
                self.settings.am_exclusive_enabled,
                UiAction::ToggleAmExclusiveMode,
            ))
        } else if show_local_bitperfect {
            let (s, c) = self.local_bitperfect_status_summary();
            Some((
                "无损直通",
                s,
                c,
                self.settings.local_bitperfect_enabled,
                UiAction::ToggleLocalBitPerfect,
            ))
        } else {
            None
        };
        let mut status_w = 0.0f32;
        if let Some((title, ..)) = exclusive_row.as_ref() {
            content_w = content_w.max(236.0);
            status_w = status_w.max(text_w(r, title, 13.0, 500) + 108.0);
        }
        let dl_show_unlock =
            self.settings.desktop_lyrics_enabled && self.settings.desktop_lyrics_locked;
        let dl_right_reserve = if dl_show_unlock { 132.0 } else { 84.0 };
        status_w = status_w.max(text_w(r, "桌面悬浮歌词", 13.0, 500) + 24.0 + dl_right_reserve);
        if dl_show_unlock {
            let hint_w = text_w(r, DL_LOCKED_HINT, 10.8, 500) + 24.0 + dl_right_reserve;
            status_w = status_w.max(hint_w.min(256.0));
        }
        let pop_w = content_w
            .clamp(224.0, 254.0)
            .max(status_w.min(312.0))
            .min((area.w - 24.0).max(200.0));
        let exclusive_sub_h = match exclusive_row.as_ref() {
            Some((_, sub, ..)) if !sub.is_empty() => {
                r.measure_wrapped_text_height(sub, pop_w - 108.0, 10.8, 500).ceil().max(16.0)
            }
            _ => 0.0,
        };
        let exclusive_sec_h = match exclusive_row {
            Some(_) if exclusive_sub_h > 0.0 => 36.0 + exclusive_sub_h,
            Some(_) => 44.0,
            None => 0.0,
        };
        let dl_sub_h = if dl_show_unlock {
            r.measure_wrapped_text_height(DL_LOCKED_HINT, pop_w - 24.0 - dl_right_reserve, 10.8, 500)
                .ceil()
                .max(16.0)
        } else {
            0.0
        };
        let desktop_lyrics_sec_h = if dl_show_unlock { 36.0 + dl_sub_h } else { 44.0 };
        let sleep_active = self.sleep_timer.is_active();
        let sleep_row_h = if sleep_active { 46.0 } else { 38.0 };
        let sleep_sec_h = sleep_row_h + 10.0;
        let extra_row_h = 38.0;
        let extra_sec_h = if extra_rows > 0 {
            (extra_rows as f32) * extra_row_h + 10.0
        } else {
            0.0
        };
        // The volume row stays here only while the player bar has no room for its own slider.
        let show_volume_row = !self.bar_volume_visible;
        let raw_pop_h = if show_volume_row { 128.0 } else { 62.0 }
            + sleep_sec_h
            + extra_sec_h
            + exclusive_sec_h
            + desktop_lyrics_sec_h;
        // In a very low window the device row is the one to do without.
        let devices_h = if raw_pop_h + 46.0 <= area.h - 100.0 { 46.0 } else { 0.0 };
        let raw_pop_h = raw_pop_h + devices_h;
        let pop_h = raw_pop_h.min((area.h - 100.0).max(160.0));
        let anchor_hint = if self.more_popover_anchor.w > 4.0 && self.more_popover_anchor.h > 4.0 {
            self.more_popover_anchor
        } else {
            RectF::new(
                area.center_x() + Theme::MINI_PLAYER_MAX_WIDTH * 0.5 - 40.0,
                area.bottom() - Theme::MINI_PLAYER_HEIGHT - Theme::MINI_PLAYER_BOTTOM_MARGIN + 18.0,
                32.0,
                32.0,
            )
        };
        let min_x = area.x + 24.0;
        let max_x = (area.right() - pop_w - 24.0).max(min_x);
        let mut pop_x = (anchor_hint.center_x() - pop_w * 0.5).clamp(min_x, max_x);
        // Keep cascading submenus on the right, matching their chevron, by moving the
        // main popover left until the submenu fits.
        let mut sub_w_est = 212.0f32;
        if devices_h > 0.0 {
            let mut w = 196.0f32;
            for name in std::iter::once("跟随系统默认").chain(self.devices.iter().map(|d| d.name.as_str())) {
                let tw = r.measure_single_line_text_width(name, 13.0, 500).ceil();
                w = w.max(16.0 + 36.0 + 20.0 + tw + 16.0);
            }
            sub_w_est = sub_w_est.max((w + 8.0).clamp(168.0, 280.0));
        }
        if can_goto {
            for name in &parsed_artists {
                let tw = r.measure_single_line_text_width(name, 13.0, 500).ceil();
                sub_w_est = sub_w_est.max((16.0 + 36.0 + tw + 24.0).clamp(168.0, 280.0));
            }
        }
        if sub_w_est > 0.0 {
            let right_limit = r.logical_width() - 12.0 - 4.0 - sub_w_est;
            pop_x = pop_x.min((right_limit - pop_w).max(min_x));
        }
        let computed_pop = popover_above_bar(area, pop_x, pop_w, pop_h);
        let pop = if is_closing && self.more_popover_rect.w > 10.0 && self.more_popover_rect.h > 10.0
        {
            self.more_popover_rect
        } else {
            self.more_popover_rect = computed_pop;
            computed_pop
        };
        let hit_mark = self.hit_regions.len();
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: pop,
                action: UiAction::SwallowClick,
            });
        }
        let anchor = if self.more_popover_anchor.w > 4.0 && self.more_popover_anchor.h > 4.0 {
            self.more_popover_anchor
        } else {
            RectF::new(pop.right() - 28.0, pop.bottom() + 18.0, 32.0, 32.0)
        };
        let dots_icon = if self.more_popover_artists_only.is_empty() {
            Some((SfIcon::MoreDots, Theme::text_primary().with_alpha(0.92)))
        } else {
            None
        };
        let Some((morph_guard, settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::More,
            !is_closing,
            pop,
            anchor,
            r.menu_radius(28.0),
            open_t,
            is_closing,
            self.menu_turns.more,
            dots_icon,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            if !is_closing {
                self.hit_regions.push(HitRegion {
                    rect: normalize_anchor_32(anchor, pop),
                    action: UiAction::ToggleMorePopover,
                });
            } else {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }
        let more_clip = pop.inset(0.0, 6.0);
        let more_clipped = raw_pop_h > pop_h + 0.5;
        let more_hits_begin = self.hit_regions.len();
        if more_clipped {
            r.push_clip(more_clip);
        }
        let lgd_hover_pill = |t: f32| {
            if Theme::is_light() {
                Color::rgba(0, 0, 0, 0.065 * t)
            } else {
                Color::rgba(255, 255, 255, 0.095 * t)
            }
        };
        let lgd_div_col = if Theme::is_light() {
            Color::rgba(0, 0, 0, 0.07)
        } else {
            Color::rgba(255, 255, 255, 0.08)
        };

        // Order bottom-to-top: Volume -> Desktop Lyrics -> WASAPI Exclusive -> Artist/Album/Library -> Sleep Timer (-> Settings at top).
        let mut iy = pop.y + 10.0;

        // Top Settings shortcut
        let set_btn = RectF::new(pop.x + 12.0, iy, pop.w - 24.0, 38.0);
        let set_hov = set_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let set_hov_t = self.eval_hover_alpha(fnv1a_hover_key("more_lgd", "settings"), set_hov);
        if set_hov_t > 0.005 {
            r.fill_menu_row(set_btn, lgd_hover_pill(set_hov_t));
        }
        r.draw_icon(
            SfIcon::Gear,
            RectF::new(set_btn.x + 14.0, set_btn.center_y() - 8.0, 16.0, 16.0),
            Theme::text_primary().with_alpha(0.88),
        );
        r.draw_text(
            "音频设置…",
            RectF::new(set_btn.x + 38.0, set_btn.y, set_btn.w - 50.0, set_btn.h),
            13.0,
            500,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: set_btn,
            action: UiAction::OpenSettingsSubpage(settings_nav::SettingsSectionId::Audio),
        });
        iy += 38.0;

        // Output device, chosen in a submenu
        if devices_h > 0.0 {
            let dev_row = RectF::new(pop.x + 12.0, iy, pop.w - 24.0, 46.0);
            self.more_popover_devices_row_rect = dev_row;
            let dev_open = self.more_popover_artist_submenu_open && self.more_popover_submenu_devices;
            let dev_hov = dev_row.contains(self.mouse_pos.0, self.mouse_pos.1);
            let dev_hov_t =
                self.eval_hover_alpha(fnv1a_hover_key("more_lgd", "devices"), dev_hov || dev_open);
            if dev_hov_t > 0.005 {
                r.fill_menu_row(dev_row, lgd_hover_pill(dev_hov_t));
            }
            let (dev_icon, dev_name) = self.current_output_device();
            r.draw_icon(
                dev_icon,
                RectF::new(dev_row.x + 14.0, dev_row.center_y() - 8.0, 16.0, 16.0),
                Theme::text_primary().with_alpha(0.88),
            );
            let dev_text_w = dev_row.w - 66.0;
            r.draw_text(
                "输出设备",
                RectF::new(dev_row.x + 38.0, dev_row.y + 5.0, dev_text_w, 19.0),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                &dev_name,
                RectF::new(dev_row.x + 38.0, dev_row.y + 24.0, dev_text_w, 16.0),
                11.2,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(dev_row.right() - 22.0, dev_row.center_y() - 5.5, 11.0, 11.0),
                Theme::text_secondary().with_alpha(0.72 + 0.16 * dev_hov_t),
            );
            self.hit_regions.push(HitRegion {
                rect: dev_row,
                action: UiAction::ToggleMorePopoverDevicesSubmenu,
            });
        }
        iy += 10.0 + devices_h;

        // 5 (top): Sleep Timer (`定时关闭` folded into cascading submenu)
        r.draw_line(pop.x + 20.0, iy - 4.0, pop.right() - 20.0, iy - 4.0, lgd_div_col, 1.0);
        {
            let sleep_accent = Theme::accent();
            let sleep_row = RectF::new(pop.x + 12.0, iy + 2.0, pop.w - 24.0, sleep_row_h);
            self.more_popover_sleep_row_rect = sleep_row;
            let sleep_open = self.more_popover_artist_submenu_open
                && self.more_popover_submenu_kind == MorePopoverSubmenu::SleepTimer;
            let sleep_hov = sleep_row.contains(self.mouse_pos.0, self.mouse_pos.1);
            let sleep_hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("more_lgd", "sleep_timer"),
                sleep_hov || sleep_open,
            );
            if sleep_hov_t > 0.005 {
                r.fill_menu_row(sleep_row, lgd_hover_pill(sleep_hov_t));
            }
            r.draw_icon(
                SfIcon::Clock,
                RectF::new(sleep_row.x + 14.0, sleep_row.center_y() - 8.0, 16.0, 16.0),
                if sleep_active {
                    sleep_accent
                } else {
                    Theme::text_primary().with_alpha(0.86)
                },
            );
            let sleep_text_w = (sleep_row.w - 66.0).max(40.0);
            if sleep_active {
                let sleep_status = match self.sleep_timer {
                    SleepTimerMode::Off => unreachable!(),
                    SleepTimerMode::Minutes { .. } => {
                        let rem = self.sleep_timer.remaining_sec().unwrap_or(0);
                        format!("剩余 {:02}:{:02}", rem / 60, rem % 60)
                    }
                    SleepTimerMode::EndOfTrack { .. } => "播完当前曲目后暂停".to_string(),
                };
                r.draw_text(
                    "定时关闭",
                    RectF::new(sleep_row.x + 38.0, sleep_row.y + 5.0, sleep_text_w, 19.0),
                    13.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.draw_text(
                    &sleep_status,
                    RectF::new(sleep_row.x + 38.0, sleep_row.y + 24.0, sleep_text_w, 16.0),
                    11.2,
                    600,
                    sleep_accent,
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                r.draw_text(
                    "定时关闭",
                    RectF::new(sleep_row.x + 38.0, sleep_row.y, sleep_text_w, sleep_row.h),
                    13.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(
                    sleep_row.right() - 22.0,
                    sleep_row.center_y() - 5.5,
                    11.0,
                    11.0,
                ),
                if sleep_open || sleep_hov_t > 0.5 {
                    Theme::text_primary().with_alpha(0.88)
                } else {
                    Theme::text_secondary().with_alpha(0.72)
                },
            );
            self.hit_regions.push(HitRegion {
                rect: sleep_row,
                action: UiAction::ToggleMorePopoverSleepSubmenu,
            });
        }
        iy += sleep_sec_h;

        // 4: Go To / Add To / Library / Download
        if !extra_items.is_empty() {
            r.draw_line(pop.x + 20.0, iy - 4.0, pop.right() - 20.0, iy - 4.0, lgd_div_col, 1.0);
            iy += 4.0;
            for (icon, lbl, act, sub_kind_opt) in extra_items {
                let row = RectF::new(pop.x + 12.0, iy, pop.w - 24.0, 36.0);
                match sub_kind_opt {
                    Some(MorePopoverSubmenu::GoTo) => self.more_popover_artist_row_rect = row,
                    Some(MorePopoverSubmenu::AddTo) => self.more_popover_add_to_row_rect = row,
                    _ => {}
                }
                let has_sub = sub_kind_opt.is_some();
                let sub_open = sub_kind_opt.is_some_and(|k| {
                    self.more_popover_artist_submenu_open && self.more_popover_submenu_kind == k
                });
                let hov = row.contains(self.mouse_pos.0, self.mouse_pos.1);
                let hov_t = self.eval_hover_alpha(fnv1a_hover_key("more_row", &lbl), hov || sub_open);
                if hov_t > 0.005 {
                    r.fill_menu_row(row, lgd_hover_pill(hov_t));
                }
                r.draw_icon(
                    icon,
                    RectF::new(row.x + 14.0, row.center_y() - 8.0, 16.0, 16.0),
                    Theme::text_primary().with_alpha(0.86),
                );
                let text_r = if has_sub {
                    RectF::new(row.x + 38.0, row.y, (row.w - 60.0).max(40.0), row.h)
                } else {
                    RectF::new(row.x + 38.0, row.y, (row.w - 50.0).max(40.0), row.h)
                };
                r.draw_text(
                    &lbl,
                    text_r,
                    13.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                if has_sub {
                    r.draw_icon(
                        SfIcon::ChevronRight,
                        RectF::new(row.right() - 22.0, row.center_y() - 5.5, 11.0, 11.0),
                        if sub_open || hov_t > 0.5 {
                            Theme::text_primary().with_alpha(0.88)
                        } else {
                            Theme::text_secondary().with_alpha(0.72)
                        },
                    );
                }
                self.hit_regions.push(HitRegion { rect: row, action: act });
                iy += extra_row_h;
            }
            iy += 6.0;
        }

        // 3: Optional WASAPI Exclusive (AM Native) or Lossless Bit-Perfect Pass-Through (other platforms)
        if let Some((title, ex_sub, ex_sub_col, ex_on, action)) = exclusive_row {
            r.draw_line(pop.x + 20.0, iy - 4.0, pop.right() - 20.0, iy - 4.0, lgd_div_col, 1.0);
            let ex_row = RectF::new(pop.x + 12.0, iy, pop.w - 24.0, exclusive_sec_h - 8.0);
            let ex_hov = ex_row.contains(self.mouse_pos.0, self.mouse_pos.1);
            let ex_hov_t = self.eval_hover_alpha(fnv1a_hover_key("more_lgd", "exclusive"), ex_hov);
            if ex_hov_t > 0.005 {
                r.fill_menu_row(ex_row, lgd_hover_pill(ex_hov_t));
            }
            r.draw_icon(
                SfIcon::Speaker,
                RectF::new(ex_row.x + 14.0, ex_row.center_y() - 8.0, 16.0, 16.0),
                Theme::text_primary().with_alpha(0.86),
            );
            r.draw_text(
                title,
                if exclusive_sub_h > 0.0 {
                    RectF::new(ex_row.x + 38.0, ex_row.y + 4.0, ex_row.w - 84.0, 18.0)
                } else {
                    RectF::new(ex_row.x + 38.0, ex_row.y, ex_row.w - 84.0, ex_row.h)
                },
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            if exclusive_sub_h > 0.0 {
                r.draw_text(
                    &ex_sub,
                    RectF::new(ex_row.x + 38.0, ex_row.y + 23.0, ex_row.w - 84.0, exclusive_sub_h),
                    10.8,
                    if ex_on { 500 } else { 400 },
                    ex_sub_col,
                    TextAlign::Left,
                    true,
                    exclusive_sub_h > 16.5,
                );
            }
            let sw = RectF::new(ex_row.right() - 44.0, ex_row.center_y() - 9.5, 34.0, 19.0);
            self.draw_menu_switch(r, sw, Fx::ExclusiveSwitch);
            self.hit_regions.push(HitRegion {
                rect: ex_row,
                action,
            });
            iy += exclusive_sec_h;
        }

        // 2: Desktop Lyrics Overlay toggle + quick Unlock pill when locked
        {
            r.draw_line(pop.x + 20.0, iy - 4.0, pop.right() - 20.0, iy - 4.0, lgd_div_col, 1.0);
            let show_unlock = dl_show_unlock;
            let dl_row_h = desktop_lyrics_sec_h - 8.0;
            let dl_row = RectF::new(pop.x + 12.0, iy, pop.w - 24.0, dl_row_h);
            let sw = RectF::new(dl_row.right() - 44.0, dl_row.center_y() - 9.5, 34.0, 19.0);
            let unlock_r = RectF::new(sw.x - 50.0, dl_row.center_y() - 11.0, 44.0, 22.0);
            let unlock_hov = show_unlock && unlock_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let dl_hov = dl_row.contains(self.mouse_pos.0, self.mouse_pos.1) && !unlock_hov;
            let dl_hov_t = self.eval_hover_alpha(fnv1a_hover_key("more_lgd", "desktop_lyrics"), dl_hov);
            if dl_hov_t > 0.005 {
                r.fill_menu_row(dl_row, lgd_hover_pill(dl_hov_t));
            }
            r.draw_icon(
                SfIcon::LyricsBubble,
                RectF::new(dl_row.x + 14.0, dl_row.center_y() - 8.0, 16.0, 16.0),
                Theme::text_primary().with_alpha(0.86),
            );
            let right_reserve = dl_right_reserve;
            if show_unlock {
                r.draw_text(
                    "桌面悬浮歌词",
                    RectF::new(dl_row.x + 38.0, dl_row.y + 4.0, dl_row.w - right_reserve, 18.0),
                    13.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.draw_text(
                    DL_LOCKED_HINT,
                    RectF::new(dl_row.x + 38.0, dl_row.y + 23.0, dl_row.w - right_reserve, dl_sub_h),
                    10.8,
                    500,
                    Color::rgb(255, 159, 10),
                    TextAlign::Left,
                    true,
                    dl_sub_h > 16.5,
                );
            } else {
                r.draw_text(
                    "桌面悬浮歌词",
                    RectF::new(dl_row.x + 38.0, dl_row.y, dl_row.w - right_reserve, dl_row.h),
                    13.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            self.draw_menu_switch(r, sw, Fx::DesktopLyricsSwitch);
            self.hit_regions.push(HitRegion {
                rect: dl_row,
                action: UiAction::ToggleDesktopLyrics,
            });
            if show_unlock {
                r.fill_rounded_rect(
                    unlock_r,
                    11.0,
                    Color::rgba(255, 159, 10, if unlock_hov { 0.34 } else { 0.22 }),
                );
                r.draw_text(
                    "解锁",
                    unlock_r,
                    11.0,
                    600,
                    Theme::text_primary(),
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: unlock_r,
                    action: UiAction::SetDesktopLyricsLocked(false),
                });
            }
            iy += desktop_lyrics_sec_h;
        }

        // 1 (bottom-most): Volume Header & Slider
        if show_volume_row {
            r.draw_line(pop.x + 20.0, iy - 4.0, pop.right() - 20.0, iy - 4.0, lgd_div_col, 1.0);
            let vol = self.current_volume();
            let shown = self.player_fx.get(Fx::Volume).clamp(0.0, 1.0);
            let speaker = RectF::new(pop.x + 20.0, iy + 1.0, 28.0, 28.0);
            r.draw_speaker_icon(
                speaker.inset(5.5, 5.5),
                Theme::text_primary().with_alpha(0.88),
                vol,
                self.player_fx.get(Fx::Muted),
            );
            self.hit_regions.push(HitRegion {
                rect: speaker,
                action: UiAction::ToggleBiliMute,
            });
            r.draw_text(
                &format!("播放音量  {:.0}%", vol * 100.0),
                RectF::new(pop.x + 50.0, iy + 5.0, pop.w - 68.0, 20.0),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let vbar = RectF::new(pop.x + 18.0, iy + 36.0, pop.w - 36.0, 6.0);
            r.fill_rounded_rect(vbar, 3.0, Theme::ink(0.16));
            if shown > 0.005 {
                r.fill_rounded_rect(
                    RectF::new(vbar.x, vbar.y, (vbar.w * shown).max(6.0), vbar.h),
                    3.0,
                    Theme::text_primary(),
                );
            }
            r.fill_circle(
                vbar.x + vbar.w * shown,
                vbar.center_y(),
                5.5,
                Theme::text_primary(),
            );
            self.hit_regions.push(HitRegion {
                rect: RectF::new(vbar.x, iy + 26.0, vbar.w, 26.0),
                action: UiAction::ScrubPopoverVolume(vbar),
            });
        }
        if more_clipped {
            r.pop_clip();
            let mut next = more_hits_begin;
            for i in more_hits_begin..self.hit_regions.len() {
                if let Some(rc) = intersect_rect(more_clip, self.hit_regions[i].rect) {
                    self.hit_regions[i].rect = rc;
                    self.hit_regions.swap(next, i);
                    next += 1;
                }
            }
            self.hit_regions.truncate(next);
        }
        Self::end_popover_morph_content(r, morph_guard);
        if !is_closing && !settled_open {
            self.hit_regions.push(HitRegion {
                rect: normalize_anchor_32(anchor, pop),
                action: UiAction::ToggleMorePopover,
            });
        }
        let sub_kind = self.more_popover_submenu_kind;
        let (anchor_row, sub_key, has_sub_items, has_selection_gutter) = match sub_kind {
            MorePopoverSubmenu::Devices => (
                self.more_popover_devices_row_rect,
                "more_dev_sub",
                devices_h > 0.0,
                false,
            ),
            MorePopoverSubmenu::SleepTimer => (
                self.more_popover_sleep_row_rect,
                "more_sleep_sub",
                true,
                true,
            ),
            MorePopoverSubmenu::GoTo => (
                self.more_popover_artist_row_rect,
                "more_goto_sub",
                can_goto,
                false,
            ),
            MorePopoverSubmenu::AddTo => (
                self.more_popover_add_to_row_rect,
                "more_add_sub",
                can_add_to,
                false,
            ),
        };
        if !has_sub_items {
            self.more_popover_artist_submenu_open = false;
        }
        let sub_want = !is_closing && self.more_popover_artist_submenu_open && has_sub_items;
        let sub_spring = if self.settings.reduce_motion {
            if sub_want { 1.0 } else { 0.0 }
        } else {
            self.more_popover_submenu_open_spring.value
        };
        let sub_t = if is_closing {
            sub_spring * open_t.clamp(0.0, 1.0)
        } else {
            sub_spring
        };
        let sub_blossom_active = !self.glass_off() && self.blossom_menus.more_submenu.is_active();
        if (sub_t > 0.012 || sub_blossom_active) && has_sub_items && anchor_row.w > 1.0 {
            let sub_items: Vec<CascadingSubmenuItem> = match sub_kind {
                MorePopoverSubmenu::Devices => self.output_device_submenu_items(),
                MorePopoverSubmenu::SleepTimer => self.sleep_timer_submenu_items(),
                MorePopoverSubmenu::GoTo => self.build_now_playing_goto_submenu_items(
                    self.more_popover_goto_artists_expanded,
                    UiAction::ToggleMorePopoverGotoArtistsExpanded,
                ),
                MorePopoverSubmenu::AddTo => self.build_now_playing_add_to_submenu_items(
                    (!np_tr.id.trim().is_empty()).then_some(&np_tr),
                    np_add_to_lib_aid.as_deref(),
                    true,
                ),
            };
            let full_win = RectF::new(0.0, 0.0, r.logical_width(), r.logical_height());
            let mut sy = self.more_popover_submenu_scroll_y;
            let (sr, max_sy) = self.draw_cascading_submenu_panel(
                r,
                pop,
                anchor_row,
                full_win,
                &sub_items,
                has_selection_gutter,
                sub_key,
                sub_t,
                !sub_want,
                !is_closing && sub_want,
                self.menu_turns.more_submenu,
                BlossomMenuId::MoreSubmenu,
                &mut sy,
            );
            self.more_popover_submenu_scroll_y = sy;
            self.more_popover_submenu_max_scroll_y = max_sy;
            self.more_popover_submenu_rect = if sub_want { sr } else { RectF::default() };
        } else {
            self.more_popover_submenu_rect = RectF::default();
            self.more_popover_submenu_max_scroll_y = 0.0;
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    /// Computes the `(eff_anchor, target_pop)` geometry for the compact independent floating
    /// vertical volume popover strictly above the MiniPlayer capsule with a clean air gap.
    pub(in crate::app_ui) fn compute_volume_popover_geometry(
        &self,
        area: RectF,
    ) -> Option<(RectF, RectF)> {
        let anchor = self.volume_popover_anchor;
        if anchor.w <= 4.0 && self.volume_popover_rect.w <= 4.0 {
            return None;
        }
        let pop_w = 38.0f32;
        let pop_h = 132.0f32;
        let min_x = area.x + 12.0;
        let max_x = (area.right() - pop_w - 12.0).max(min_x);
        let anchor_cx = if anchor.w > 4.0 {
            anchor.center_x()
        } else {
            self.volume_popover_rect.center_x()
        };
        let pop_x = (anchor_cx - pop_w * 0.5).clamp(min_x, max_x);
        let min_y = area.y + TOP_BAR_GUARD_H + 8.0;
        let pill_top = area.bottom() - Theme::MINI_PLAYER_HEIGHT - Theme::MINI_PLAYER_BOTTOM_MARGIN;
        let pop_y = if anchor.h > 4.0 {
            (pill_top - pop_h - 8.0)
                .min(anchor.y - pop_h - 12.0)
                .max(min_y)
        } else {
            (pill_top - pop_h - 8.0).max(min_y)
        };
        let computed = RectF::new(pop_x, pop_y, pop_w, pop_h);
        let eff_anchor = if anchor.w > 4.0 && anchor.h > 4.0 {
            anchor
        } else {
            RectF::new(
                computed.center_x() - 16.0,
                pill_top + (Theme::MINI_PLAYER_HEIGHT - 32.0) * 0.5,
                32.0,
                32.0,
            )
        };
        Some((eff_anchor, computed))
    }

    /// Evaluates hover proximity, corridor retention, and brief leave grace for the collapsed
    /// player-bar vertical volume popover.
    pub(in crate::app_ui) fn update_volume_popover_hover(&mut self, mouse: (f32, f32), dt: f32) {
        let can_show = !self.settings.player_bar_volume_expanded
            && self.bar_volume_visible
            && self.volume_popover_anchor.w > 4.0
            && !self.minimal_mode
            && !self.show_lyrics_overlay
            && !self.show_more_popover
            && !self.show_queue_popover
            && !self.show_sidebar_footer_popover
            && self.context_menu.is_none()
            && !self.has_blocking_secondary_overlay();
        if !can_show {
            self.show_volume_popover = false;
            self.volume_popover_leave_sec = 0.0;
            return;
        }
        let dragging = matches!(self.active_drag, Some(ActiveDrag::VerticalVolume(_)));
        let (mx, my) = mouse;
        let anchor = self.volume_popover_anchor;
        let near_anchor = RectF::new(
            anchor.x - 3.0,
            anchor.y - 8.0,
            anchor.w + 9.0,
            anchor.h + 14.0,
        )
        .contains(mx, my);
        let (in_pop, in_gap_bridge) = if self.show_volume_popover && self.volume_popover_rect.w > 4.0
        {
            let pop = self.volume_popover_rect;
            let in_pop = pop.inset(-6.0, -6.0).contains(mx, my);
            let bridge_x = pop.x.min(anchor.x) - 4.0;
            let bridge_r = pop.right().max(anchor.right()) + 4.0;
            let bridge_y = pop.bottom() - 2.0;
            let bridge_b = anchor.y + 2.0;
            let in_gap_bridge = RectF::new(
                bridge_x,
                bridge_y,
                (bridge_r - bridge_x).max(0.0),
                (bridge_b - bridge_y).max(0.0),
            )
            .contains(mx, my);
            (in_pop, in_gap_bridge)
        } else {
            (false, false)
        };
        if dragging || near_anchor || in_pop || in_gap_bridge {
            if !self.show_volume_popover {
                self.show_volume_popover = true;
                if self.settings.reduce_motion {
                    self.volume_popover_anim_t = 1.0;
                    self.volume_popover_open_spring.snap(1.0);
                } else {
                    Self::trigger_open_spring(
                        &mut self.volume_popover_open_spring,
                        self.settings.reduce_motion,
                    );
                }
            }
            self.volume_popover_leave_sec = 0.0;
        } else if self.show_volume_popover {
            if self.settings.reduce_motion || mx < -9000.0 || my < -9000.0 {
                self.show_volume_popover = false;
                self.volume_popover_leave_sec = 0.0;
            } else {
                self.volume_popover_leave_sec += dt.clamp(0.0, 0.1);
                if self.volume_popover_leave_sec >= 0.20 {
                    self.show_volume_popover = false;
                    self.volume_popover_leave_sec = 0.0;
                }
            }
        }
    }

    /// Compact, independent vertical Liquid Glass volume popover floating cleanly above the
    /// MiniPlayer capsule so the original bar speaker icon stays visible and clickable.
    pub(in crate::app_ui) fn draw_volume_popover(&mut self, r: &mut D2DRenderer, area: RectF) {
        if self.settings.player_bar_volume_expanded {
            return;
        }
        let is_closing = !self.show_volume_popover;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.volume_popover_anim_t
        };
        if open_t <= 0.012
            && (self.glass_off() || (is_closing && !self.blossom_menus.volume.is_active()))
        {
            return;
        }
        let Some((eff_anchor, computed)) = self.compute_volume_popover_geometry(area) else {
            return;
        };
        let pop = if is_closing
            && self.volume_popover_rect.w > 10.0
            && self.volume_popover_rect.h > 10.0
        {
            self.volume_popover_rect
        } else {
            self.volume_popover_rect = computed;
            computed
        };

        let track_w = 5.0f32;
        let track_h = 88.0f32;
        let track = RectF::new(
            pop.center_x() - track_w * 0.5,
            pop.y + 30.0,
            track_w,
            track_h,
        );
        let track_hit_y = track.y - 8.0;
        let track_hit = RectF::new(
            pop.x,
            track_hit_y,
            pop.w,
            (track.h + 16.0).min((pop.bottom() - track_hit_y).max(0.0)),
        );
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: pop,
                action: UiAction::SwallowClick,
            });
            self.hit_regions.push(HitRegion {
                rect: track_hit,
                action: UiAction::ScrubVerticalVolume(track),
            });
        }

        let Some((morph_guard, _settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::Volume,
            !is_closing,
            pop,
            eff_anchor,
            r.menu_radius(pop.w * 0.5),
            open_t,
            is_closing,
            self.menu_turns.volume,
            None,
        ) else {
            return;
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            return;
        }

        let vol = self.current_volume();
        let shown = self.player_fx.get(Fx::Volume).clamp(0.0, 1.0);
        let dragging = matches!(self.active_drag, Some(ActiveDrag::VerticalVolume(_)));
        let pct_label = if vol <= 0.005 {
            "0%".to_string()
        } else {
            format!("{:.0}%", vol * 100.0)
        };
        r.draw_mono_text(
            &pct_label,
            RectF::new(pop.x + 2.0, pop.y + 9.0, pop.w - 4.0, 14.0),
            10.0,
            600,
            if dragging {
                Theme::text_primary()
            } else {
                Theme::text_secondary()
            },
            TextAlign::Center,
            true,
        );

        r.fill_rounded_rect(track, track_w * 0.5, Theme::ink(0.16));
        if shown > 0.005 {
            let fill_h = (track.h * shown).max(track_w);
            let fill_r = RectF::new(track.x, track.bottom() - fill_h, track.w, fill_h);
            let fill_col = if Theme::is_light() {
                if dragging {
                    Theme::text_primary()
                } else {
                    Theme::ink(0.76)
                }
            } else if dragging {
                Color::rgb(255, 255, 255)
            } else {
                Color::rgba(255, 255, 255, 0.88)
            };
            r.fill_rounded_rect(fill_r, track_w * 0.5, fill_col);
        }
        let knob_cy = (track.bottom() - track.h * shown).clamp(track.y, track.bottom());
        let knob_r = if dragging { 6.5 } else { 5.5 };
        r.fill_circle(track.center_x(), knob_cy, knob_r, Color::rgb(255, 255, 255));
        if Theme::is_light() {
            r.stroke_rounded_rect(
                RectF::new(
                    track.center_x() - knob_r,
                    knob_cy - knob_r,
                    knob_r * 2.0,
                    knob_r * 2.0,
                ),
                knob_r,
                Theme::ink(0.20),
                1.0,
            );
        }

        Self::end_popover_morph_content(r, morph_guard);
    }

    pub(in crate::app_ui) fn draw_output_device_popover(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = !self.show_output_device_popover;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.output_device_popover_anim_t
        };
        if open_t <= 0.012
            && (self.glass_off() || (is_closing && !self.blossom_menus.output.is_active()))
        {
            return;
        }
        let ios_blue = Color::rgb(10, 132, 255);
        let pop_w = 376.0f32.min((win_rect.w - 32.0).max(260.0));
        let follow_h = 52.0f32;
        let div_h = 9.0f32;
        let dev_stride = 50.0f32;
        let dev_count = self.devices.len();
        let total_list_h = follow_h + div_h + (dev_count.max(1) as f32) * dev_stride;
        let max_pop_h = (win_rect.h - 110.0).clamp(184.0, 420.0);
        // Line under the title that says what a choice here affects.
        let note_h = 18.0f32;
        let pop_h = (38.0 + note_h + total_list_h + 10.0).clamp(164.0, max_pop_h);

        let anchor = self.output_device_popover_anchor;
        let min_x = win_rect.x + 16.0;
        let max_x = (win_rect.right() - pop_w - 16.0).max(min_x);
        let pop_x = if anchor.w > 1.0 {
            (anchor.right() - pop_w - 8.0).clamp(min_x, max_x)
        } else {
            (win_rect.center_x() - pop_w * 0.5).clamp(min_x, max_x)
        };
        let min_y = win_rect.y + TOP_BAR_GUARD_H + 8.0;
        let max_y = (win_rect.bottom() - pop_h - 16.0).max(min_y);
        let (pop_y, opened_below) = if anchor.h > 1.0 {
            let below_y = anchor.bottom() + 6.0;
            if below_y + pop_h <= win_rect.bottom() - 88.0 {
                (below_y.clamp(min_y, max_y), true)
            } else {
                let above_y = anchor.y - pop_h - 6.0;
                if above_y >= min_y {
                    (above_y.clamp(min_y, max_y), false)
                } else {
                    (below_y.clamp(min_y, max_y), true)
                }
            }
        } else {
            ((win_rect.y + 132.0).clamp(min_y, max_y), true)
        };

        let computed_pop = RectF::new(pop_x, pop_y, pop_w, pop_h);
        let pop = if is_closing
            && self.output_device_popover_rect.w > 10.0
            && self.output_device_popover_rect.h > 10.0
        {
            self.output_device_popover_rect
        } else {
            self.output_device_popover_rect = computed_pop;
            computed_pop
        };

        let hit_mark = self.hit_regions.len();
        if !is_closing {
            // Outside-click dismiss scrim (pushed before popover SwallowClick so reverse hit-test prefers popover!)
            self.hit_regions.push(HitRegion {
                rect: win_rect,
                action: UiAction::CloseOutputDevicePopover,
            });
            self.hit_regions.push(HitRegion {
                rect: pop,
                action: UiAction::SwallowClick,
            });
        }

        let morph_y = if opened_below { pop.y } else { pop.bottom() };
        let eff_anchor = if anchor.w > 4.0 && anchor.h > 4.0 {
            // True live absolute window coordinates of the Settings output-device row trigger
            RectF::new(
                (anchor.right() - 48.0).max(anchor.x),
                anchor.center_y() - 16.0,
                44.0,
                32.0,
            )
        } else {
            RectF::new(pop.right() - 44.0, morph_y - 16.0, 36.0, 32.0)
        };
        let Some((morph_guard, settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::Output,
            !is_closing,
            pop,
            eff_anchor,
            r.menu_radius(26.0),
            open_t,
            is_closing,
            self.menu_turns.output,
            None,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            if !is_closing {
                self.hit_regions.push(HitRegion {
                    rect: normalize_anchor_32(eff_anchor, pop),
                    action: UiAction::ToggleOutputDevicePopover,
                });
            } else {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }

        r.draw_text(
            "输出设备",
            RectF::new(pop.x + 16.0, pop.y + 11.0, pop.w - 32.0, 20.0),
            13.2,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        let note = if self.effective_playing_backend().uses_native_stream_player() {
            "仅更改本应用的输出设备"
        } else {
            "当前由其他程序播放，更改将应用于整个系统"
        };
        r.draw_text(
            note,
            RectF::new(pop.x + 16.0, pop.y + 32.0, pop.w - 32.0, 16.0),
            11.4,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );

        let list_rect = RectF::new(
            pop.x + 6.0,
            pop.y + 36.0 + note_h,
            pop.w - 12.0,
            (pop.h - 44.0 - note_h).max(60.0),
        );
        self.output_device_max_scroll_y = (total_list_h - list_rect.h).max(0.0);
        self.output_device_scroll_target_y = self
            .output_device_scroll_target_y
            .clamp(0.0, self.output_device_max_scroll_y);
        self.output_device_scroll_y = self
            .output_device_scroll_y
            .clamp(0.0, self.output_device_max_scroll_y);
        let right_pad = if self.output_device_max_scroll_y > 1.0 {
            16.0
        } else {
            10.0
        };

        let follow_active = self.settings.follow_system_default_output;
        let pref_id = self.settings.preferred_output_device_id.trim().to_string();
        let sys_default_name = self
            .devices
            .iter()
            .find(|d| d.is_default)
            .map(|d| d.name.clone());

        r.push_clip(list_rect);

        // 1. First entry: 跟随系统默认
        let follow_y = list_rect.y - self.output_device_scroll_y;
        let follow_row = RectF::new(pop.x + 10.0, follow_y + 2.0, pop.w - 10.0 - right_pad, follow_h - 4.0);
        let follow_clip_y0 = follow_row.y.max(list_rect.y);
        let follow_clip_y1 = follow_row.bottom().min(list_rect.bottom());
        let follow_hit = RectF::new(
            follow_row.x,
            follow_clip_y0,
            follow_row.w,
            (follow_clip_y1 - follow_clip_y0).max(0.0),
        );
        if follow_row.bottom() >= list_rect.y && follow_row.y <= list_rect.bottom() {
            let hov = follow_hit.h > 1.0 && follow_hit.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("out_dev", "follow_sys"),
                !follow_active && hov,
            );
            if follow_active {
                r.fill_rounded_rect(follow_row, 10.0, ios_blue.with_alpha(0.16));
            } else if hov_t > 0.005 {
                let rh = Theme::row_hover();
                r.fill_rounded_rect(follow_row, 10.0, rh.with_alpha(rh.a * hov_t));
            }
            r.draw_icon(
                SfIcon::Speaker,
                RectF::new(follow_row.x + 13.0, follow_row.center_y() - 9.0, 18.0, 18.0),
                if follow_active { ios_blue } else { Theme::text_secondary() },
            );
            r.draw_text(
                "跟随系统默认",
                RectF::new(follow_row.x + 42.0, follow_row.y + 6.0, follow_row.w - 72.0, 18.0),
                13.4,
                600,
                if follow_active {
                    ios_blue
                } else {
                    Theme::text_primary()
                },
                TextAlign::Left,
                true,
                false,
            );
            let sub_txt = sys_default_name
                .as_deref()
                .unwrap_or("使用 Windows 默认设备");
            r.draw_text(
                sub_txt,
                RectF::new(follow_row.x + 42.0, follow_row.y + 25.0, follow_row.w - 72.0, 16.0),
                11.4,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            if follow_active {
                r.draw_icon(
                    SfIcon::Check,
                    RectF::new(follow_row.right() - 26.0, follow_row.center_y() - 7.0, 14.0, 14.0),
                    ios_blue,
                );
            }
            if follow_hit.h > 2.0 {
                self.hit_regions.push(HitRegion {
                    rect: follow_hit,
                    action: UiAction::SelectFollowSystemDefaultOutput,
                });
            }
        }

        // 2. Divider
        let div_y = follow_y + follow_h + 4.5;
        if div_y >= list_rect.y && div_y <= list_rect.bottom() {
            r.draw_line(
                pop.x + 16.0,
                div_y,
                pop.right() - right_pad - 6.0,
                div_y,
                Theme::separator(),
                1.0,
            );
        }

        // 3. Specific WASAPI output devices
        let devs_y0 = follow_y + follow_h + div_h;
        if dev_count == 0 {
            let empty_r = RectF::new(pop.x + 16.0, devs_y0 + 10.0, pop.w - 32.0, 28.0);
            if empty_r.bottom() >= list_rect.y && empty_r.y <= list_rect.bottom() {
                r.draw_text(
                    "未检测到输出设备",
                    empty_r,
                    12.6,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
        } else {
            for idx in 0..dev_count {
                let ry = devs_y0 + (idx as f32) * dev_stride;
                let row = RectF::new(pop.x + 10.0, ry + 2.0, pop.w - 10.0 - right_pad, dev_stride - 4.0);
                if row.bottom() < list_rect.y || row.y > list_rect.bottom() {
                    continue;
                }
                let clip_y0 = row.y.max(list_rect.y);
                let clip_y1 = row.bottom().min(list_rect.bottom());
                let hit_r = RectF::new(row.x, clip_y0, row.w, (clip_y1 - clip_y0).max(0.0));
                let dev_id = self.devices[idx].id.clone();
                let dev_name = self.devices[idx].name.clone();
                let dev_sr = self.devices[idx].sample_rate;
                let dev_bits = self.devices[idx].bit_depth;
                let dev_is_default = self.devices[idx].is_default;
                let is_selected = !follow_active
                    && (pref_id == dev_id || (pref_id.is_empty() && dev_is_default));
                let hov = hit_r.h > 1.0 && hit_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                let hov_t = self.eval_hover_alpha(
                    fnv1a_hover_key("out_dev", &dev_id) ^ (idx as u64),
                    !is_selected && hov,
                );
                if is_selected {
                    r.fill_rounded_rect(row, 10.0, ios_blue.with_alpha(0.16));
                } else if hov_t > 0.005 {
                    let rh = Theme::row_hover();
                    r.fill_rounded_rect(row, 10.0, rh.with_alpha(rh.a * hov_t));
                }
                r.draw_icon(
                    output_device_icon(&dev_name),
                    RectF::new(row.x + 13.0, row.center_y() - 9.0, 18.0, 18.0),
                    if is_selected { ios_blue } else { Theme::text_secondary() },
                );
                r.draw_text_raw(
                    &dev_name,
                    RectF::new(row.x + 42.0, row.y + 5.0, row.w - 72.0, 18.0),
                    13.0,
                    if is_selected { 600 } else { 400 },
                    if is_selected {
                        ios_blue
                    } else {
                        Theme::text_primary()
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
                let spec_txt = format!("{:.1}kHz / {}bit", dev_sr as f32 / 1000.0, dev_bits);
                let spec_w = if dev_is_default {
                    (row.w - 138.0).max(96.0)
                } else {
                    row.w - 72.0
                };
                r.draw_mono_text(
                    &spec_txt,
                    RectF::new(row.x + 42.0, row.y + 24.0, spec_w, 16.0),
                    11.2,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                );
                if dev_is_default {
                    let badge_w = 56.0;
                    let badge_r = RectF::new(row.right() - 32.0 - badge_w, row.y + 23.0, badge_w, 17.0);
                    r.fill_rounded_rect(badge_r, 8.5, Theme::control_fill());
                    r.draw_text(
                        "系统默认",
                        badge_r,
                        10.2,
                        500,
                        Theme::text_secondary(),
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
                if is_selected {
                    r.draw_icon(
                        SfIcon::Check,
                        RectF::new(row.right() - 26.0, row.center_y() - 7.0, 14.0, 14.0),
                        ios_blue,
                    );
                }
                if hit_r.h > 2.0 {
                    self.hit_regions.push(HitRegion {
                        rect: hit_r,
                        action: UiAction::SelectOutputDevice(dev_id),
                    });
                }
            }
        }
        r.pop_clip();

        if self.output_device_max_scroll_y > 1.0 {
            let (straight_top, straight_bottom) = popover_straight_span(pop, r.menu_radius(26.0));
            let rail_top = (list_rect.y + 4.0).max(straight_top);
            let rail_bottom = (list_rect.bottom() - 4.0).min(straight_bottom);
            let track_h = (rail_bottom - rail_top).max(16.0);
            let thumb_h = ((list_rect.h / total_list_h.max(1.0)) * track_h)
                .clamp(20.0f32.min(track_h), track_h);
            let frac = (self.output_device_scroll_y / self.output_device_max_scroll_y).clamp(0.0, 1.0);
            let thumb_y = rail_top + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(pop.right() - 8.0, rail_top, 3.5, track_h),
                2.0,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(pop.right() - 8.0, thumb_y, 3.5, thumb_h),
                2.0,
                Theme::ink(0.32),
            );
        }

        Self::end_popover_morph_content(r, morph_guard);
        if !is_closing && !settled_open {
            self.hit_regions.push(HitRegion {
                rect: normalize_anchor_32(eff_anchor, pop),
                action: UiAction::ToggleOutputDevicePopover,
            });
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    /// Where the menu that switches the source opens from, its place and the height of its rows.
    pub(in crate::app_ui) fn sidebar_footer_popover_layout(
        &self,
        win_rect: RectF,
        n_sources: usize,
    ) -> (RectF, RectF, f32) {
        let pop_w = (Theme::SIDEBAR_WIDTH - sidebar::SIDEBAR_FOOTER_MARGIN * 2.0)
            .min((win_rect.w - 24.0).max(216.0));
        let anchor = if self.sidebar_footer_popover_anchor.w > 4.0
            && self.sidebar_footer_popover_anchor.h > 4.0
        {
            self.sidebar_footer_popover_anchor
        } else {
            RectF::new(
                win_rect.x + sidebar::SIDEBAR_FOOTER_MARGIN,
                win_rect.bottom() - sidebar::SIDEBAR_FOOTER_H - sidebar::SIDEBAR_FOOTER_MARGIN,
                pop_w,
                sidebar::SIDEBAR_FOOTER_H,
            )
        };
        let has_error = self.playback_mismatch_unread_count > 0;
        let rest = FOOTER_MENU_PAD * 2.0
            + FOOTER_MENU_TITLE_H
            + FOOTER_MENU_DIVIDER_H
            + FOOTER_MENU_SETTINGS_H
            + if has_error { FOOTER_MENU_ROW_H } else { 0.0 };
        let max_pop_h = (anchor.y - win_rect.y - 8.0 - 8.0).max(160.0);
        // Keep rows comfortable (>= 26 DIP) and clamp popover height so it never covers the anchor.
        let room = (max_pop_h - rest).max(0.0);
        let row_h = (room / n_sources.max(1) as f32)
            .clamp(FOOTER_MENU_MIN_ROW_H, FOOTER_MENU_ROW_H)
            .floor();
        let pop_h = (rest + row_h * n_sources as f32).min(max_pop_h);
        let min_x = win_rect.x + 8.0;
        let pop_x = anchor.x.clamp(min_x, (win_rect.right() - pop_w - 8.0).max(min_x));
        let pop_y = (anchor.y - pop_h - 8.0).max(win_rect.y + 8.0);
        (anchor, RectF::new(pop_x, pop_y, pop_w, pop_h), row_h)
    }

    /// The menu of the sidebar footer: one row for each source, the current one with a check mark,
    /// and the settings below them.
    pub(in crate::app_ui) fn draw_sidebar_footer_popover(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
    ) {
        let is_closing = !self.show_sidebar_footer_popover;
        let open_t = self.sidebar_footer_popover_t;
        if open_t <= 0.008
            && (self.glass_off() || (is_closing && !self.blossom_menus.footer.is_active()))
        {
            return;
        }

        struct Row {
            source: Option<PlaybackBackend>,
            label: String,
            tint: Color,
            current: bool,
            action: UiAction,
        }
        let current_id = get_active_playback_backend_id();
        let mut rows: Vec<Row> = PlaybackBackend::ALL
            .into_iter()
            .map(|be| Row {
                source: Some(be),
                label: i18n::translate_ui_text(be.display_name()).into_owned(),
                tint: be.accent_color(),
                current: !current_id.is_plugin() && self.settings.playback_backend == be,
                action: UiAction::SetPlaybackBackend(be),
            })
            .collect();
        for (id, _, label, tint) in crate::plugins::bridge::list_active_plugin_backends() {
            rows.push(Row {
                source: None,
                label,
                tint,
                current: current_id == id,
                action: UiAction::SelectPluginBackend(id),
            });
        }

        let (anchor, computed, row_h) = self.sidebar_footer_popover_layout(win_rect, rows.len());
        let pop = if is_closing && self.sidebar_footer_popover_rect.w > 10.0 {
            self.sidebar_footer_popover_rect
        } else {
            self.sidebar_footer_popover_rect = computed;
            computed
        };
        let hit_mark = self.hit_regions.len();
        if !is_closing {
            // A second click on the footer has to reach it: a double click opens the settings.
            for (rect, action) in [
                (win_rect, UiAction::CloseSidebarFooterPopover),
                (anchor, UiAction::ToggleSidebarFooterPopover),
                (pop, UiAction::SwallowClick),
            ] {
                self.hit_regions.push(HitRegion { rect, action });
            }
        }

        let Some((guard, settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::Footer,
            !is_closing,
            pop,
            anchor,
            r.menu_radius(22.0),
            open_t,
            is_closing,
            self.menu_turns.footer,
            None,
        ) else {
            self.hit_regions.truncate(hit_mark);
            return;
        };
        if guard.skip_items() {
            Self::end_popover_morph_content(r, guard);
            if !is_closing {
                self.hit_regions.push(HitRegion {
                    rect: normalize_anchor_32(anchor, pop),
                    action: UiAction::ToggleSidebarFooterPopover,
                });
            } else {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }

        self.menu_nav.rows.clear();
        self.menu_nav.view = pop;
        let row_x = pop.x + FOOTER_MENU_PAD;
        let row_w = pop.w - FOOTER_MENU_PAD * 2.0;
        let icon_x = row_x + 38.0;
        let text_x = row_x + 56.0;
        let text_w = row_x + row_w - 10.0 - text_x;
        let title_y = pop.y + FOOTER_MENU_PAD;
        r.draw_text(
            "切换平台",
            RectF::new(row_x + 10.0, title_y, row_w - 20.0, FOOTER_MENU_TITLE_H),
            11.5,
            600,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );

        let has_error = self.playback_mismatch_unread_count > 0;
        let footer_h = FOOTER_MENU_DIVIDER_H
            + if has_error { FOOTER_MENU_ROW_H } else { 0.0 }
            + FOOTER_MENU_SETTINGS_H;
        let list_top = title_y + FOOTER_MENU_TITLE_H;
        let footer_top = (pop.bottom() - FOOTER_MENU_PAD - footer_h).max(list_top);
        let list_rect = RectF::new(pop.x, list_top, pop.w, (footer_top - list_top).max(0.0));
        let list_clipped = rows.len() as f32 * row_h > list_rect.h + 0.5;
        if list_clipped {
            r.push_clip(list_rect);
        }

        let mut row_y = list_top;
        for row in rows {
            let rr = RectF::new(row_x, row_y, row_w, row_h);
            row_y += row_h;
            if list_clipped && rr.y >= list_rect.bottom() {
                break;
            }
            let hit_rect = if list_clipped {
                let y0 = rr.y.max(list_rect.y);
                let y1 = rr.bottom().min(list_rect.bottom());
                (y1 - y0 > 2.0).then(|| RectF::new(rr.x, y0, rr.w, y1 - y0))
            } else {
                Some(rr)
            };
            self.footer_menu_row(r, rr, hit_rect, &row.label, row.action, is_closing);
            if row.current {
                r.draw_menu_mark(rr, Theme::text_primary());
            }
            match row.source {
                Some(be) => r.draw_platform_avatar_icon(icon_x, rr.center_y(), 9.0, be),
                None => r.fill_circle(icon_x, rr.center_y(), 5.0, row.tint),
            }
            r.draw_text_raw(
                &row.label,
                RectF::new(text_x, rr.y, text_w, rr.h),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
        }

        if list_clipped {
            r.pop_clip();
        }
        let mut y = footer_top;

        let line_y = y + FOOTER_MENU_DIVIDER_H * 0.5;
        r.draw_line(row_x + 10.0, line_y, row_x + row_w - 10.0, line_y, Theme::separator(), 1.0);
        y += FOOTER_MENU_DIVIDER_H;

        if has_error {
            let rr = RectF::new(row_x, y, row_w, FOOTER_MENU_ROW_H);
            y += FOOTER_MENU_ROW_H;
            let label = i18n::translate_ui_text("播放错误诊断").into_owned();
            self.footer_menu_row(
                r,
                rr,
                Some(rr),
                &label,
                UiAction::OpenSettingsToDiagnostics,
                is_closing,
            );
            r.fill_circle(icon_x, rr.center_y(), 4.0, Theme::signal_red());
            r.draw_text_raw(
                &label,
                RectF::new(text_x, rr.y, text_w - 28.0, rr.h),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text_raw(
                &self.playback_mismatch_unread_count.to_string(),
                RectF::new(rr.right() - 40.0, rr.y, 30.0, rr.h),
                13.0,
                500,
                Theme::text_secondary(),
                TextAlign::Right,
                true,
                false,
            );
        }

        let rr = RectF::new(row_x, y, row_w, FOOTER_MENU_SETTINGS_H);
        let label = i18n::translate_ui_text("打开设置").into_owned();
        self.footer_menu_row(
            r,
            rr,
            Some(rr),
            &label,
            UiAction::Navigate(PageRoute::Settings),
            is_closing,
        );
        r.draw_icon(
            SfIcon::Gear,
            RectF::new(icon_x - 8.0, rr.center_y() - 8.0, 16.0, 16.0),
            Theme::text_primary().with_alpha(0.86),
        );
        r.draw_text(
            &label,
            RectF::new(text_x, rr.y, text_w, rr.h),
            13.0,
            500,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        Self::end_popover_morph_content(r, guard);
        if !is_closing && !settled_open {
            self.hit_regions.push(HitRegion {
                rect: normalize_anchor_32(anchor, pop),
                action: UiAction::ToggleSidebarFooterPopover,
            });
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    /// Highlight, click area and keyboard entry of one row of the footer menu.
    fn footer_menu_row(
        &mut self,
        r: &mut D2DRenderer,
        rr: RectF,
        hit_rect: Option<RectF>,
        label: &str,
        action: UiAction,
        is_closing: bool,
    ) {
        let hot = !is_closing
            && hit_rect.is_some_and(|hr| {
                self.menu_nav
                    .next_is_hot(false, hr.contains(self.mouse_pos.0, self.mouse_pos.1))
            });
        let t = self.eval_hover_alpha(fnv1a_hover_key("sb_pop", label), hot);
        if t > 0.005 {
            let ink = if Theme::is_light() { 0.065 } else { 0.10 };
            r.fill_menu_row(rr, Theme::ink(ink * t));
        }
        if let Some(hr) = hit_rect {
            self.menu_nav.rows.push(menu_nav::MenuRow {
                rect: hr,
                action: action.clone(),
                label: label.to_string(),
            });
            self.hit_regions.push(HitRegion { rect: hr, action });
        }
    }

    pub(in crate::app_ui) fn draw_context_menu(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = self.context_menu.is_none();
        let Some(mut cm) = (if is_closing {
            self.closing_context_menu.take()
        } else {
            self.context_menu.take()
        }) else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.context_menu_anim_t
        };
        if open_t <= 0.008
            && (self.glass_off() || (is_closing && !self.blossom_menus.context.is_active()))
        {
            if !is_closing {
                self.context_menu = Some(cm);
            }
            return;
        }

        if !is_closing && cm.menu_rect.w <= 0.0 {
            self.menu_nav.reset();
            // Opened from the keyboard, it starts on its first row.
            self.menu_nav.hot = self.key_focus.visible.then_some((false, 0));
        }
        self.menu_nav.rows.clear();

        // Context menus invoked from Lyrics Overlay stay Dark Mode to match the dark artwork backdrop.
        let prev_r_light = r.is_light_mode();
        let _cm_dark_guard = if cm.from_lyrics {
            r.set_light_mode(false);
            Some(ScopedDarkTheme::enter())
        } else {
            None
        };

        enum CtxMenuItem {
            Action {
                label: String,
                action: UiAction,
            },
            IconAction {
                icon: SfIcon,
                label: String,
                action: Option<UiAction>,
                accent: bool,
                toggle_state: Option<bool>,
                disabled: bool,
            },
            StatusInfo {
                label: String,
                color: Color,
            },
            Divider,
        }
        fn local_playlist_menu_items(id: &str) -> [CtxMenuItem; 2] {
            [
                CtxMenuItem::Action {
                    label: "重命名播放列表…".to_string(),
                    action: UiAction::LocalPlaylist(LocalPlaylistAction::Rename(id.to_string())),
                },
                CtxMenuItem::Action {
                    label: "删除播放列表…".to_string(),
                    action: UiAction::LocalPlaylist(LocalPlaylistAction::Delete(id.to_string())),
                },
            ]
        }

        let is_non_am_track_id = Self::is_foreign_am_track_id;

        let mut items: Vec<CtxMenuItem> = Vec::new();
        let mut playlist_track_opt: Option<AgentTrackInput> = None;
        let mut add_to_lib_aid: Option<String> = None;
        let mut artist_submenu_items: Vec<String> = Vec::new();
        let mut sort_submenu_items: Vec<CascadingSubmenuItem> = Vec::new();
        let mut display_submenu_items: Vec<CascadingSubmenuItem> = Vec::new();
        let mut lyrics_submenu_items: Vec<CascadingSubmenuItem> = Vec::new();
        let mut goto_submenu_items: Vec<CascadingSubmenuItem> = Vec::new();
        let is_lyrics_translate = matches!(cm.target, ContextMenuTarget::LyricsTranslate);
        let is_now_playing = matches!(
            cm.target,
            ContextMenuTarget::NowPlaying | ContextMenuTarget::LyricsTranslate
        );

        match &cm.target {
            ContextMenuTarget::Track(tr) => {
                playlist_track_opt = Some(tr.clone());
                let pending_key = self.find_pending_entry_key_for_track(tr);
                let matched_pending_entry = pending_key
                    .as_ref()
                    .and_then(|k| self.am_pending_sync.iter().find(|e| e.id == *k));
                let is_verified_ledger_entry = matched_pending_entry
                    .is_some_and(|e| e.status == am_import::AmSyncVerifyStatus::VerifiedSynced);
                let is_pending_sync = !is_verified_ledger_entry
                    && (matched_pending_entry.is_some()
                        || tr.id.starts_with(am_import::AM_PENDING_ID_PREFIX)
                        || tr.audio_traits.iter().any(|t| t == "am-pending-sync"));
                let ne_acc = netease_api::inspect_ne_track_access(tr);
                let is_ne_in_am = !is_pending_sync
                    && self.settings.playback_backend.is_apple_music()
                    && ne_acc.is_netease;
                if is_pending_sync {
                    if let Some(ref pkey) = pending_key {
                        if let Some(ent) = self.am_pending_sync.iter().find(|e| e.id == *pkey) {
                            let (status_lbl, status_col) = match &ent.status {
                                am_import::AmSyncVerifyStatus::VerifyFailed(reason)
                                    if !reason.trim().is_empty() =>
                                {
                                    (
                                        format!("{} · {}", ent.status.short_badge(), reason),
                                        if Theme::is_light() {
                                            Color::rgb(199, 24, 52)
                                        } else {
                                            Color::rgba(255, 130, 146, 0.98)
                                        },
                                    )
                                }
                                am_import::AmSyncVerifyStatus::Syncing => (
                                    "正在同步…".to_string(),
                                    Theme::signal_amber(),
                                ),
                                am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud => (
                                    "等待上传到 iCloud".to_string(),
                                    if Theme::is_light() {
                                        Color::rgb(0, 113, 164)
                                    } else {
                                        Color::rgba(148, 212, 255, 0.96)
                                    },
                                ),
                                _ => (
                                    "待同步".to_string(),
                                    if Theme::is_light() {
                                        Color::rgb(199, 24, 52)
                                    } else {
                                        Color::rgba(255, 148, 162, 0.96)
                                    },
                                ),
                            };
                            items.push(CtxMenuItem::StatusInfo {
                                label: status_lbl,
                                color: status_col,
                            });
                            items.push(CtxMenuItem::Divider);
                        }
                    }
                    items.push(CtxMenuItem::Action {
                        label: "下一首播放".to_string(),
                        action: UiAction::PlayNextTrack(tr.clone()),
                    });
                    if let Some(ref pkey) = pending_key {
                        items.push(CtxMenuItem::Action {
                            label: "重新同步".to_string(),
                            action: UiAction::RetrySyncSinglePendingTrack(pkey.clone()),
                        });
                    }
                    items.push(CtxMenuItem::Action {
                        label: "添加到播放列表".to_string(),
                        action: UiAction::ToggleContextPlaylistSubmenu,
                    });
                    if let Some(ref pkey) = pending_key {
                        let current_pl_id = match &self.route {
                            PageRoute::ContainerDetail { kind, id, .. }
                                if kind.contains("playlist") =>
                            {
                                let targets_cur = self
                                    .am_pending_sync
                                    .iter()
                                    .find(|e| e.id == *pkey)
                                    .is_some_and(|e| {
                                        e.target_playlists.iter().any(|(pid, _)| pid == id)
                                    });
                                if targets_cur { Some(id.clone()) } else { None }
                            }
                            _ => None,
                        };
                        if let Some(pid) = current_pl_id {
                            items.push(CtxMenuItem::Action {
                                label: "从播放列表中移除".to_string(),
                                action: UiAction::RemovePendingTrackFromPlaylist {
                                    entry_id: pkey.clone(),
                                    playlist_id: pid,
                                },
                            });
                        }
                        items.push(CtxMenuItem::Action {
                            label: "移除".to_string(),
                            action: UiAction::DeletePendingSyncEntry(pkey.clone()),
                        });
                    }
                } else {
                    if is_ne_in_am {
                        let st_col = if ne_acc.play == netease_api::NePlayAccess::Unavailable
                            && ne_acc.no_copyright
                        {
                            Theme::text_muted()
                        } else if ne_acc.requires_vip {
                            if Theme::is_light() {
                                Color::rgb(154, 96, 0)
                            } else {
                                Color::rgba(252, 214, 102, 0.96)
                            }
                        } else if Theme::is_light() {
                            Color::rgb(199, 24, 52)
                        } else {
                            Color::rgba(248, 128, 128, 0.95)
                        };
                        items.push(CtxMenuItem::StatusInfo {
                            label: ne_acc.detail_summary().to_string(),
                            color: st_col,
                        });
                        items.push(CtxMenuItem::Divider);
                    }
                    let is_local_track = tr.id.starts_with("local:")
                        || tr.id.starts_with("webdav:")
                        || tr.id.starts_with("subsonic:");
                    if !is_pending_sync && self.is_netease_track(&tr.id, tr.kind.as_deref(), false) {
                        let liked = self.is_netease_song_liked(&tr.id);
                        let use_star = self.settings.use_star_like_icon;
                        items.push(CtxMenuItem::Action {
                            label: match (use_star, liked) {
                                (true, true) => "取消收藏",
                                (true, false) => "收藏",
                                (false, true) => "取消喜欢",
                                (false, false) => "喜欢",
                            }
                            .to_string(),
                            action: UiAction::ToggleTrackFavorite(tr.clone()),
                        });
                    } else if !is_pending_sync
                        && !is_local_track
                        && self.settings.playback_backend.is_apple_music()
                        && !Self::is_foreign_am_track_id(tr.id.trim())
                        && !tr.id.trim().is_empty()
                    {
                        let liked = self.is_am_song_favorited(tr);
                        items.push(CtxMenuItem::Action {
                            label: if liked { "取消收藏" } else { "收藏" }.to_string(),
                            action: UiAction::ToggleTrackFavorite(tr.clone()),
                        });
                    }
                    if self.can_queue(tr) {
                        items.push(CtxMenuItem::Action {
                            label: "下一首播放".to_string(),
                            action: UiAction::PlayNextTrack(tr.clone()),
                        });
                    }
                    if self.is_track_downloadable(tr) {
                        items.push(CtxMenuItem::Action {
                            label: "下载歌曲".to_string(),
                            action: UiAction::DownloadTrack(tr.clone()),
                        });
                    }
                    if tr.id.starts_with("local:") {
                        items.push(CtxMenuItem::Action {
                            label: "在资源管理器中显示".to_string(),
                            action: UiAction::RevealLocalTrackInExplorer(tr.id.clone()),
                        });
                        if !tr.id.contains("#cue:") {
                            items.push(CtxMenuItem::Action {
                                label: "编辑元数据…".to_string(),
                                action: UiAction::OpenMetadataEditor(Box::new(tr.clone())),
                            });
                        }
                    }
                    if is_local_track {
                        items.push(CtxMenuItem::Action {
                            label: "重新匹配封面".to_string(),
                            action: UiAction::RematchLocalTrackCover(tr.clone()),
                        });
                        items.push(CtxMenuItem::Action {
                            label: "重新匹配歌词".to_string(),
                            action: UiAction::RematchLocalTrackLyrics(tr.clone()),
                        });
                        if tr.id.starts_with("local:") && !tr.id.contains("#cue:") {
                            items.push(CtxMenuItem::Action {
                                label: "写入音频标签".to_string(),
                                action: UiAction::WriteLocalTrackTags(tr.clone()),
                            });
                        }
                    }
                    if is_ne_in_am {
                        items.push(CtxMenuItem::Action {
                            label: "上传到 Apple Music".to_string(),
                            action: UiAction::ImportTrackToAmLibrary {
                                track: tr.clone(),
                                target_playlist: None,
                            },
                        });
                    }
                    let mut removed_via_liked_playlist = false;
                    if let PageRoute::ContainerDetail {
                        ref kind,
                        ref id,
                        ref title_hint,
                    } = self.route
                    {
                        if local_media::is_user_playlist_id(id)
                            && self.detail_tracks_contain(&tr.id)
                        {
                            items.push(CtxMenuItem::Action {
                                label: "从播放列表中移除".to_string(),
                                action: UiAction::LocalPlaylist(LocalPlaylistAction::RemoveTrack {
                                    playlist_id: id.clone(),
                                    track_id: tr.id.clone(),
                                }),
                            });
                        } else if !local_media::is_user_playlist_id(id)
                            && !am_import::is_virtual_playlist_id(id)
                            && self.detail_tracks_contain(&tr.id)
                            && self.can_remove_track_from_playlist(kind, id, &tr.id)
                        {
                            if matches!(kind.as_str(), "ne-liked" | "qq-liked" | "sp-liked")
                                || matches!(id.as_str(), "liked" | "201")
                            {
                                removed_via_liked_playlist = true;
                            }
                            let pl_name = self
                                .detail_data
                                .as_ref()
                                .filter(|d| d.id == *id)
                                .map(|d| d.title.clone())
                                .unwrap_or_else(|| title_hint.clone());
                            items.push(CtxMenuItem::Action {
                                label: "从播放列表中移除".to_string(),
                                action: UiAction::RemoveTrackFromPlaylist {
                                    playlist_id: id.clone(),
                                    playlist_kind: kind.clone(),
                                    playlist_name: pl_name,
                                    track: tr.clone(),
                                },
                            });
                        }
                    }
                    items.push(CtxMenuItem::Action {
                        label: "添加到播放列表".to_string(),
                        action: UiAction::ToggleContextPlaylistSubmenu,
                    });
                    let eff_id = tr.effective_adam_id();
                    if !removed_via_liked_playlist && self.can_remove_song_from_library(&tr.id) {
                        items.push(CtxMenuItem::Action {
                            label: "从资料库移除".to_string(),
                            action: UiAction::RemoveSongFromLibrary {
                                id: tr.id.clone(),
                                title: tr.name.clone(),
                            },
                        });
                    } else if !is_ne_in_am
                        && !eff_id.is_empty()
                        && !is_non_am_track_id(&eff_id)
                        && !is_non_am_track_id(&tr.id)
                        && self.settings.playback_backend.is_apple_music()
                    {
                        items.push(CtxMenuItem::Action {
                            label: "添加到资料库".to_string(),
                            action: UiAction::AddSongToLibrary(eff_id),
                        });
                    }
                    // Even when a track in an `am-virtual:*` virtual playlist is already `VerifiedSynced`
                    // (e.g. a matched Apple Music track), still offer 「移出虚拟歌单」!
                    if let Some(ref pkey) = pending_key {
                        if let PageRoute::ContainerDetail { ref id, .. } = self.route {
                            if am_import::is_virtual_playlist_id(id)
                                && matched_pending_entry.is_some_and(|e| {
                                    e.target_playlists.iter().any(|(pid, _)| pid == id)
                                })
                            {
                                items.push(CtxMenuItem::Action {
                                    label: "从播放列表中移除".to_string(),
                                    action: UiAction::RemovePendingTrackFromPlaylist {
                                        entry_id: pkey.clone(),
                                        playlist_id: id.clone(),
                                    },
                                });
                            }
                        }
                    }
                }
                let parsed_artists =
                    backends::split_artist_names(&tr.artist_name, Some(&tr.name));
                if parsed_artists.len() == 1 {
                    let a = parsed_artists[0].clone();
                    items.push(CtxMenuItem::Action {
                        label: format!("前往艺人 · {a}"),
                        action: UiAction::GoToArtistExact(a),
                    });
                } else if parsed_artists.len() >= 2 {
                    let count = parsed_artists.len();
                    artist_submenu_items = parsed_artists;
                    items.push(CtxMenuItem::Action {
                        label: format!("前往艺人 ({count} 位)"),
                        action: UiAction::ToggleContextArtistSubmenu,
                    });
                }
                if !tr.album_name.trim().is_empty() {
                    items.push(CtxMenuItem::Action {
                        label: format!("前往专辑 · {}", tr.album_name),
                        action: UiAction::GoToAlbumByName {
                            album_name: tr.album_name.clone(),
                            artist_name: tr.artist_name.clone(),
                        },
                    });
                }
            }
            ContextMenuTarget::Container {
                kind,
                id,
                title,
                subtitle,
                tracks,
                ..
            } => {
                let is_artist = is_artist_media_kind(kind);
                let is_album = kind.contains("album");
                let is_virtual_pl = kind == "am-virtual-playlist"
                    || am_import::is_virtual_playlist_id(id);
                let (has_releases, has_release_years) = self
                    .detail_data
                    .as_ref()
                    .filter(|d| d.id == *id && d.kind == *kind)
                    .map(|d| {
                        let any_rel =
                            !d.release_sections.is_empty() || !d.related_albums.is_empty();
                        let any_yr = d
                            .release_sections
                            .iter()
                            .flat_map(|s| s.items.iter())
                            .chain(d.related_albums.iter())
                            .any(|c| extract_media_card_year(c).is_some());
                        (any_rel, any_yr)
                    })
                    .unwrap_or((false, false));
                let can_sort = !tracks.is_empty() || (is_artist && has_releases);
                if can_sort {
                    let sm = self.detail_sort_mode;
                    let default_lbl = if is_album {
                        "专辑顺序"
                    } else if is_artist {
                        "默认排序"
                    } else {
                        "播放列表顺序"
                    };
                    let mut fields: Vec<(DetailSortField, &str)> = vec![
                        (DetailSortField::Default, default_lbl),
                        (DetailSortField::Title, "标题"),
                    ];
                    if is_artist && has_release_years {
                        fields.push((DetailSortField::Year, "年份"));
                    }
                    if !is_artist {
                        fields.push((DetailSortField::Artist, "艺人"));
                    }
                    if !is_album {
                        fields.push((DetailSortField::Album, "专辑"));
                    }
                    if !tracks.is_empty() {
                        fields.push((DetailSortField::Duration, "时长"));
                    }
                    for (field, lbl) in fields {
                        sort_submenu_items.push(CascadingSubmenuItem::Option {
                            label: lbl.to_string(),
                            action: UiAction::SetDetailSortField(field),
                            selected: sm.field == field,
                        });
                    }
                    sort_submenu_items.push(CascadingSubmenuItem::Divider);
                    sort_submenu_items.push(CascadingSubmenuItem::Option {
                        label: "升序".to_string(),
                        action: UiAction::SetDetailSortDescending(false),
                        selected: !sm.descending,
                    });
                    sort_submenu_items.push(CascadingSubmenuItem::Option {
                        label: "降序".to_string(),
                        action: UiAction::SetDetailSortDescending(true),
                        selected: sm.descending,
                    });
                }
                if !tracks.is_empty() {
                    items.push(CtxMenuItem::Action {
                        label: "播放".to_string(),
                        action: UiAction::PlayDetailTracks {
                            start_index: 0,
                            shuffle: false,
                        },
                    });
                    items.push(CtxMenuItem::Action {
                        label: "随机播放".to_string(),
                        action: UiAction::PlayDetailTracks {
                            start_index: 0,
                            shuffle: true,
                        },
                    });
                    if !is_artist {
                        items.push(CtxMenuItem::Action {
                            label: "插播到下一首（实验性）".to_string(),
                            action: UiAction::QueueNextContainerTracks {
                                title: title.clone(),
                                tracks: std::sync::Arc::clone(tracks),
                            },
                        });
                    }
                }
                if can_sort {
                    if !tracks.is_empty() {
                        items.push(CtxMenuItem::Divider);
                    }
                    items.push(CtxMenuItem::Action {
                        label: "排序方式".to_string(),
                        action: UiAction::ToggleContextSortSubmenu,
                    });
                }
                if !tracks.is_empty() && !is_artist {
                    items.push(CtxMenuItem::Divider);
                    items.push(CtxMenuItem::Action {
                        label: "复制到其他平台…".to_string(),
                        action: UiAction::OpenPlaylistTransferModal,
                    });
                    items.push(CtxMenuItem::Action {
                        label: "导出播放列表…".to_string(),
                        action: UiAction::ExportCurrentDetailJson,
                    });
                }
                if is_virtual_pl {
                    items.push(CtxMenuItem::Action {
                        label: "删除播放列表".to_string(),
                        action: UiAction::DeleteVirtualPlaylist(id.clone()),
                    });
                } else if local_media::is_user_playlist_id(id) {
                    items.extend(local_playlist_menu_items(id));
                } else if self.can_remove_container_from_library(kind, id) {
                    items.push(CtxMenuItem::Action {
                        label: "从资料库移除".to_string(),
                        action: UiAction::AskBefore(Box::new(UiAction::RemoveContainerFromLibrary {
                            kind: kind.clone(),
                            id: id.clone(),
                            title: title.clone(),
                        })),
                    });
                } else if !kind.starts_with("library-")
                    && !kind.starts_with("local-")
                    && !kind.starts_with("webdav-")
                    && !kind.starts_with("subsonic-")
                    && kind != bilibili_api::BILI_HIRES_KIND
                    && !is_artist
                {
                    items.push(CtxMenuItem::Action {
                        label: "添加到资料库".to_string(),
                        action: UiAction::AddContainerToLibrary {
                            kind: kind.clone(),
                            id: id.clone(),
                        },
                    });
                }
                if kind.contains("album") {
                    let artist_seg = album_subtitle_artist_segment(subtitle);
                    let parsed_artists = if artist_seg.is_empty() {
                        Vec::new()
                    } else {
                        backends::split_artist_names(artist_seg, None)
                    };
                    if parsed_artists.len() == 1 {
                        let a = parsed_artists[0].clone();
                        items.push(CtxMenuItem::Action {
                            label: format!("前往艺人 · {a}"),
                            action: UiAction::GoToArtistExact(a),
                        });
                    } else if parsed_artists.len() >= 2 {
                        let count = parsed_artists.len();
                        artist_submenu_items = parsed_artists;
                        items.push(CtxMenuItem::Action {
                            label: format!("前往艺人 ({count} 位)"),
                            action: UiAction::ToggleContextArtistSubmenu,
                        });
                    }
                }
            }
            ContextMenuTarget::PlaylistCard { backend, card } => {
                let is_virtual_pl = card.kind == "am-virtual-playlist"
                    || am_import::is_virtual_playlist_id(&card.id);
                let is_artist = is_artist_media_kind(&card.kind);
                let is_playlist = is_exportable_playlist_kind(&card.kind) || is_virtual_pl;
                let open_label = if is_artist {
                    "打开艺人"
                } else if is_playlist {
                    "打开播放列表"
                } else if card.kind.contains("album") {
                    "打开专辑"
                } else {
                    "打开"
                };
                let route = PageRoute::ContainerDetail {
                    kind: card.kind.clone(),
                    id: card.id.clone(),
                    title_hint: card.title.clone(),
                };
                items.push(CtxMenuItem::Action {
                    label: open_label.to_string(),
                    action: if self.minimal_mode {
                        UiAction::MinimalOpenRoute(route)
                    } else {
                        UiAction::Navigate(route)
                    },
                });
                if !is_artist {
                    items.push(CtxMenuItem::Action {
                        label: "播放".to_string(),
                        action: UiAction::PlayContainer {
                            kind: card.kind.clone(),
                            id: card.id.clone(),
                            shuffle: false,
                        },
                    });
                    items.push(CtxMenuItem::Action {
                        label: "随机播放".to_string(),
                        action: UiAction::PlayContainer {
                            kind: card.kind.clone(),
                            id: card.id.clone(),
                            shuffle: true,
                        },
                    });
                    if !matches!(
                        card.kind.as_str(),
                        "ne-station" | "qq-radio" | "kg-fm" | "bili-radio" | "sp-radio" | "stations" | "station"
                    ) {
                        items.push(CtxMenuItem::Action {
                            label: "插播到下一首（实验性）".to_string(),
                            action: UiAction::QueueNextContainer {
                                kind: card.kind.clone(),
                                id: card.id.clone(),
                                title_hint: card.title.clone(),
                            },
                        });
                    }
                }
                if self.can_remove_container_from_library(&card.kind, &card.id) {
                    items.push(CtxMenuItem::Action {
                        label: "从资料库移除".to_string(),
                        action: UiAction::AskBefore(Box::new(UiAction::RemoveContainerFromLibrary {
                            kind: card.kind.clone(),
                            id: card.id.clone(),
                            title: card.title.clone(),
                        })),
                    });
                } else if matches!(card.kind.as_str(), "albums" | "playlists") {
                    items.push(CtxMenuItem::Action {
                        label: "添加到资料库".to_string(),
                        action: UiAction::AddContainerToLibrary {
                            kind: card.kind.clone(),
                            id: card.id.clone(),
                        },
                    });
                }
                if is_playlist {
                    items.push(CtxMenuItem::Divider);
                    items.push(CtxMenuItem::Action {
                        label: "导出播放列表…".to_string(),
                        action: UiAction::ExportPlaylistCardJson {
                            backend: *backend,
                            card: card.clone(),
                        },
                    });
                }
                if is_virtual_pl {
                    items.push(CtxMenuItem::Action {
                        label: "删除播放列表".to_string(),
                        action: UiAction::DeleteVirtualPlaylist(card.id.clone()),
                    });
                }
                if local_media::is_user_playlist_id(&card.id) {
                    items.extend(local_playlist_menu_items(&card.id));
                }
            }
            ContextMenuTarget::NowPlaying => {
                let np_tr = AgentTrackInput {
                    id: self.smtc.adam_id.clone().unwrap_or_default(),
                    catalog_id: self.smtc.adam_id.clone(),
                    kind: None,
                    name: self.smtc.title.clone(),
                    artist_name: self.smtc.artist.clone(),
                    album_name: self.smtc.album.clone(),
                    duration_sec: self.smtc.duration_sec,
                    artwork_url: self.smtc.artwork_url.clone(),
                    audio_traits: Vec::new(),
                };
                if !np_tr.id.is_empty() {
                    playlist_track_opt = Some(np_tr);
                }
                let has_track = !self.smtc.title.trim().is_empty();
                {
                    let album_clean = self.smtc.album.trim();
                    let parsed_artists = if self.smtc.artist.trim().is_empty() {
                        Vec::new()
                    } else {
                        backends::split_artist_names(&self.smtc.artist, Some(&self.smtc.title))
                    };
                    if !album_clean.is_empty() {
                        goto_submenu_items.push(CascadingSubmenuItem::IconOption {
                            icon: SfIcon::Albums,
                            label: format!("前往专辑 · {album_clean}"),
                            action: UiAction::GoToAlbumByName {
                                album_name: self.smtc.album.clone(),
                                artist_name: self.smtc.artist.clone(),
                            },
                            selected: false,
                            toggle_state: None,
                            disabled: false,
                            chevron: None,
                        });
                    }
                    if !album_clean.is_empty() && !parsed_artists.is_empty() {
                        goto_submenu_items.push(CascadingSubmenuItem::Divider);
                    }
                    if parsed_artists.len() == 1 {
                        let a = parsed_artists[0].clone();
                        goto_submenu_items.push(CascadingSubmenuItem::IconOption {
                            icon: SfIcon::Mic,
                            label: format!("前往艺人 · {a}"),
                            action: UiAction::GoToArtistExact(a),
                            selected: false,
                            toggle_state: None,
                            disabled: false,
                            chevron: None,
                        });
                    } else if parsed_artists.len() <= 10 {
                        for a in parsed_artists {
                            goto_submenu_items.push(CascadingSubmenuItem::Named {
                                icon: SfIcon::Mic,
                                label: a.clone(),
                                action: UiAction::GoToArtistExact(a),
                            });
                        }
                    } else {
                        let count = parsed_artists.len();
                        goto_submenu_items.push(CascadingSubmenuItem::IconOption {
                            icon: SfIcon::Mic,
                            label: format!("前往艺人 ({count} 位)"),
                            action: UiAction::ToggleContextGotoArtistsExpanded,
                            selected: false,
                            toggle_state: None,
                            disabled: false,
                            chevron: Some(cm.goto_artists_expanded),
                        });
                        if cm.goto_artists_expanded {
                            for a in parsed_artists {
                                goto_submenu_items.push(CascadingSubmenuItem::Named {
                                    icon: SfIcon::Mic,
                                    label: a.clone(),
                                    action: UiAction::GoToArtistExact(a),
                                });
                            }
                        }
                    }
                    if !goto_submenu_items.is_empty() {
                        goto_submenu_items.push(CascadingSubmenuItem::Divider);
                    }
                    let pl_label = match self.playing_source_playlist.as_ref() {
                        Some((_, _, title, _)) if !title.trim().is_empty() => {
                            format!("前往播放列表 · {}", title.trim())
                        }
                        _ => "前往播放列表".to_string(),
                    };
                    goto_submenu_items.push(CascadingSubmenuItem::IconOption {
                        icon: SfIcon::PlaylistNote,
                        label: pl_label,
                        action: UiAction::GoToPlayingSourcePlaylist,
                        selected: false,
                        toggle_state: None,
                        disabled: false,
                        chevron: None,
                    });
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Share,
                        label: "前往".to_string(),
                        action: Some(UiAction::ToggleContextGotoSubmenu),
                        accent: false,
                        toggle_state: None,
                        disabled: false,
                    });
                }
                let np_is_local = self.smtc.adam_id.as_deref().is_some_and(|id| {
                    id.starts_with("local:")
                        || id.starts_with("webdav:")
                        || id.starts_with("subsonic:")
                });
                if let Some(aid) = self.smtc.adam_id.clone().filter(|s| s.starts_with("local:")) {
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Folder,
                        label: "在资源管理器中显示".to_string(),
                        action: Some(UiAction::RevealLocalTrackInExplorer(aid.clone())),
                        accent: false,
                        toggle_state: None,
                        disabled: false,
                    });
                    if !aid.contains("#cue:") {
                        let edit_tr = self
                            .local_songs
                            .iter()
                            .find(|t| t.id == aid)
                            .cloned()
                            .unwrap_or_else(|| AgentTrackInput {
                                id: aid,
                                name: self.smtc.title.clone(),
                                artist_name: self.smtc.artist.clone(),
                                album_name: self.smtc.album.clone(),
                                duration_sec: self.smtc.duration_sec.max(0.0),
                                artwork_url: self.smtc.artwork_url.clone(),
                                ..Default::default()
                            });
                        items.push(CtxMenuItem::IconAction {
                            icon: SfIcon::MusicNote,
                            label: "编辑元数据…".to_string(),
                            action: Some(UiAction::OpenMetadataEditor(Box::new(edit_tr))),
                            accent: false,
                            toggle_state: None,
                            disabled: false,
                        });
                    }
                }
                if np_is_local {
                    if let Some(aid) = self.smtc.adam_id.clone() {
                        let rem_tr = self
                            .local_songs
                            .iter()
                            .find(|t| t.id == aid)
                            .cloned()
                            .unwrap_or_else(|| AgentTrackInput {
                                id: aid,
                                name: self.smtc.title.clone(),
                                artist_name: self.smtc.artist.clone(),
                                album_name: self.smtc.album.clone(),
                                duration_sec: self.smtc.duration_sec.max(0.0),
                                artwork_url: self.smtc.artwork_url.clone(),
                                ..Default::default()
                            });
                        items.push(CtxMenuItem::IconAction {
                            icon: SfIcon::Refresh,
                            label: "重新匹配封面".to_string(),
                            action: Some(UiAction::RematchLocalTrackCover(rem_tr)),
                            accent: false,
                            toggle_state: None,
                            disabled: false,
                        });
                        }
                }
                let np_remove_lib_aid = self.smtc.adam_id.clone().filter(|aid| {
                    !aid.is_empty() && self.can_remove_song_from_library(aid)
                });
                add_to_lib_aid = self.smtc.adam_id.clone().filter(|aid| {
                    !aid.is_empty()
                        && !self.can_remove_song_from_library(aid)
                        && self.settings.playback_backend.is_apple_music()
                        && !is_non_am_track_id(aid)
                });
                if self.can_like_current_netease_or_am_track()
                    && !self.effective_playing_backend().is_apple_music()
                {
                    let be = self.effective_playing_backend();
                    let liked = self.is_current_track_liked();
                    let use_star = be.is_apple_music() || self.settings.use_star_like_icon;
                    let icon = self.favorite_icon_for_backend(be, liked);
                    let label = match (use_star, liked) {
                        (true, true) => "取消收藏",
                        (true, false) => "收藏",
                        (false, true) => "取消喜欢",
                        (false, false) => "喜欢",
                    }
                    .to_string();
                    items.push(CtxMenuItem::IconAction {
                        icon,
                        label,
                        action: Some(UiAction::LikeCurrentTrack),
                        accent: liked,
                        toggle_state: None,
                        disabled: false,
                    });
                }
                if let Some(ref tr) = playlist_track_opt {
                    if self.is_track_downloadable(tr) {
                        items.push(CtxMenuItem::IconAction {
                            icon: SfIcon::DownloadCircle,
                            label: "下载歌曲".to_string(),
                            action: Some(UiAction::DownloadTrack(tr.clone())),
                            accent: false,
                            toggle_state: None,
                            disabled: false,
                        });
                        }
                }
                let am_folded_fav = self.effective_playing_backend().is_apple_music()
                    && self.can_like_current_netease_or_am_track();
                if playlist_track_opt.is_some() || add_to_lib_aid.is_some() || am_folded_fav {
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::PlaylistNote,
                        label: "添加到…".to_string(),
                        action: Some(UiAction::ToggleContextPlaylistSubmenu),
                        accent: false,
                        toggle_state: None,
                        disabled: false,
                    });
                }
                if let Some(aid) = np_remove_lib_aid {
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Trash,
                        label: "从资料库移除".to_string(),
                        action: Some(UiAction::RemoveSongFromLibrary {
                            id: aid,
                            title: self.smtc.title.clone(),
                        }),
                        accent: true,
                        toggle_state: None,
                        disabled: false,
                    });
                }
                items.push(CtxMenuItem::Divider);

                // Group 2: Folded Lyrics submenu (includes timing offset at top)
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::LyricsBubble,
                    label: "歌词".to_string(),
                    action: Some(UiAction::ToggleContextLyricsSubmenu),
                    accent: false,
                    toggle_state: None,
                    disabled: false,
                });
                lyrics_submenu_items.push(CascadingSubmenuItem::LyricsOffsetStepper);
                lyrics_submenu_items.push(CascadingSubmenuItem::Divider);
                lyrics_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Refresh,
                    label: "重新匹配歌词".to_string(),
                    action: UiAction::RematchCurrentLyrics,
                    selected: false,
                    toggle_state: None,
                    disabled: !has_track,
                    chevron: None,
                });
                lyrics_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Folder,
                    label: "导入歌词…".to_string(),
                    action: UiAction::ImportLocalLyricsFromMenu,
                    selected: false,
                    toggle_state: None,
                    disabled: false,
                    chevron: None,
                });
                lyrics_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::LyricsBubble,
                    label: "桌面悬浮歌词".to_string(),
                    action: UiAction::ToggleDesktopLyrics,
                    selected: self.settings.desktop_lyrics_enabled,
                    toggle_state: Some(self.settings.desktop_lyrics_enabled),
                    disabled: false,
                    chevron: None,
                });
                if self.settings.desktop_lyrics_enabled && self.settings.desktop_lyrics_locked {
                    lyrics_submenu_items.push(CascadingSubmenuItem::IconOption {
                        icon: SfIcon::Check,
                        label: "解锁桌面歌词".to_string(),
                        action: UiAction::SetDesktopLyricsLocked(false),
                        selected: false,
                        toggle_state: None,
                        disabled: false,
                        chevron: None,
                    });
                }
                lyrics_submenu_items.push(CascadingSubmenuItem::Divider);
                lyrics_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::LyricsBubble,
                    label: format!("歌词来源：{}", self.lyrics_view.source_pref.label()),
                    action: UiAction::ToggleContextLyricsSourceExpanded,
                    selected: false,
                    toggle_state: None,
                    disabled: false,
                    chevron: Some(cm.lyrics_source_expanded),
                });
                if cm.lyrics_source_expanded {
                    if let Some(actual) = self
                        .current_lyrics
                        .as_ref()
                        .map(|l| l.source_name.trim())
                        .filter(|s| !s.is_empty())
                    {
                        lyrics_submenu_items.push(CascadingSubmenuItem::PrefixNote {
                            prefix: "当前匹配：",
                            value: actual.to_string(),
                        });
                    }
                    for pref in crate::lyrics::LyricsSourcePref::ALL {
                        lyrics_submenu_items.push(CascadingSubmenuItem::Option {
                            label: pref.label().to_string(),
                            action: UiAction::SelectLyricsSourceFromMenu(*pref),
                            selected: self.lyrics_view.source_pref == *pref,
                        });
                    }
                }
                items.push(CtxMenuItem::Divider);

                // Group 3: Core quick toggles + compact collapsible Display & Appearance drawer
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::ExpandWindow,
                    label: "左侧放大显示".to_string(),
                    action: Some(UiAction::ToggleLyricsLeftEnlarged),
                    accent: false,
                    toggle_state: Some(self.settings.lyrics_left_enlarged),
                    disabled: false,
                });
                if self.is_am_exclusive_ui_eligible() {
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Speaker,
                        label: "WASAPI 独占输出".to_string(),
                        action: Some(UiAction::ToggleAmExclusiveMode),
                        accent: false,
                        toggle_state: Some(self.settings.am_exclusive_enabled),
                        disabled: false,
                    });
                    if self.settings.am_exclusive_enabled
                        || !self.am_exclusive_status.last_error_text.trim().is_empty()
                    {
                        let (st_lbl, st_col) = self.am_exclusive_status_summary();
                        items.push(CtxMenuItem::StatusInfo {
                            label: st_lbl,
                            color: st_col,
                        });
                    }
                } else if self.is_local_bitperfect_ui_eligible() {
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Speaker,
                        label: "无损直通".to_string(),
                        action: Some(UiAction::ToggleLocalBitPerfect),
                        accent: false,
                        toggle_state: Some(self.settings.local_bitperfect_enabled),
                        disabled: false,
                    });
                    if self.settings.local_bitperfect_enabled
                        || crate::native_player::is_dolby_exclusive_active()
                    {
                        let (st_lbl, st_col) = self.local_bitperfect_status_summary();
                        if !st_lbl.is_empty() {
                            items.push(CtxMenuItem::StatusInfo {
                                label: st_lbl,
                                color: st_col,
                            });
                        }
                    }
                }
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::SparklesOutline,
                    label: crate::i18n::ui_label("显示").into_owned(),
                    action: Some(UiAction::ToggleContextDisplaySubmenu),
                    accent: false,
                    toggle_state: None,
                    disabled: false,
                });
                let cur_style = self.settings.lyrics_backdrop_style;
                let cfg = self.settings.lyrics_backdrop.clamped();
                let is_blossom = cur_style == LyricsBackdropStyle::Blossom;
                let is_lightweight = cur_style == LyricsBackdropStyle::Lightweight;
                let style_cycle_lbl = match cur_style {
                    LyricsBackdropStyle::Blossom => "背景样式：封面流光",
                    LyricsBackdropStyle::Lightweight => "背景样式：轻量背景",
                    LyricsBackdropStyle::Latent => "背景样式：像素矩阵",
                };
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::SparklesOutline,
                    label: style_cycle_lbl.to_string(),
                    action: UiAction::CycleLyricsBackdropStyle,
                    selected: false,
                    toggle_state: None,
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Layers,
                    label: "轻量背景".to_string(),
                    action: UiAction::ToggleLyricsLightweightBackdrop,
                    selected: is_lightweight,
                    toggle_state: Some(is_lightweight),
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Visualizer,
                    label: "音频律动".to_string(),
                    action: UiAction::ToggleLyricsBackdropAudio,
                    selected: cfg.audio_reactivity,
                    toggle_state: Some(cfg.audio_reactivity),
                    disabled: is_lightweight,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::Divider);
                let preset_cycle_lbl = match cfg.mesh_preset {
                    0 => "网格预设：自动",
                    1 => "网格预设：P1",
                    2 => "网格预设：P2",
                    3 => "网格预设：P3",
                    4 => "网格预设：P4",
                    _ => "网格预设：P5",
                };
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::SparklesOutline,
                    label: "复古横屏风格".to_string(),
                    action: UiAction::ToggleLyricsBackdropRetro,
                    selected: cfg.retro_style,
                    toggle_state: Some(cfg.retro_style),
                    disabled: !is_blossom,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Layers,
                    label: preset_cycle_lbl.to_string(),
                    action: UiAction::CycleLyricsBackdropPreset,
                    selected: false,
                    toggle_state: None,
                    disabled: !is_blossom,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Refresh,
                    label: "恢复背景默认参数".to_string(),
                    action: UiAction::ResetLyricsBackdropDefaults,
                    selected: false,
                    toggle_state: None,
                    disabled: !is_blossom,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::Divider);
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::AlignCenter,
                    label: "歌词居中".to_string(),
                    action: UiAction::ToggleLyricsCenterAxis,
                    selected: self.settings.lyrics_center_axis,
                    toggle_state: Some(self.settings.lyrics_center_axis),
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::SparklesOutline,
                    label: "关闭歌词模糊".to_string(),
                    action: UiAction::ToggleLyricsDisableBlur,
                    selected: self.settings.lyrics_disable_blur,
                    toggle_state: Some(self.settings.lyrics_disable_blur),
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Translate,
                    label: "繁体歌词隐藏翻译".to_string(),
                    action: UiAction::ToggleLyricsAutoHideTradZhTranslation,
                    selected: self.settings.lyrics_auto_hide_trad_zh_translation,
                    toggle_state: Some(self.settings.lyrics_auto_hide_trad_zh_translation),
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: SfIcon::Monitor,
                    label: "沉浸模式".to_string(),
                    action: UiAction::ToggleLyricsImmersiveMode,
                    selected: self.settings.lyrics_immersive_mode,
                    toggle_state: Some(self.settings.lyrics_immersive_mode),
                    disabled: false,
                    chevron: None,
                });
                display_submenu_items.push(CascadingSubmenuItem::IconOption {
                    icon: if self.is_window_fullscreen {
                        SfIcon::FullscreenExit
                    } else {
                        SfIcon::FullscreenEnter
                    },
                    label: if self.is_window_fullscreen {
                        "退出全屏".to_string()
                    } else {
                        "进入全屏".to_string()
                    },
                    action: UiAction::ToggleFullscreen,
                    selected: self.is_window_fullscreen,
                    toggle_state: Some(self.is_window_fullscreen),
                    disabled: false,
                    chevron: None,
                });
                if cm.from_lyrics {
                    use crate::plugins::lyrics_canvas::list_available_engines_from_snapshot;
                    let safe_mode = self
                        .plugins_ui
                        .effective_safe_mode()
                        .bypass_third_party_plugins;
                    let effective = self.settings.lyrics_view_engine.effective_engine(safe_mode);
                    let opts =
                        list_available_engines_from_snapshot(&self.plugins_ui.plugins, safe_mode);
                    if opts.len() > 1 || !effective.is_builtin() {
                        display_submenu_items.push(CascadingSubmenuItem::Divider);
                        for opt in opts {
                            let selected = opt.engine == effective;
                            display_submenu_items.push(CascadingSubmenuItem::IconOption {
                                icon: SfIcon::Layers,
                                label: opt.menu_label(),
                                action: UiAction::SetLyricsViewEngine(opt.engine),
                                selected,
                                toggle_state: None,
                                disabled: false,
                                chevron: None,
                            });
                        }
                    }
                }
                // Group 4: Settings (mirrors LiquidGlassDeliverable bottom Settings row)
                items.push(CtxMenuItem::Divider);
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::Gear,
                    label: "设置".to_string(),
                    action: Some(UiAction::Navigate(PageRoute::Settings)),
                    accent: false,
                    toggle_state: None,
                    disabled: false,
                });
            }
            ContextMenuTarget::LyricsTranslate => {
                // As in Apple Music, what this song does not have is greyed out.
                let lines = self.current_lyrics.as_ref().map_or(&[][..], |l| &l.lines);
                let has_translation = lines.iter().any(|l| l.translation.is_some());
                let has_pronunciation = lines.iter().any(|l| l.romaji.is_some());
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::Translate,
                    label: "显示翻译".to_string(),
                    action: Some(UiAction::ToggleLyricsShowTranslation),
                    accent: false,
                    toggle_state: Some(self.lyrics_view.effective_show_translation()),
                    disabled: !has_translation,
                });
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::Phonetic,
                    label: "显示发音".to_string(),
                    action: Some(UiAction::ToggleLyricsShowRomaji),
                    accent: false,
                    toggle_state: Some(self.settings.lyrics_show_romaji),
                    disabled: !has_pronunciation,
                });
                if self.current_lyrics.as_ref().is_some_and(crate::furigana::is_japanese) {
                    crate::furigana::prepare_reader();
                    items.push(CtxMenuItem::IconAction {
                        icon: SfIcon::Ruby,
                        label: "显示假名".to_string(),
                        action: Some(UiAction::ToggleLyricsShowFurigana),
                        accent: false,
                        toggle_state: Some(self.settings.lyrics_show_furigana),
                        disabled: false,
                    });
                }
                items.push(CtxMenuItem::Divider);
                items.push(CtxMenuItem::IconAction {
                    icon: SfIcon::Gear,
                    label: "前往设置".to_string(),
                    action: Some(UiAction::OpenSettingsSubpage(
                        settings_nav::SettingsSectionId::Lyrics,
                    )),
                    accent: false,
                    toggle_state: None,
                    disabled: false,
                });
            }
            ContextMenuTarget::MinimalNowPlaying => {
                items.push(CtxMenuItem::Action {
                    label: "下一首".to_string(),
                    action: UiAction::NextTrack,
                });
                items.push(CtxMenuItem::Action {
                    label: "上一首".to_string(),
                    action: UiAction::PrevTrack,
                });
                items.push(CtxMenuItem::Divider);
                items.push(CtxMenuItem::Action {
                    label: "打开歌词".to_string(),
                    action: UiAction::ExitMinimalModeAndOpenLyrics,
                });
                items.push(CtxMenuItem::Action {
                    label: "退出极简模式".to_string(),
                    action: UiAction::ToggleMinimalMode,
                });
            }
        }

        if crate::plugins::bridge::has_extension_hooks() {
            let plugin_ctx = match &cm.target {
                ContextMenuTarget::Track(tr) => Some((
                    crate::plugins::js_host::PluginMenuTarget::Track,
                    serde_json::json!({
                        "id": tr.id,
                        "title": tr.name,
                        "artist": tr.artist_name,
                        "album": tr.album_name,
                        "duration_ms": (tr.duration_sec.max(0.0) * 1000.0).round() as u64,
                    }),
                )),
                ContextMenuTarget::PlaylistCard { card, .. } => Some((
                    crate::plugins::js_host::PluginMenuTarget::Playlist,
                    serde_json::json!({
                        "id": card.id,
                        "kind": card.kind,
                        "title": card.title,
                    }),
                )),
                ContextMenuTarget::Container {
                    kind, id, title, ..
                } => {
                    let target = if kind.contains("album") {
                        crate::plugins::js_host::PluginMenuTarget::Album
                    } else {
                        crate::plugins::js_host::PluginMenuTarget::Playlist
                    };
                    Some((
                        target,
                        serde_json::json!({
                            "id": id,
                            "kind": kind,
                            "title": title,
                        }),
                    ))
                }
                ContextMenuTarget::NowPlaying => Some((
                    crate::plugins::js_host::PluginMenuTarget::NowPlaying,
                    serde_json::json!({
                        "id": self.smtc.adam_id,
                        "title": self.smtc.title,
                        "artist": self.smtc.artist,
                        "album": self.smtc.album,
                        "is_playing": self.smtc.status == "Playing",
                    }),
                )),
                ContextMenuTarget::LyricsTranslate | ContextMenuTarget::MinimalNowPlaying => None,
            };
            if let Some((target, payload)) = plugin_ctx {
                let plugin_items = crate::plugins::bridge::cached_menu_items(target);
                if !plugin_items.is_empty() {
                    items.push(CtxMenuItem::Divider);
                    let payload_json = payload.to_string();
                    for pi in plugin_items {
                        items.push(CtxMenuItem::Action {
                            label: pi.label,
                            action: UiAction::PluginInvokeMenuAction {
                                plugin_id: pi.plugin_id,
                                action_id: pi.id,
                                target,
                                payload_json: payload_json.clone(),
                            },
                        });
                    }
                }
            }
        }

        // Song, album and playlist menus: one order for all of them, what deletes comes last.
        if !is_now_playing && !matches!(cm.target, ContextMenuTarget::MinimalNowPlaying) {
            let mut grouped: Vec<(u8, CtxMenuItem)> = items
                .drain(..)
                .filter_map(|item| match &item {
                    CtxMenuItem::Divider => None,
                    CtxMenuItem::Action { action, .. } => Some((menu_nav::group(action), item)),
                    _ => Some((0, item)),
                })
                .collect();
            grouped.sort_by_key(|(group, _)| *group);
            let mut last = None;
            for (group, item) in grouped {
                if last.is_some_and(|l| l != group) {
                    items.push(CtxMenuItem::Divider);
                }
                last = Some(group);
                items.push(item);
            }
        }

        let mut playlist_submenu_items: Vec<CascadingSubmenuItem> = Vec::new();
        let wants_playlists = cm.show_playlist_submenu
            || (cm.last_floating_submenu == 4 && !cm.has_floating_submenu());
        if wants_playlists {
            let mut target_playlists: Vec<CascadingSubmenuItem> = Vec::new();
            if let Some(track) = playlist_track_opt.as_ref() {
                let add_to = |icon: SfIcon, id: String, title: String, shown: String| {
                    CascadingSubmenuItem::Named {
                        icon,
                        label: shown,
                        action: UiAction::AddTrackToPlaylist {
                            playlist_id: id,
                            playlist_name: title,
                            track: track.clone(),
                        },
                    }
                };
                if ["local:", "webdav:", "subsonic:"].iter().any(|p| track.id.starts_with(p)) {
                    let new = "新建播放列表…";
                    target_playlists.push(add_to(
                        SfIcon::Plus,
                        NEW_LOCAL_PLAYLIST_ID.to_string(),
                        new.to_string(),
                        i18n::translate_ui_text(new).into_owned(),
                    ));
                    let own = Self::local_playlist_names();
                    if !own.is_empty() {
                        target_playlists.push(CascadingSubmenuItem::Divider);
                    }
                    target_playlists.extend(own.into_iter().map(|(id, title)| {
                        add_to(SfIcon::PlaylistNote, id, title.clone(), title)
                    }));
                } else {
                    target_playlists.extend(
                        Self::filter_writable_context_playlists(
                            self.settings.playback_backend,
                            self.sidebar_playlists_with_virtual(),
                        )
                        .into_iter()
                        .map(|pl| add_to(SfIcon::PlaylistNote, pl.id, pl.title.clone(), pl.title)),
                    );
                }
            }
            if matches!(cm.target, ContextMenuTarget::NowPlaying) {
                let mut added_head = false;
                if self.effective_playing_backend().is_apple_music()
                    && self.can_like_current_netease_or_am_track()
                {
                    let be = self.effective_playing_backend();
                    let liked = self.is_current_track_liked();
                    playlist_submenu_items.push(CascadingSubmenuItem::IconOption {
                        icon: self.favorite_icon_for_backend(be, liked),
                        label: if liked {
                            "取消收藏".to_string()
                        } else {
                            "添加到收藏".to_string()
                        },
                        action: UiAction::LikeCurrentTrack,
                        selected: liked,
                        toggle_state: None,
                        disabled: false,
                        chevron: None,
                    });
                    added_head = true;
                }
                if let Some(aid) = add_to_lib_aid.clone() {
                    playlist_submenu_items.push(CascadingSubmenuItem::IconOption {
                        icon: SfIcon::Plus,
                        label: "添加到资料库".to_string(),
                        action: UiAction::AddSongToLibrary(aid),
                        selected: false,
                        toggle_state: None,
                        disabled: false,
                        chevron: None,
                    });
                    added_head = true;
                }
                if added_head && !target_playlists.is_empty() {
                    playlist_submenu_items.push(CascadingSubmenuItem::Divider);
                }
            }
            playlist_submenu_items.extend(target_playlists);
            if playlist_submenu_items.is_empty() {
                playlist_submenu_items.push(CascadingSubmenuItem::Note("没有可添加的歌单，请先登录"));
            }
        }

        if sort_submenu_items.is_empty() {
            cm.show_sort_submenu = false;
        }
        if artist_submenu_items.len() < 2 {
            cm.show_artist_submenu = false;
        }
        if display_submenu_items.is_empty() {
            cm.show_display_submenu = false;
        }
        if playlist_track_opt.is_none() && add_to_lib_aid.is_none() {
            cm.show_playlist_submenu = false;
        }
        if lyrics_submenu_items.is_empty() {
            cm.show_lyrics_submenu = false;
        }
        if goto_submenu_items.is_empty() {
            cm.show_goto_submenu = false;
        }
        if cm.has_floating_submenu() {
            cm.last_floating_submenu = cm.floating_submenu();
        }

        let at_pointer = cm.is_at_pointer();
        let bottom_sheet = win_rect.w < Theme::COMPACT_WIDTH
            && !self.minimal_mode
            && !is_now_playing
            && !at_pointer;
        let icon_gutter = if items.iter().any(|it| {
            matches!(it, CtxMenuItem::Action { action, .. } if menu_nav::icon(action).is_some())
        }) {
            36.0f32
        } else {
            12.0f32
        };
        let has_marks = items
            .iter()
            .any(|it| matches!(it, CtxMenuItem::IconAction { toggle_state: Some(_), .. }));
        let mark_w = if has_marks { MENU_MARK_W } else { 0.0 };
        let base_menu_w = if bottom_sheet {
            win_rect.w - 24.0
        } else if is_now_playing {
            // Fixed popover width so long album names never stretch the Lyrics `•••` menu.
            if is_lyrics_translate {
                208.0f32
            } else {
                242.0f32
            }
        } else {
            let is_minimal = matches!(cm.target, ContextMenuTarget::MinimalNowPlaying);
            let mut widest = if is_minimal { 196.0f32 } else { 224.0f32 };
            for it in &items {
                let (label, size, around) = match it {
                    CtxMenuItem::Action { label, action } => {
                        let chevron = matches!(
                            action,
                            UiAction::ToggleContextPlaylistSubmenu
                                | UiAction::ToggleContextArtistSubmenu
                                | UiAction::ToggleContextSortSubmenu
                        );
                        (label, 13.0, icon_gutter + if chevron { 48.0 } else { 30.0 })
                    }
                    CtxMenuItem::StatusInfo { label, .. } => (label, 11.5, 42.0),
                    _ => continue,
                };
                let text = i18n::translate_ui_text(label);
                let w = r.measure_single_line_text_width(text.as_ref(), size, 500).ceil();
                widest = widest.max(w + around);
            }
            widest.min(if is_minimal { 240.0 } else { 320.0 })
        };
        let menu_w = base_menu_w
            .min((win_rect.w - 24.0).max(168.0))
            .min(win_rect.w.max(120.0));
        let row_h = if bottom_sheet {
            42.0
        } else {
            34.0f32
        };
        // A status line stands below its row, in the column of the text, and wraps.
        let info_x = if is_now_playing { 10.0 + mark_w + 36.0 } else { 8.0 + icon_gutter };
        let info_w = (menu_w - info_x - 22.0).max(60.0);
        let info_h_of = |r: &mut D2DRenderer, label: &str| {
            let text = i18n::translate_ui_text(label);
            r.measure_wrapped_text_height(text.as_ref(), info_w, 11.5, 500).ceil().max(16.0) + 10.0
        };
        let div_h = if is_now_playing { 12.0f32 } else { 9.0f32 };
        let items_h: f32 = items
            .iter()
            .map(|it| match it {
                CtxMenuItem::Action { .. } | CtxMenuItem::IconAction { .. } => row_h,
                CtxMenuItem::StatusInfo { label, .. } => info_h_of(r, label),
                CtxMenuItem::Divider => div_h,
            })
            .sum();
        let raw_menu_h = (if is_now_playing { 22.0 } else { 16.0 }) + items_h;
        let max_menu_h = (win_rect.h - if bottom_sheet { 72.0 } else { 28.0 }).max(140.0);
        let menu_h = raw_menu_h.min(max_menu_h);
        cm.max_scroll_y = (raw_menu_h - menu_h).max(0.0);
        cm.scroll_y = cm.scroll_y.clamp(0.0, cm.max_scroll_y);

        let (mut mx, other_x) = if at_pointer {
            (cm.anchor.x, cm.anchor.x - menu_w)
        } else {
            (cm.anchor.right() - menu_w, cm.anchor.x)
        };
        if mx < win_rect.x + 12.0 || (at_pointer && mx + menu_w > win_rect.right() - 12.0) {
            mx = other_x;
        }
        mx = mx.clamp(
            win_rect.x + 12.0,
            (win_rect.right() - menu_w - 12.0).max(win_rect.x + 12.0),
        );
        let gap_y = if at_pointer { 0.0 } else { 6.0 };
        let mut my = cm.anchor.bottom() + gap_y;
        if my + menu_h > win_rect.bottom() - 12.0 {
            let above = cm.anchor.y - menu_h - gap_y;
            if above >= win_rect.y + 12.0 {
                my = above;
            } else {
                my = (win_rect.bottom() - menu_h - 12.0).max(win_rect.y + 12.0);
            }
        }
        my = my.clamp(
            win_rect.y + 12.0,
            (win_rect.bottom() - menu_h - 12.0).max(win_rect.y + 12.0),
        );
        if bottom_sheet {
            my = win_rect.bottom() - menu_h - 12.0;
        }
        let live_anchor = self.resolve_live_context_menu_anchor(&cm);
        let use_blossom_top_left =
            is_now_playing && cm.from_lyrics && !is_lyrics_translate && !bottom_sheet;
        let computed_menu_r = if use_blossom_top_left {
            compute_blossom_top_left_placement(live_anchor, menu_w, menu_h, win_rect).1
        } else {
            RectF::new(mx, my, menu_w, menu_h)
        };
        let menu_r = if is_closing && cm.menu_rect.w > 10.0 && cm.menu_rect.h > 10.0 {
            cm.menu_rect
        } else {
            computed_menu_r
        };
        if !is_closing {
            cm.menu_rect = menu_r;
        }

        let hit_mark = self.hit_regions.len();
        if !is_closing {
            // Fullscreen click-outside catcher so clicking anywhere outside cleanly dismisses the menu
            self.hit_regions.push(HitRegion {
                rect: win_rect,
                action: UiAction::CloseContextMenu,
            });
            self.hit_regions.push(HitRegion {
                rect: menu_r,
                action: UiAction::SwallowClick,
            });
        }

        let popover_rad = r.menu_radius(if use_blossom_top_left {
            32.0
        } else if is_now_playing {
            28.0
        } else {
            24.0
        });
        let anchor_icon = if use_blossom_top_left {
            Some((SfIcon::MoreDots, Color::rgba(255, 255, 255, 0.94)))
        } else {
            None
        };
        let Some((morph_guard, settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::Context,
            !is_closing,
            menu_r,
            live_anchor,
            popover_rad,
            open_t,
            is_closing,
            self.menu_turns.context,
            anchor_icon,
        ) else {
            if cm.from_lyrics {
                r.set_light_mode(prev_r_light);
            }
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_context_menu = Some(cm);
            } else {
                self.context_menu = Some(cm);
            }
            return;
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            if !is_closing && !at_pointer {
                self.hit_regions.push(HitRegion {
                    rect: normalize_anchor_32(live_anchor, menu_r),
                    action: UiAction::CloseContextMenu,
                });
            }
            if cm.from_lyrics {
                r.set_light_mode(prev_r_light);
            }
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_context_menu = Some(cm);
            } else {
                self.context_menu = Some(cm);
            }
            return;
        }
        let clip_r = menu_r.inset(0.0, if is_now_playing { 8.0 } else { 4.0 });
        let clipped = cm.max_scroll_y > 0.5;
        let left_pad = if is_now_playing { 10.0 } else { 8.0 };
        let right_pad = if clipped { 14.0 } else if is_now_playing { 10.0 } else { 8.0 };
        if clipped {
            r.push_clip(clip_r);
        }
        let clip_hit = |rect: RectF| -> Option<RectF> {
            if !clipped {
                return Some(rect);
            }
            let y0 = rect.y.max(clip_r.y);
            let y1 = rect.bottom().min(clip_r.bottom());
            let h = y1 - y0;
            if h > 2.0 {
                Some(RectF::new(rect.x, y0, rect.w, h))
            } else {
                None
            }
        };

        cm.sort_row_rect = RectF::default();
        cm.artist_row_rect = RectF::default();
        cm.display_row_rect = RectF::default();
        cm.playlist_row_rect = RectF::default();
        cm.lyrics_row_rect = RectF::default();
        cm.goto_row_rect = RectF::default();
        self.menu_nav.view = clip_r;
        let mut cy = menu_r.y + (if is_now_playing { 11.0 } else { 8.0 }) - cm.scroll_y;
        for item in items {
            match item {
                CtxMenuItem::StatusInfo { label, color } => {
                    let info_h = info_h_of(r, &label);
                    if !clipped || (cy + info_h >= clip_r.y && cy <= clip_r.bottom()) {
                        r.draw_text(
                            &label,
                            RectF::new(menu_r.x + info_x, cy, info_w, info_h - 4.0),
                            11.5,
                            500,
                            color,
                            TextAlign::Left,
                            true,
                            info_h > 27.0,
                        );
                    }
                    cy += info_h;
                }
                CtxMenuItem::Divider => {
                    if !clipped || (cy + div_h >= clip_r.y && cy <= clip_r.bottom()) {
                        let inset_x = if is_now_playing { 20.0 } else { 14.0 };
                        let div_col = if is_now_playing {
                            if Theme::is_light() {
                                Color::rgba(0, 0, 0, 0.07)
                            } else {
                                Color::rgba(255, 255, 255, 0.08)
                            }
                        } else {
                            Theme::separator()
                        };
                        r.draw_line(
                            menu_r.x + inset_x,
                            cy + div_h * 0.5,
                            menu_r.right() - inset_x,
                            cy + div_h * 0.5,
                            div_col,
                            1.0,
                        );
                    }
                    cy += div_h;
                }
                CtxMenuItem::IconAction {
                    icon,
                    label: lbl,
                    action: act_opt,
                    accent,
                    toggle_state,
                    disabled,
                } => {
                    let is_pl_toggle =
                        matches!(act_opt, Some(UiAction::ToggleContextPlaylistSubmenu));
                    let is_artist_toggle =
                        matches!(act_opt, Some(UiAction::ToggleContextArtistSubmenu));
                    let is_display_toggle =
                        matches!(act_opt, Some(UiAction::ToggleContextDisplaySubmenu));
                    let is_lyrics_toggle =
                        matches!(act_opt, Some(UiAction::ToggleContextLyricsSubmenu));
                    let is_goto_toggle =
                        matches!(act_opt, Some(UiAction::ToggleContextGotoSubmenu));
                    let has_sub_chevron = is_artist_toggle
                        || is_display_toggle
                        || is_pl_toggle
                        || is_lyrics_toggle
                        || is_goto_toggle;
                    let submenu_open = (is_artist_toggle && cm.show_artist_submenu)
                        || (is_display_toggle && cm.show_display_submenu)
                        || (is_pl_toggle && cm.show_playlist_submenu)
                        || (is_lyrics_toggle && cm.show_lyrics_submenu)
                        || (is_goto_toggle && cm.show_goto_submenu);
                    let rr = RectF::new(
                        menu_r.x + left_pad,
                        cy,
                        (menu_r.w - left_pad - right_pad).max(60.0),
                        row_h - 2.0,
                    );
                    let rr_hit = if disabled { None } else { clip_hit(rr) };
                    if let Some(hr) = rr_hit {
                        if is_artist_toggle {
                            cm.artist_row_rect = hr;
                        } else if is_display_toggle {
                            cm.display_row_rect = hr;
                        } else if is_pl_toggle {
                            cm.playlist_row_rect = hr;
                        } else if is_lyrics_toggle {
                            cm.lyrics_row_rect = hr;
                        } else if is_goto_toggle {
                            cm.goto_row_rect = hr;
                        }
                    }
                    let under_pointer =
                        rr_hit.is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                    let hov = !disabled && self.menu_nav.next_is_hot(false, under_pointer);
                    let hov_t = self.eval_hover_alpha(
                        fnv1a_hover_key("ctx_lgd_row", &lbl),
                        hov || submenu_open,
                    );
                    if !disabled && hov_t > 0.005 {
                        let pill_col = if Theme::is_light() {
                            Color::rgba(0, 0, 0, 0.065 * hov_t)
                        } else {
                            Color::rgba(255, 255, 255, 0.10 * hov_t)
                        };
                        r.fill_menu_row(rr, pill_col);
                    }
                    let fg = if disabled {
                        Theme::text_primary().with_alpha(0.36)
                    } else if accent {
                        Theme::accent()
                    } else {
                        Theme::text_primary()
                    };
                    r.draw_icon(
                        icon,
                        RectF::new(rr.x + mark_w + 12.0, rr.center_y() - 7.5, 15.0, 15.0),
                        fg.with_alpha(if disabled { 0.34 } else { 0.86 }),
                    );
                    if toggle_state == Some(true) {
                        r.draw_menu_mark(rr, fg);
                    }
                    let right_reserve = if has_sub_chevron { 34.0 } else { 10.0 };
                    let text_x = mark_w + 36.0;
                    let text_r = RectF::new(
                        rr.x + text_x,
                        rr.y,
                        (rr.w - text_x - right_reserve).max(40.0),
                        rr.h,
                    );
                    r.draw_text(
                        &lbl,
                        text_r,
                        13.0,
                        500,
                        fg,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if has_sub_chevron {
                        r.draw_icon(
                            SfIcon::ChevronRight,
                            RectF::new(rr.right() - 22.0, rr.center_y() - 5.75, 11.5, 11.5),
                            if submenu_open || hov_t > 0.5 {
                                Theme::text_primary().with_alpha(0.90)
                            } else {
                                Theme::text_secondary().with_alpha(0.72)
                            },
                        );
                    }
                    if let Some(act) = act_opt.filter(|_| !disabled) {
                        self.menu_nav.rows.push(menu_nav::MenuRow {
                            rect: rr,
                            action: act.clone(),
                            label: i18n::translate_ui_text(&lbl).into_owned(),
                        });
                        if let Some(hr) = rr_hit {
                            self.hit_regions.push(HitRegion {
                                rect: hr,
                                // Already open because the pointer is on it: a click keeps it.
                                action: if submenu_open { UiAction::SwallowClick } else { act },
                            });
                        }
                    }
                    cy += row_h;
                }
                CtxMenuItem::Action {
                    label: lbl,
                    action: act,
                } => {
                    let sub_kind = match act {
                        UiAction::ToggleContextSortSubmenu => 1u8,
                        UiAction::ToggleContextArtistSubmenu => 2,
                        UiAction::ToggleContextPlaylistSubmenu => 4,
                        _ => 0,
                    };
                    let submenu_open = sub_kind != 0 && cm.floating_submenu() == sub_kind;
                    let rr = RectF::new(
                        menu_r.x + 8.0,
                        cy,
                        (menu_r.w - 8.0 - right_pad).max(60.0),
                        row_h - 2.0,
                    );
                    let rr_hit = clip_hit(rr);
                    if let Some(hr) = rr_hit {
                        match sub_kind {
                            1 => cm.sort_row_rect = hr,
                            2 => cm.artist_row_rect = hr,
                            4 => cm.playlist_row_rect = hr,
                            _ => {}
                        }
                    }
                    let under_pointer =
                        rr_hit.is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                    let hov = self.menu_nav.next_is_hot(false, under_pointer);
                    let hov_t = self.eval_hover_alpha(
                        fnv1a_hover_key("ctx_row", &lbl),
                        hov || submenu_open,
                    );
                    let destructive = menu_nav::is_destructive(&act);
                    if hov_t > 0.005 {
                        let pill_col = if destructive {
                            Theme::signal_red().with_alpha(0.14 * hov_t)
                        } else if Theme::is_light() {
                            Color::rgba(0, 0, 0, 0.065 * hov_t)
                        } else {
                            Color::rgba(255, 255, 255, 0.095 * hov_t)
                        };
                        r.fill_menu_row(rr, pill_col);
                    }
                    let fg = if destructive {
                        if Theme::is_light() {
                            Color::rgb(215, 0, 21)
                        } else {
                            Theme::signal_red()
                        }
                    } else {
                        Theme::text_primary()
                    };
                    if let Some(icon) = menu_nav::icon(&act) {
                        r.draw_icon(
                            icon,
                            RectF::new(rr.x + 12.0, rr.center_y() - 7.5, 15.0, 15.0),
                            fg.with_alpha(0.86),
                        );
                    }
                    let right_reserve = if sub_kind != 0 { 28.0 } else { 12.0 };
                    r.draw_text(
                        &lbl,
                        RectF::new(
                            rr.x + icon_gutter,
                            rr.y,
                            (rr.w - icon_gutter - right_reserve).max(48.0),
                            rr.h,
                        ),
                        13.0,
                        500,
                        fg,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if sub_kind != 0 {
                        r.draw_icon(
                            SfIcon::ChevronRight,
                            RectF::new(rr.right() - 20.0, rr.center_y() - 5.75, 11.5, 11.5),
                            Theme::text_secondary()
                                .with_alpha(0.72)
                                .lerp(Theme::text_primary().with_alpha(0.88), hov_t),
                        );
                    }
                    self.menu_nav.rows.push(menu_nav::MenuRow {
                        rect: rr,
                        action: act.clone(),
                        label: i18n::translate_ui_text(&lbl).into_owned(),
                    });
                    if let Some(hr) = rr_hit {
                        self.hit_regions.push(HitRegion {
                            rect: hr,
                            // Already open because the pointer is on it: a click keeps it.
                            action: if submenu_open { UiAction::SwallowClick } else { act },
                        });
                    }
                    cy += row_h;
                }
            }
        }
        if clipped {
            r.pop_clip();
            let (straight_top, straight_bottom) = popover_straight_span(menu_r, popover_rad);
            let rail_top = (clip_r.y + 4.0).max(straight_top);
            let rail_bottom = (clip_r.bottom() - 4.0).min(straight_bottom);
            let track_h = (rail_bottom - rail_top).max(16.0);
            let thumb_h =
                ((menu_h / raw_menu_h.max(1.0)) * track_h).clamp(20.0f32.min(track_h), track_h);
            let frac = (cm.scroll_y / cm.max_scroll_y.max(1.0)).clamp(0.0, 1.0);
            let thumb_y = rail_top + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(menu_r.right() - 7.5, rail_top, 3.0, track_h),
                1.5,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(menu_r.right() - 7.5, thumb_y, 3.0, thumb_h),
                1.5,
                Theme::ink(0.32),
            );
        }
        Self::end_popover_morph_content(r, morph_guard);
        if !is_closing && !settled_open && !at_pointer {
            self.hit_regions.push(HitRegion {
                rect: normalize_anchor_32(live_anchor, menu_r),
                action: UiAction::CloseContextMenu,
            });
        }
        let sub_want = !is_closing && cm.has_floating_submenu();
        let sub_spring = if self.settings.reduce_motion {
            if sub_want { 1.0 } else { 0.0 }
        } else {
            self.context_submenu_open_spring.value
        };
        let sub_t = if is_closing {
            sub_spring * open_t.clamp(0.0, 1.0)
        } else {
            sub_spring
        };
        let sub_blossom_active =
            !self.glass_off() && self.blossom_menus.context_submenu.is_active();
        let active_sub_kind = if cm.has_floating_submenu() {
            cm.floating_submenu()
        } else if sub_t > 0.012 || sub_blossom_active {
            cm.last_floating_submenu
        } else {
            0u8
        };
        let mut rendered_sub = false;
        if (sub_t > 0.012 || sub_blossom_active) && active_sub_kind != 0 {
            let (live_anchor_row, has_gutter, key_prefix, sub_items_vec): (
                RectF,
                bool,
                &'static str,
                Vec<CascadingSubmenuItem>,
            ) = match active_sub_kind {
                1 if !sort_submenu_items.is_empty() => (
                    cm.sort_row_rect,
                    true,
                    "ctx_sort_sub",
                    sort_submenu_items,
                ),
                2 if artist_submenu_items.len() >= 2 => (
                    cm.artist_row_rect,
                    false,
                    "ctx_art_sub",
                    artist_submenu_items
                        .into_iter()
                        .map(|name| CascadingSubmenuItem::Named {
                            icon: SfIcon::Mic,
                            label: name.clone(),
                            action: UiAction::GoToArtistExact(name),
                        })
                        .collect(),
                ),
                3 if !display_submenu_items.is_empty() => (
                    cm.display_row_rect,
                    false,
                    "ctx_disp_sub",
                    display_submenu_items,
                ),
                4 if !playlist_submenu_items.is_empty() => (
                    cm.playlist_row_rect,
                    false,
                    "ctx_pl_sub",
                    playlist_submenu_items,
                ),
                5 if !lyrics_submenu_items.is_empty() => (
                    cm.lyrics_row_rect,
                    false,
                    "ctx_lyr_sub",
                    lyrics_submenu_items,
                ),
                6 if !goto_submenu_items.is_empty() => (
                    cm.goto_row_rect,
                    false,
                    "ctx_goto_sub",
                    goto_submenu_items,
                ),
                _ => (RectF::default(), false, "ctx_sub", Vec::new()),
            };
            let eff_anchor_row = if live_anchor_row.w > 1.0 {
                cm.submenu_anchor_row = live_anchor_row;
                live_anchor_row
            } else if !sub_want && cm.submenu_anchor_row.w > 1.0 {
                cm.submenu_anchor_row
            } else {
                RectF::default()
            };
            if !sub_items_vec.is_empty() && eff_anchor_row.w > 1.0 {
                let (sr, max_sy) = self.draw_cascading_submenu_panel(
                    r,
                    menu_r,
                    eff_anchor_row,
                    win_rect,
                    &sub_items_vec,
                    has_gutter,
                    key_prefix,
                    sub_t,
                    !sub_want,
                    !is_closing && sub_want,
                    self.menu_turns.context_submenu,
                    BlossomMenuId::ContextSubmenu,
                    &mut cm.submenu_scroll_y,
                );
                cm.submenu_max_scroll_y = max_sy;
                cm.submenu_rect = if sub_want { sr } else { RectF::default() };
                rendered_sub = true;
            }
        }
        if !rendered_sub {
            cm.submenu_rect = RectF::default();
            cm.submenu_max_scroll_y = 0.0;
            self.menu_nav.sub_rows.clear();
        }
        if cm.from_lyrics {
            r.set_light_mode(prev_r_light);
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_context_menu = Some(cm);
        } else {
            self.context_menu = Some(cm);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cascading_submenu_panel(
        &mut self,
        r: &mut D2DRenderer,
        parent_rect: RectF,
        anchor_row: RectF,
        win_rect: RectF,
        items: &[CascadingSubmenuItem],
        has_selection_gutter: bool,
        key_prefix: &'static str,
        open_t: f32,
        is_closing: bool,
        emit_hits: bool,
        turn: MenuTurn,
        blossom_id: BlossomMenuId,
        scroll_y: &mut f32,
    ) -> (RectF, f32) {
        let has_icons = items
            .iter()
            .any(|it| {
                matches!(
                    it,
                    CascadingSubmenuItem::IconOption { .. } | CascadingSubmenuItem::Named { .. }
                )
            });
        let mark_w = if items.iter().any(|it| {
            matches!(it, CascadingSubmenuItem::IconOption { selected, toggle_state, .. }
                if *selected || toggle_state.is_some())
        }) {
            MENU_MARK_W
        } else {
            0.0
        };
        let left_gutter = if has_selection_gutter {
            30.0f32
        } else if has_icons {
            36.0 + mark_w
        } else {
            14.0f32
        };
        let has_stepper = items
            .iter()
            .any(|it| matches!(it, CascadingSubmenuItem::LyricsOffsetStepper));
        let offset_label_w = if has_stepper {
            let label = i18n::translate_ui_text("歌词偏移");
            r.measure_single_line_text_width(label.as_ref(), 13.0, 500).ceil() + 1.0
        } else {
            0.0
        };
        let mut max_row_w = if has_icons { 196.0f32 } else { 156.0f32 };
        for it in items {
            match it {
                CascadingSubmenuItem::Option { label, .. } => {
                    let tr = i18n::translate_ui_text(label);
                    let tw = r.measure_single_line_text_width(tr.as_ref(), 13.0, 500).ceil();
                    max_row_w = max_row_w.max(left_gutter + tw + 36.0);
                }
                CascadingSubmenuItem::IconOption { label, chevron, .. } => {
                    let tr = i18n::translate_ui_text(label);
                    let tw = r.measure_single_line_text_width(tr.as_ref(), 13.0, 500).ceil();
                    let extra = if chevron.is_some() { 34.0 } else { 16.0 };
                    max_row_w = max_row_w.max(16.0 + left_gutter + tw + extra);
                }
                CascadingSubmenuItem::Named { label, .. } => {
                    let tw = r.measure_single_line_text_width(label, 13.0, 500).ceil();
                    max_row_w = max_row_w.max(16.0 + left_gutter + tw + 16.0);
                }
                CascadingSubmenuItem::Note(text) => {
                    let tr = i18n::translate_ui_text(text);
                    let tw = r.measure_single_line_text_width(tr.as_ref(), 12.0, 400).ceil();
                    max_row_w = max_row_w.max(tw + 34.0);
                }
                CascadingSubmenuItem::LyricsOffsetStepper => {
                    max_row_w =
                        max_row_w.max(16.0 + left_gutter + offset_label_w + 10.0 + STEPPER_W);
                }
                CascadingSubmenuItem::PrefixNote { prefix, value } => {
                    let full = format!("{}{value}", i18n::translate_ui_text(prefix));
                    let tw = r.measure_single_line_text_width(&full, 11.8, 400).ceil();
                    max_row_w = max_row_w.max(tw + 34.0);
                }
                CascadingSubmenuItem::Divider => {}
            }
        }
        let row_h = 34.0f32;
        let step_h = 40.0f32;
        let div_h = 10.0f32;
        let pad_v = 8.0f32;
        let raw_h: f32 = pad_v * 2.0
            + items
                .iter()
                .map(|it| match it {
                    CascadingSubmenuItem::Divider => div_h,
                    CascadingSubmenuItem::LyricsOffsetStepper => step_h,
                    _ => row_h,
                })
                .sum::<f32>();
        // A long list scrolls instead of growing to the height of the window.
        let max_h = (win_rect.h - 24.0).clamp(80.0, 462.0);
        let sub_h = raw_h.min(max_h);
        let max_scroll_y = (raw_h - sub_h).max(0.0);
        *scroll_y = (*scroll_y).clamp(0.0, max_scroll_y);
        let clipped = max_scroll_y > 0.5;
        let right_pad = if clipped { 14.0f32 } else { 8.0f32 };
        let max_sub_w = if has_stepper { 316.0 } else { 280.0 };
        let sub_w = (max_row_w + right_pad).clamp(168.0, max_sub_w);

        let (sub_r, opened_right) =
            compute_cascading_submenu_rect(parent_rect, anchor_row, sub_w, sub_h, win_rect);
        if emit_hits {
            self.hit_regions.push(HitRegion {
                rect: sub_r,
                action: UiAction::SwallowClick,
            });
        }
        let edge_x = if opened_right {
            parent_rect.right() - 10.0
        } else {
            parent_rect.x - 10.0
        };
        let morph_anchor = RectF::new(edge_x, anchor_row.y, 20.0, anchor_row.h.max(24.0));
        let Some((morph_guard, _settled_open)) = self.begin_unified_menu_popover(
            r,
            blossom_id,
            !is_closing,
            sub_r,
            morph_anchor,
            r.menu_radius(24.0),
            open_t,
            is_closing,
            turn,
            None,
        ) else {
            return (sub_r, max_scroll_y);
        };
        if morph_guard.skip_items() {
            Self::end_popover_morph_content(r, morph_guard);
            return (sub_r, max_scroll_y);
        }
        let clip_r = sub_r.inset(0.0, 6.0);
        if clipped {
            r.push_clip(clip_r);
        }
        let sub_div_col = if Theme::is_light() {
            Color::rgba(0, 0, 0, 0.07)
        } else {
            Color::rgba(255, 255, 255, 0.08)
        };
        self.menu_nav.sub_rows.clear();
        self.menu_nav.sub_view = clip_r;
        let hit_of = |rr: RectF| {
            if !clipped {
                return Some(rr);
            }
            let y0 = rr.y.max(clip_r.y);
            let y1 = rr.bottom().min(clip_r.bottom());
            (y1 - y0 > 2.0).then(|| RectF::new(rr.x, y0, rr.w, y1 - y0))
        };
        let mut cy = sub_r.y + pad_v - *scroll_y;
        for (idx, it) in items.iter().enumerate() {
            match it {
                CascadingSubmenuItem::Note(text) => {
                    if !clipped || (cy + row_h >= clip_r.y && cy <= clip_r.bottom()) {
                        r.draw_text(
                            text,
                            RectF::new(sub_r.x + 16.0, cy, sub_r.w - 24.0, row_h - 2.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    cy += row_h;
                }
                CascadingSubmenuItem::PrefixNote { prefix, value } => {
                    if !clipped || (cy + row_h >= clip_r.y && cy <= clip_r.bottom()) {
                        let line = format!("{}{value}", i18n::translate_ui_text(prefix));
                        r.draw_text_raw(
                            &line,
                            RectF::new(
                                sub_r.x + 8.0 + left_gutter,
                                cy,
                                (sub_r.w - left_gutter - 22.0).max(40.0),
                                row_h - 2.0,
                            ),
                            11.8,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    cy += row_h;
                }
                CascadingSubmenuItem::Named { icon, label, action } => {
                    let rr = RectF::new(
                        sub_r.x + 8.0,
                        cy,
                        (sub_r.w - 8.0 - right_pad).max(48.0),
                        row_h - 2.0,
                    );
                    cy += row_h;
                    let rr_hit = hit_of(rr);
                    let under_pointer = emit_hits
                        && rr_hit.is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                    let hov = emit_hits && self.menu_nav.next_is_hot(true, under_pointer);
                    self.menu_nav.sub_rows.push(menu_nav::MenuRow {
                        rect: rr,
                        action: action.clone(),
                        label: label.clone(),
                    });
                    let Some(hr) = rr_hit else {
                        continue;
                    };
                    let hov_t = self
                        .eval_hover_alpha(fnv1a_hover_key(key_prefix, label) ^ (idx as u64), hov);
                    if hov_t > 0.005 {
                        let pill_col = if Theme::is_light() {
                            Color::rgba(0, 0, 0, 0.065 * hov_t)
                        } else {
                            Color::rgba(255, 255, 255, 0.10 * hov_t)
                        };
                        r.fill_menu_row(rr, pill_col);
                    }
                    r.draw_icon(
                        *icon,
                        RectF::new(rr.x + 12.0, rr.center_y() - 7.5, 15.0, 15.0),
                        Theme::text_primary().with_alpha(0.86),
                    );
                    r.draw_text_raw(
                        label,
                        RectF::new(
                            rr.x + left_gutter,
                            rr.y,
                            (rr.w - left_gutter - 12.0).max(32.0),
                            rr.h,
                        ),
                        13.0,
                        500,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if emit_hits {
                        self.hit_regions.push(HitRegion {
                            rect: hr,
                            action: action.clone(),
                        });
                    }
                }
                CascadingSubmenuItem::LyricsOffsetStepper => {
                    if !clipped || (cy + step_h >= clip_r.y && cy <= clip_r.bottom()) {
                        let rr = RectF::new(
                            sub_r.x + 8.0,
                            cy,
                            (sub_r.w - 8.0 - right_pad).max(60.0),
                            step_h,
                        );
                        r.draw_icon(
                            SfIcon::Clock,
                            RectF::new(rr.x + mark_w + 12.0, rr.center_y() - 7.5, 15.0, 15.0),
                            Theme::text_primary().with_alpha(0.86),
                        );
                        r.draw_text(
                            "歌词偏移",
                            RectF::new(rr.x + left_gutter, rr.y, offset_label_w, rr.h),
                            13.0,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );

                        let pressed = self.mouse_down;
                        let step_fill = |over: bool| match (over, pressed) {
                            (true, true) => {
                                Theme::control_fill_hover().lerp(Theme::text_primary(), 0.12)
                            }
                            (true, false) => Theme::control_fill_hover(),
                            (false, _) => Theme::control_fill(),
                        };
                        let btn_h = 26.0f32;
                        let btn_y = rr.center_y() - btn_h * 0.5;
                        let plus_r = RectF::new(rr.right() - 4.0 - 28.0, btn_y, 28.0, btn_h);
                        let val_r = RectF::new(plus_r.x - 4.0 - 58.0, btn_y, 58.0, btn_h);
                        let minus_r = RectF::new(val_r.x - 4.0 - 28.0, btn_y, 28.0, btn_h);

                        let minus_hit = hit_of(minus_r);
                        let minus_hov = emit_hits
                            && minus_hit
                                .is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                        r.fill_rounded_rect(minus_r, 7.5, step_fill(minus_hov));
                        r.draw_text(
                            "-",
                            minus_r,
                            14.0,
                            700,
                            Theme::text_primary(),
                            TextAlign::Center,
                            true,
                            false,
                        );
                        if emit_hits {
                            if let Some(hr) = minus_hit {
                                self.hit_regions.push(HitRegion {
                                    rect: hr,
                                    action: UiAction::NudgeLyricsOffset(-0.1),
                                });
                            }
                        }

                        let off = self.lyrics_view.sync_offset_sec;
                        let off_nonzero = off.abs() >= 0.04;
                        let off_txt = if !off_nonzero {
                            "0.0s".to_string()
                        } else {
                            format!("{off:+.1}s")
                        };
                        let val_hit = hit_of(val_r);
                        let val_hov = emit_hits
                            && val_hit
                                .is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                        r.fill_rounded_rect(
                            val_r,
                            7.5,
                            if val_hov {
                                Theme::control_fill_hover()
                            } else if off_nonzero {
                                Theme::accent().with_alpha(0.20)
                            } else {
                                Theme::control_fill()
                            },
                        );
                        r.draw_mono_text(
                            &off_txt,
                            val_r,
                            12.0,
                            600,
                            if off_nonzero {
                                Theme::accent().lerp(Theme::text_primary(), 0.25)
                            } else {
                                Theme::text_primary()
                            },
                            TextAlign::Center,
                            true,
                        );
                        if emit_hits {
                            if let Some(hr) = val_hit {
                                self.hit_regions.push(HitRegion {
                                    rect: hr,
                                    action: UiAction::ResetLyricsOffset,
                                });
                            }
                        }

                        let plus_hit = hit_of(plus_r);
                        let plus_hov = emit_hits
                            && plus_hit
                                .is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                        r.fill_rounded_rect(plus_r, 7.5, step_fill(plus_hov));
                        r.draw_text(
                            "+",
                            plus_r,
                            14.0,
                            700,
                            Theme::text_primary(),
                            TextAlign::Center,
                            true,
                            false,
                        );
                        if emit_hits {
                            if let Some(hr) = plus_hit {
                                self.hit_regions.push(HitRegion {
                                    rect: hr,
                                    action: UiAction::NudgeLyricsOffset(0.1),
                                });
                            }
                        }
                    }
                    cy += step_h;
                }
                CascadingSubmenuItem::Divider => {
                    if !clipped || (cy + div_h >= clip_r.y && cy <= clip_r.bottom()) {
                        r.draw_line(
                            sub_r.x + 18.0,
                            cy + div_h * 0.5,
                            sub_r.right() - 18.0,
                            cy + div_h * 0.5,
                            sub_div_col,
                            1.0,
                        );
                    }
                    cy += div_h;
                }
                CascadingSubmenuItem::IconOption {
                    icon,
                    label,
                    action,
                    selected,
                    toggle_state,
                    disabled,
                    chevron,
                } => {
                    if !clipped || (cy + row_h >= clip_r.y && cy <= clip_r.bottom()) {
                        let rr = RectF::new(
                            sub_r.x + 8.0,
                            cy,
                            (sub_r.w - 8.0 - right_pad).max(48.0),
                            row_h - 2.0,
                        );
                        let rr_hit = if *disabled { None } else { hit_of(rr) };
                        let under_pointer = emit_hits
                            && !*disabled
                            && rr_hit.is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                        let hov = emit_hits && !*disabled && self.menu_nav.next_is_hot(true, under_pointer);
                        if !*disabled {
                            self.menu_nav.sub_rows.push(menu_nav::MenuRow {
                                rect: rr,
                                action: action.clone(),
                                label: i18n::translate_ui_text(label).into_owned(),
                            });
                        }
                        let hov_t = if *disabled {
                            0.0
                        } else {
                            self.eval_hover_alpha(
                                fnv1a_hover_key(key_prefix, label) ^ (idx as u64),
                                hov,
                            )
                        };
                        if hov_t > 0.005 {
                            let pill_col = if Theme::is_light() {
                                Color::rgba(0, 0, 0, 0.065 * hov_t)
                            } else {
                                Color::rgba(255, 255, 255, 0.10 * hov_t)
                            };
                            r.fill_menu_row(rr, pill_col);
                        }
                        let fg = if *disabled {
                            Theme::text_primary().with_alpha(0.38)
                        } else {
                            Theme::text_primary()
                        };
                        if toggle_state.unwrap_or(*selected) {
                            r.draw_menu_mark(rr, fg);
                        }
                        r.draw_icon(
                            *icon,
                            RectF::new(rr.x + mark_w + 12.0, rr.center_y() - 7.5, 15.0, 15.0),
                            fg.with_alpha(if *disabled { 0.36 } else { 0.86 }),
                        );
                        let right_reserve = if chevron.is_some() { 26.0 } else { 10.0 };
                        let text_r = RectF::new(
                            rr.x + left_gutter,
                            rr.y,
                            (rr.w - left_gutter - right_reserve).max(32.0),
                            rr.h,
                        );
                        r.draw_text(
                            label,
                            text_r,
                            13.0,
                            500,
                            fg,
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if let Some(expanded) = chevron {
                            r.draw_icon(
                                if *expanded {
                                    SfIcon::ChevronDown
                                } else {
                                    SfIcon::ChevronRight
                                },
                                RectF::new(rr.right() - 20.0, rr.center_y() - 5.75, 11.5, 11.5),
                                Theme::text_secondary()
                                    .with_alpha(0.76)
                                    .lerp(Theme::text_primary().with_alpha(0.92), hov_t),
                            );
                        }
                        if emit_hits && !*disabled {
                            if let Some(hr) = rr_hit {
                                self.hit_regions.push(HitRegion {
                                    rect: hr,
                                    action: action.clone(),
                                });
                            }
                        }
                    }
                    cy += row_h;
                }
                CascadingSubmenuItem::Option {
                    label,
                    action,
                    selected,
                } => {
                    if !clipped || (cy + row_h >= clip_r.y && cy <= clip_r.bottom()) {
                    let rr = RectF::new(
                        sub_r.x + 6.0,
                        cy,
                        (sub_r.w - 6.0 - right_pad).max(48.0),
                        row_h - 2.0,
                    );
                    let rr_hit = hit_of(rr);
                    let under_pointer = emit_hits
                        && rr_hit.is_some_and(|hr| hr.contains(self.mouse_pos.0, self.mouse_pos.1));
                    let hov = emit_hits && self.menu_nav.next_is_hot(true, under_pointer);
                    self.menu_nav.sub_rows.push(menu_nav::MenuRow {
                        rect: rr,
                        action: action.clone(),
                        label: i18n::translate_ui_text(label).into_owned(),
                    });
                    let hov_t = self.eval_hover_alpha(
                        fnv1a_hover_key(key_prefix, label) ^ (idx as u64),
                        hov,
                    );
                    if hov_t > 0.005 {
                        let pill_col = if Theme::is_light() {
                            Color::rgba(0, 0, 0, 0.065 * hov_t)
                        } else {
                            Color::rgba(255, 255, 255, 0.10 * hov_t)
                        };
                        r.fill_menu_row(rr, pill_col);
                    }
                    if *selected && (has_selection_gutter || mark_w > 0.0) {
                        r.draw_menu_mark(rr, Theme::text_primary());
                    }
                    let text_r = RectF::new(
                        rr.x + left_gutter,
                        rr.y,
                        (rr.w - left_gutter - 10.0).max(32.0),
                        rr.h,
                    );
                    r.draw_text(
                        label,
                        text_r,
                        13.0,
                        500,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if emit_hits {
                        if let Some(hr) = rr_hit {
                            self.hit_regions.push(HitRegion {
                                rect: hr,
                                action: action.clone(),
                            });
                        }
                    }
                    }
                    cy += row_h;
                }
            }
        }
        if clipped {
            r.pop_clip();
            let (straight_top, straight_bottom) = popover_straight_span(sub_r, r.menu_radius(24.0));
            let rail_top = (clip_r.y + 4.0).max(straight_top);
            let rail_bottom = (clip_r.bottom() - 4.0).min(straight_bottom);
            let track_h = (rail_bottom - rail_top).max(16.0);
            let thumb_h =
                ((sub_h / raw_h.max(1.0)) * track_h).clamp(20.0f32.min(track_h), track_h);
            let frac = (*scroll_y / max_scroll_y.max(1.0)).clamp(0.0, 1.0);
            let thumb_y = rail_top + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(sub_r.right() - 7.5, rail_top, 3.0, track_h),
                1.5,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(sub_r.right() - 7.5, thumb_y, 3.0, thumb_h),
                1.5,
                Theme::ink(0.32),
            );
        }
        Self::end_popover_morph_content(r, morph_guard);
        (sub_r, max_scroll_y)
    }

    /// Opens a cascading submenu of the bottom player bar `•••` popover.
    pub(in crate::app_ui) fn open_more_popover_submenu_kind(&mut self, kind: MorePopoverSubmenu) {
        if self.more_popover_submenu_kind != kind {
            self.more_popover_submenu_open_spring.snap(0.0);
        }
        self.more_popover_submenu_kind = kind;
        self.more_popover_submenu_devices = kind == MorePopoverSubmenu::Devices;
        self.more_popover_artist_submenu_open = true;
        self.more_popover_submenu_scroll_y = 0.0;
        Self::trigger_open_spring(
            &mut self.more_popover_submenu_open_spring,
            self.settings.reduce_motion,
        );
    }

    /// Legacy helper delegating to [`Self::open_more_popover_submenu_kind`].
    #[allow(dead_code)]
    pub(in crate::app_ui) fn open_more_popover_submenu(&mut self, devices: bool) {
        self.open_more_popover_submenu_kind(if devices {
            MorePopoverSubmenu::Devices
        } else {
            MorePopoverSubmenu::GoTo
        });
    }

    fn build_now_playing_goto_submenu_items(
        &self,
        artists_expanded: bool,
        toggle_expand_action: UiAction,
    ) -> Vec<CascadingSubmenuItem> {
        let mut out: Vec<CascadingSubmenuItem> = Vec::new();
        let album_clean = self.smtc.album.trim();
        let parsed_artists = if self.smtc.artist.trim().is_empty() {
            Vec::new()
        } else {
            backends::split_artist_names(&self.smtc.artist, Some(&self.smtc.title))
        };
        if !album_clean.is_empty() {
            out.push(CascadingSubmenuItem::IconOption {
                icon: SfIcon::Albums,
                label: format!("前往专辑 · {album_clean}"),
                action: UiAction::GoToAlbumByName {
                    album_name: self.smtc.album.clone(),
                    artist_name: self.smtc.artist.clone(),
                },
                selected: false,
                toggle_state: None,
                disabled: false,
                chevron: None,
            });
        }
        if !album_clean.is_empty() && !parsed_artists.is_empty() {
            out.push(CascadingSubmenuItem::Divider);
        }
        if parsed_artists.len() == 1 {
            let a = parsed_artists[0].clone();
            out.push(CascadingSubmenuItem::IconOption {
                icon: SfIcon::Mic,
                label: format!("前往艺人 · {a}"),
                action: UiAction::GoToArtistExact(a),
                selected: false,
                toggle_state: None,
                disabled: false,
                chevron: None,
            });
        } else if parsed_artists.len() <= 10 {
            for a in parsed_artists {
                out.push(CascadingSubmenuItem::Named {
                    icon: SfIcon::Mic,
                    label: a.clone(),
                    action: UiAction::GoToArtistExact(a),
                });
            }
        } else {
            let count = parsed_artists.len();
            out.push(CascadingSubmenuItem::IconOption {
                icon: SfIcon::Mic,
                label: format!("前往艺人 ({count} 位)"),
                action: toggle_expand_action,
                selected: false,
                toggle_state: None,
                disabled: false,
                chevron: Some(artists_expanded),
            });
            if artists_expanded {
                for a in parsed_artists {
                    out.push(CascadingSubmenuItem::Named {
                        icon: SfIcon::Mic,
                        label: a.clone(),
                        action: UiAction::GoToArtistExact(a),
                    });
                }
            }
        }
        if !out.is_empty() {
            out.push(CascadingSubmenuItem::Divider);
        }
        let pl_label = match self.playing_source_playlist.as_ref() {
            Some((_, _, title, _)) if !title.trim().is_empty() => {
                format!("前往播放列表 · {}", title.trim())
            }
            _ => "前往播放列表".to_string(),
        };
        out.push(CascadingSubmenuItem::IconOption {
            icon: SfIcon::PlaylistNote,
            label: pl_label,
            action: UiAction::GoToPlayingSourcePlaylist,
            selected: false,
            toggle_state: None,
            disabled: false,
            chevron: None,
        });
        out
    }

    fn build_now_playing_add_to_submenu_items(
        &self,
        np_track: Option<&AgentTrackInput>,
        add_to_lib_aid: Option<&str>,
        include_favorite: bool,
    ) -> Vec<CascadingSubmenuItem> {
        let mut out: Vec<CascadingSubmenuItem> = Vec::new();
        let mut added_head = false;
        if include_favorite && self.can_like_current_netease_or_am_track() {
            let be = self.effective_playing_backend();
            let liked = self.is_current_track_liked();
            out.push(CascadingSubmenuItem::IconOption {
                icon: self.favorite_icon_for_backend(be, liked),
                label: if liked {
                    "取消收藏".to_string()
                } else {
                    "添加到收藏".to_string()
                },
                action: UiAction::LikeCurrentTrack,
                selected: liked,
                toggle_state: None,
                disabled: false,
                chevron: None,
            });
            added_head = true;
        }
        if let Some(aid) = add_to_lib_aid {
            out.push(CascadingSubmenuItem::IconOption {
                icon: SfIcon::Plus,
                label: "添加到资料库".to_string(),
                action: UiAction::AddSongToLibrary(aid.to_string()),
                selected: false,
                toggle_state: None,
                disabled: false,
                chevron: None,
            });
            added_head = true;
        }
        let mut target_playlists: Vec<CascadingSubmenuItem> = Vec::new();
        if let Some(track) = np_track {
            let add_to = |icon: SfIcon, id: String, title: String, shown: String| {
                CascadingSubmenuItem::Named {
                    icon,
                    label: shown,
                    action: UiAction::AddTrackToPlaylist {
                        playlist_id: id,
                        playlist_name: title,
                        track: track.clone(),
                    },
                }
            };
            if ["local:", "webdav:", "subsonic:"]
                .iter()
                .any(|p| track.id.starts_with(p))
            {
                let new = "新建播放列表…";
                target_playlists.push(add_to(
                    SfIcon::Plus,
                    NEW_LOCAL_PLAYLIST_ID.to_string(),
                    new.to_string(),
                    i18n::translate_ui_text(new).into_owned(),
                ));
                let own = Self::local_playlist_names();
                if !own.is_empty() {
                    target_playlists.push(CascadingSubmenuItem::Divider);
                }
                target_playlists.extend(own.into_iter().map(|(id, title)| {
                    add_to(SfIcon::PlaylistNote, id, title.clone(), title)
                }));
            } else {
                target_playlists.extend(
                    Self::filter_writable_context_playlists(
                        self.settings.playback_backend,
                        self.sidebar_playlists_with_virtual(),
                    )
                    .into_iter()
                    .map(|pl| add_to(SfIcon::PlaylistNote, pl.id, pl.title.clone(), pl.title)),
                );
            }
        }
        if added_head && !target_playlists.is_empty() {
            out.push(CascadingSubmenuItem::Divider);
        }
        out.extend(target_playlists);
        if out.is_empty() {
            out.push(CascadingSubmenuItem::Note("没有可添加的歌单，请先登录"));
        }
        out
    }

    fn sleep_timer_submenu_items(&self) -> Vec<CascadingSubmenuItem> {
        let opt = |label: &str, code: u32, selected: bool| CascadingSubmenuItem::Option {
            label: label.to_string(),
            action: UiAction::SetSleepTimer(code),
            selected,
        };
        vec![
            opt("关闭", 0, matches!(self.sleep_timer, SleepTimerMode::Off)),
            CascadingSubmenuItem::Divider,
            opt(
                "15 分钟",
                15,
                matches!(
                    self.sleep_timer,
                    SleepTimerMode::Minutes {
                        total_minutes: 15,
                        ..
                    }
                ),
            ),
            opt(
                "30 分钟",
                30,
                matches!(
                    self.sleep_timer,
                    SleepTimerMode::Minutes {
                        total_minutes: 30,
                        ..
                    }
                ),
            ),
            opt(
                "45 分钟",
                45,
                matches!(
                    self.sleep_timer,
                    SleepTimerMode::Minutes {
                        total_minutes: 45,
                        ..
                    }
                ),
            ),
            opt(
                "60 分钟",
                60,
                matches!(
                    self.sleep_timer,
                    SleepTimerMode::Minutes {
                        total_minutes: 60,
                        ..
                    }
                ),
            ),
            opt(
                "播完当前曲目后暂停",
                999,
                matches!(self.sleep_timer, SleepTimerMode::EndOfTrack { .. }),
            ),
        ]
    }

    /// Icon and name of the device the music goes to.
    fn current_output_device(&self) -> (SfIcon, String) {
        let chosen = self.settings.preferred_output_device_id.trim();
        let device = self
            .devices
            .iter()
            .find(|d| !self.settings.follow_system_default_output && d.id == chosen)
            .or_else(|| self.devices.iter().find(|d| d.is_default));
        match device {
            Some(d) => (output_device_icon(&d.name), d.name.clone()),
            None => (SfIcon::Speaker, "系统默认".to_string()),
        }
    }

    fn output_device_submenu_items(&self) -> Vec<CascadingSubmenuItem> {
        let follow = self.settings.follow_system_default_output;
        let chosen = self.settings.preferred_output_device_id.trim();
        let row = |icon, label: &str, action, selected| CascadingSubmenuItem::IconOption {
            icon,
            label: label.to_string(),
            action,
            selected,
            toggle_state: None,
            disabled: false,
            chevron: None,
        };
        let mut items = vec![row(
            SfIcon::Speaker,
            "跟随系统默认",
            UiAction::SelectFollowSystemDefaultOutput,
            follow,
        )];
        if !self.devices.is_empty() {
            items.push(CascadingSubmenuItem::Divider);
        }
        items.extend(self.devices.iter().map(|d| {
            let selected = !follow && (chosen == d.id || (chosen.is_empty() && d.is_default));
            let action = UiAction::SelectOutputDevice(d.id.clone());
            row(output_device_icon(&d.name), &d.name, action, selected)
        }));
        items
    }

    pub(in crate::app_ui) fn update_cascading_submenu_hover(&mut self, x: f32, y: f32) {
        if self.context_menu.is_some() {
            self.hover_context_menu(x, y);
            return;
        }
        if self.show_more_popover {
            let rows = [
                (MorePopoverSubmenu::Devices, self.more_popover_devices_row_rect),
                (MorePopoverSubmenu::SleepTimer, self.more_popover_sleep_row_rect),
                (MorePopoverSubmenu::GoTo, self.more_popover_artist_row_rect),
                (MorePopoverSubmenu::AddTo, self.more_popover_add_to_row_rect),
            ];
            let over = |row: RectF| row.w > 1.0 && row.contains(x, y);
            let open_row = rows
                .iter()
                .find_map(|&(k, r)| (k == self.more_popover_submenu_kind).then_some(r))
                .unwrap_or_default();
            if let Some((hovered_kind, _)) = rows.iter().copied().find(|&(_, r)| over(r)) {
                if !self.more_popover_artist_submenu_open
                    || self.more_popover_submenu_kind != hovered_kind
                {
                    self.open_more_popover_submenu_kind(hovered_kind);
                }
            } else if self.more_popover_artist_submenu_open
                && !is_in_submenu_hover_corridor((x, y), open_row, self.more_popover_submenu_rect)
                && self.more_popover_rect.contains(x, y)
            {
                self.more_popover_artist_submenu_open = false;
            }
        }
    }

    /// Renders optional subtle `StatusPill` chips registered by enabled `ExtensionHooks` plugins.
    /// Zero work when no plugin exposes a status pill.
    pub(in crate::app_ui) fn draw_plugin_status_pills(
        &mut self,
        r: &mut D2DRenderer,
        area: RectF,
    ) {
        if !crate::plugins::bridge::has_status_pills() {
            return;
        }
        let pills = crate::plugins::bridge::cached_status_pills();
        if pills.is_empty() {
            return;
        }
        let pill_h = 24.0f32;
        let gap = 6.0f32;
        let mp_w = (area.w - 48.0).clamp(380.0, Theme::MINI_PLAYER_MAX_WIDTH);
        let mp_right = area.center_x() + mp_w * 0.5;
        let mp_top = area.bottom() - Theme::MINI_PLAYER_HEIGHT - Theme::MINI_PLAYER_BOTTOM_MARGIN;
        let right_gutter = (area.right() - 18.0) - (mp_right + 12.0);
        let (y, min_x, mut right_x) = if right_gutter >= 64.0 {
            (
                area.bottom() - Theme::MINI_PLAYER_BOTTOM_MARGIN - pill_h - 4.0,
                mp_right + 12.0,
                area.right() - 18.0,
            )
        } else {
            (
                (mp_top - pill_h - 8.0).max(area.y + TOP_BAR_GUARD_H + 6.0),
                area.x + 16.0,
                mp_right.min(area.right() - 18.0),
            )
        };
        let (mx, my) = self.mouse_pos;
        for pill in pills.into_iter().take(3) {
            let tw = r.measure_single_line_text_width(&pill.label, 11.2, 500).ceil();
            let pw = (tw + 20.0).clamp(48.0, 160.0);
            let px = right_x - pw;
            if px < min_x {
                break;
            }
            let rect = RectF::new(px, y, pw, pill_h);
            let hov = rect.contains(mx, my);
            r.fill_rounded_rect(
                rect,
                pill_h * 0.5,
                if hov {
                    Theme::control_fill_hover()
                } else {
                    Theme::glass_regular_fill()
                },
            );
            r.stroke_rounded_rect(rect.inset(0.5, 0.5), (pill_h - 1.0) * 0.5, Theme::glass_rim_light(), 1.0);
            r.draw_text(
                &pill.label,
                rect.inset(8.0, 0.0),
                11.2,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::PluginInvokeMenuAction {
                    plugin_id: pill.plugin_id,
                    action_id: pill.id,
                    target: crate::plugins::js_host::PluginMenuTarget::StatusPill,
                    payload_json: "{}".to_string(),
                },
            });
            right_x = px - gap;
        }
    }
}

#[cfg(test)]
mod footer_popover_layout_tests {
    use super::*;

    #[test]
    fn sidebar_footer_popover_stays_above_anchor_and_comfortable_with_many_plugins() {
        let ui = AppUi::new(0);
        let win = RectF::new(0.0, 0.0, 1280.0, 800.0);

        let (anchor10, pop10, row_h10) =
            ui.sidebar_footer_popover_layout(win, PlaybackBackend::ALL.len());
        assert_eq!(row_h10, FOOTER_MENU_ROW_H);
        assert!(pop10.y >= 8.0, "pop10={pop10:?}");
        assert!(pop10.bottom() <= anchor10.y - 8.0 + 0.01, "pop10={pop10:?} anchor={anchor10:?}");

        let (anchor40, pop40, row_h40) = ui.sidebar_footer_popover_layout(win, 40);
        assert!(row_h40 >= FOOTER_MENU_MIN_ROW_H, "row_h40={row_h40}");
        assert!(pop40.y >= 8.0, "pop40={pop40:?}");
        assert!(pop40.bottom() <= anchor40.y - 8.0 + 0.01, "pop40={pop40:?} anchor={anchor40:?}");

        let short_win = RectF::new(0.0, 0.0, 960.0, 420.0);
        let (anchor_s, pop_s, row_h_s) = ui.sidebar_footer_popover_layout(short_win, 20);
        assert!(row_h_s >= FOOTER_MENU_MIN_ROW_H, "row_h_s={row_h_s}");
        assert!(pop_s.y >= 8.0, "pop_s={pop_s:?}");
        assert!(pop_s.bottom() <= anchor_s.y - 8.0 + 0.01, "pop_s={pop_s:?} anchor={anchor_s:?}");
    }
}
