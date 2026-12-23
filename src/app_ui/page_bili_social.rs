//! Native Direct2D Bilibili social pages (`page_bili_social.rs`): 消息, 动态, and 收藏.
//!
//! Reuses palette tokens, avatar/pill helpers, and 16:9 video card rendering from `page_bili_home`.

use super::page_bili_home::{
    bili_border, bili_grid_columns, bili_pill_bg, bili_pill_hover,
    bili_pink_text, bili_surface, bili_text_muted, bili_text_primary, bili_text_secondary,
    format_bili_count, format_bili_duration, format_bili_pubdate, format_unread_badge, BILI_PINK,
};
use super::*;
use crate::bilibili_api::{
    BiliCard, BiliDynamicFilter, BiliDynamicItem, BiliDynamicUp, BiliMessageItem, BiliMessageTab,
    BiliMessageUnread,
};

/// UI state for native Bilibili Messages (`消息`), Dynamics (`动态`), and Favorites (`收藏`) pages.
#[derive(Clone, Debug, Default)]
pub struct BiliSocialUiState {
    pub unread: BiliMessageUnread,
    pub msg_tab: BiliMessageTab,
    pub msg_items: Vec<BiliMessageItem>,
    pub msg_loading: bool,
    pub msg_error: Option<String>,
    pub msg_epoch: u64,
    pub dyn_filter: BiliDynamicFilter,
    pub dyn_ups: Vec<BiliDynamicUp>,
    pub dyn_up_page_offset: usize,
    pub dyn_up_visible_slots: usize,
    pub dyn_selected_mid: Option<u64>,
    pub dyn_items: Vec<BiliDynamicItem>,
    pub dyn_offset: Option<String>,
    pub dyn_has_more: bool,
    pub dyn_loading: bool,
    pub dyn_error: Option<String>,
    pub dyn_epoch: u64,
    pub fav_folders: Vec<BiliCard>,
    pub fav_selected_id: String,
    pub fav_tracks: Vec<AgentTrackInput>,
    pub fav_loading: bool,
    pub fav_error: Option<String>,
    /// Page to continue the selected folder from; `None` once all of it is loaded.
    pub fav_next_page: Option<u32>,
    pub fav_epoch: u64,
    pub fav_detail_more: BiliFavDetailMore,
}

/// Load-more state of a favourites folder open as a detail page. Valid only while that page still
/// shows `shown` tracks; reopening the page starts again from its first batch.
#[derive(Clone, Debug, Default)]
pub struct BiliFavDetailMore {
    pub folder_id: String,
    pub shown: usize,
    pub next_page: Option<u32>,
    pub loading: bool,
}

fn unread_for_tab(unread: BiliMessageUnread, tab: BiliMessageTab) -> u32 {
    match tab {
        BiliMessageTab::Reply => unread.reply,
        BiliMessageTab::At => unread.at,
        BiliMessageTab::Like => unread.like,
        BiliMessageTab::System => unread.sys_msg,
    }
}

fn default_message_summary(tab: BiliMessageTab) -> &'static str {
    match tab {
        BiliMessageTab::Reply => "回复了你的评论",
        BiliMessageTab::At => "在评论中提到了你",
        BiliMessageTab::Like => "赞了你",
        BiliMessageTab::System => "系统通知",
    }
}

fn estimate_wrapped_lines(text: &str, max_w: f32, font_size: f32, max_lines: usize) -> usize {
    let trimmed = text.trim();
    if trimmed.is_empty() || max_w <= font_size {
        return 0;
    }
    let mut lines = 0usize;
    for para in trimmed.split('\n') {
        let mut units = 0.0f32;
        for ch in para.chars() {
            units += if ch.is_ascii() { 0.58 } else { 1.04 };
        }
        let para_w = units * font_size;
        lines += ((para_w / max_w).ceil().max(1.0)) as usize;
        if lines >= max_lines {
            return max_lines;
        }
    }
    lines.clamp(1, max_lines)
}

fn has_forward_content(item: &BiliDynamicItem) -> bool {
    item.forward_author
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || item
            .forward_text
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

fn dynamic_card_height(item: &BiliDynamicItem, inner_w: f32) -> f32 {
    let mut h = 16.0 + 42.0 + 16.0; // top pad + header + bottom pad
    let text_lines = estimate_wrapped_lines(&item.text, inner_w, 13.8, 6);
    if text_lines > 0 {
        h += text_lines as f32 * 21.0 + 10.0;
    }
    if item.video.is_some() {
        h += 116.0 + 12.0;
    }
    let img_n = item.images.len().min(3);
    if img_n == 1 {
        h += 160.0 + 12.0;
    } else if img_n > 1 {
        let gap = 8.0;
        let sz = ((inner_w.min(480.0) - gap * (img_n - 1) as f32) / img_n as f32).clamp(80.0, 154.0);
        h += sz + 12.0;
    }
    if has_forward_content(item) {
        let mut fh = 20.0;
        if item
            .forward_author
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            fh += 20.0;
        }
        if let Some(ref ft) = item.forward_text {
            let fl = estimate_wrapped_lines(ft, (inner_w - 28.0).max(80.0), 12.6, 3);
            if fl > 0 {
                fh += fl as f32 * 19.0;
            }
        }
        h += fh + 12.0;
    }
    h + 22.0 // footer stats row
}

impl AppUi {
    #[inline]
    pub(in crate::app_ui) fn bili_is_logged_in(&self) -> bool {
        self.bili_account.logged_in || !self.settings.bili_cookie.trim().is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_login_prompt(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        icon: SfIcon,
        title: &str,
        subtitle: &str,
    ) -> f32 {
        let is_light = Theme::is_light();
        let card_w = w.min(440.0);
        let card_h = 216.0;
        let card = RectF::new(x0 + (w - card_w) * 0.5, y + 36.0, card_w, card_h);
        r.fill_rounded_rect(card, 14.0, bili_surface(is_light));
        r.stroke_rounded_rect(card, 14.0, bili_border(is_light), 1.0);

        let ic_cx = card.center_x();
        let ic_cy = card.y + 52.0;
        r.fill_circle(
            ic_cx,
            ic_cy,
            26.0,
            BILI_PINK.with_alpha(if is_light { 0.12 } else { 0.20 }),
        );
        r.draw_icon(icon, RectF::new(ic_cx - 12.0, ic_cy - 12.0, 24.0, 24.0), BILI_PINK);

        r.draw_text(
            title,
            RectF::new(card.x + 20.0, card.y + 88.0, card.w - 40.0, 24.0),
            16.5,
            700,
            bili_text_primary(is_light),
            TextAlign::Center,
            true,
            false,
        );
        r.draw_text(
            subtitle,
            RectF::new(card.x + 24.0, card.y + 114.0, card.w - 48.0, 24.0),
            12.8,
            400,
            bili_text_secondary(is_light),
            TextAlign::Center,
            true,
            false,
        );

        let btn = RectF::new(card.center_x() - 62.0, card.y + 154.0, 124.0, 36.0);
        let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_soc", "login_cta"), hov);
        r.fill_rounded_rect(btn, 18.0, BILI_PINK.lerp(Color::rgb(255, 134, 168), hov_t));
        r.draw_text(
            "前往登录",
            btn,
            13.2,
            600,
            Color::rgb(255, 255, 255),
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: btn,
            action: UiAction::Navigate(PageRoute::Settings),
        });
        card.bottom() + 24.0
    }

    fn draw_bili_centered_spinner(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        label: &str,
    ) -> f32 {
        let cy = y + 72.0;
        r.draw_loading_spinner(x0 + w * 0.5, cy, 14.0, self.spinner_phase, BILI_PINK);
        r.draw_text(
            label,
            RectF::new(x0, cy + 22.0, w, 22.0),
            13.0,
            500,
            bili_text_secondary(Theme::is_light()),
            TextAlign::Center,
            true,
            false,
        );
        cy + 64.0
    }

    fn draw_bili_empty_card(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        icon: SfIcon,
        label: &str,
    ) -> f32 {
        let is_light = Theme::is_light();
        let card = RectF::new(x0, y + 12.0, w, 148.0);
        r.fill_rounded_rect(card, 12.0, bili_surface(is_light));
        r.stroke_rounded_rect(card, 12.0, bili_border(is_light), 1.0);
        r.draw_icon(
            icon,
            RectF::new(card.center_x() - 14.0, card.y + 44.0, 28.0, 28.0),
            bili_text_muted(is_light).with_alpha(0.65),
        );
        r.draw_text(
            label,
            RectF::new(card.x + 20.0, card.y + 82.0, card.w - 40.0, 24.0),
            13.8,
            500,
            bili_text_muted(is_light),
            TextAlign::Center,
            true,
            false,
        );
        card.bottom() + 16.0
    }

    fn draw_bili_messages_list(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        items: &[BiliMessageItem],
    ) -> f32 {
        let is_light = Theme::is_light();
        let win_h = r.logical_height();
        let card_h = 84.0;
        let gap = 10.0;
        for item in items {
            let card = RectF::new(x0, y, w, card_h);
            if card.bottom() >= -60.0 && card.y <= win_h + 80.0 {
                r.fill_rounded_rect(card, 10.0, bili_surface(is_light));
                r.stroke_rounded_rect(card, 10.0, bili_border(is_light), 1.0);

                if item.unread {
                    r.fill_circle(card.x + 9.0, card.center_y(), 3.2, BILI_PINK);
                }
                let av_r = RectF::new(card.x + 18.0, card.center_y() - 20.0, 40.0, 40.0);
                self.draw_bili_avatar_circle(
                    r,
                    av_r,
                    item.sender_avatar.as_deref(),
                    &item.sender_name,
                    Color::rgb(96, 114, 140),
                    128,
                );

                let has_quote = (!item.source_title.trim().is_empty() || item.source_bvid.is_some())
                    && w >= 540.0;
                let quote_w = if has_quote {
                    (w * 0.25).clamp(140.0, 224.0)
                } else {
                    0.0
                };
                let body_x = av_r.right() + 14.0;
                let body_w = (card.right() - body_x - 16.0 - if has_quote { quote_w + 14.0 } else { 0.0 }).max(80.0);

                // Top line: sender name (+ `等 N 人`) + timestamp.
                let sender = if item.sender_name.trim().is_empty() {
                    "哔哩哔哩".to_string()
                } else if item.count > 1 {
                    format!("{} 等 {} 人", item.sender_name.trim(), item.count)
                } else {
                    item.sender_name.trim().to_string()
                };
                let ts_s = format_bili_pubdate(item.timestamp, None);
                let ts_w = if ts_s.is_empty() {
                    0.0
                } else {
                    r.measure_single_line_text_width(&ts_s, 11.5, 400) + 10.0
                };
                let sender_r = RectF::new(body_x, card.y + 15.0, (body_w - ts_w).max(40.0), 20.0);
                r.push_clip(sender_r);
                r.draw_text(
                    &sender,
                    sender_r,
                    14.0,
                    600,
                    bili_text_primary(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.pop_clip();
                if !ts_s.is_empty() {
                    r.draw_text(
                        &ts_s,
                        RectF::new(body_x + body_w - ts_w, card.y + 15.0, ts_w, 20.0),
                        11.5,
                        400,
                        bili_text_muted(is_light),
                        TextAlign::Right,
                        true,
                        false,
                    );
                }

                // Summary text.
                let summary = if item.summary.trim().is_empty() {
                    default_message_summary(item.tab)
                } else {
                    item.summary.trim()
                };
                let sum_r = RectF::new(body_x, card.y + 39.0, body_w, 34.0);
                r.push_clip(sum_r);
                r.draw_text(
                    summary,
                    sum_r,
                    13.0,
                    400,
                    bili_text_secondary(is_light),
                    TextAlign::Left,
                    false,
                    true,
                );
                r.pop_clip();

                // Right-side quoted source video/comment box.
                if has_quote {
                    let qr = RectF::new(card.right() - 14.0 - quote_w, card.center_y() - 26.0, quote_w, 52.0);
                    let bv_opt = item
                        .source_bvid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let q_hov = bv_opt.is_some() && qr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let q_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_msg_q", &item.id), q_hov);
                    r.fill_rounded_rect(
                        qr,
                        6.0,
                        bili_pill_bg(is_light).lerp(bili_pill_hover(is_light), q_hov_t),
                    );
                    r.stroke_rounded_rect(qr, 6.0, bili_border(is_light), 0.85);
                    let q_text = if !item.source_title.trim().is_empty() {
                        item.source_title.trim()
                    } else {
                        bv_opt.unwrap_or("")
                    };
                    let qtr = qr.inset(10.0, 8.0);
                    r.push_clip(qtr);
                    r.draw_text(
                        q_text,
                        qtr,
                        11.6,
                        400,
                        bili_text_secondary(is_light).lerp(bili_text_primary(is_light), q_hov_t),
                        TextAlign::Left,
                        true,
                        true,
                    );
                    r.pop_clip();
                    if let Some(bv) = bv_opt {
                        self.hit_regions.push(HitRegion {
                            rect: qr,
                            action: UiAction::Navigate(PageRoute::ContainerDetail {
                                kind: "bili-video".to_string(),
                                id: bv.to_string(),
                                title_hint: item.source_title.clone(),
                            }),
                        });
                    }
                }
            }
            y += card_h + gap;
        }
        y
    }

    /// Renders the native Bilibili Messages (`消息中心`) page.
    pub(in crate::app_ui) fn draw_bili_messages_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let col_w = w.min(1040.0);
        let x0 = x0 + ((w - col_w) * 0.5).max(0.0);
        let w = col_w;
        let unread = self.bili_social.unread;
        let total_unread = unread.total();

        r.draw_text(
            "消息中心",
            RectF::new(x0, y, (w - 110.0).max(140.0), 34.0),
            26.0,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        let logged_in = self.bili_is_logged_in();
        if logged_in {
            let sub = if total_unread > 0 {
                format!("{total_unread} 条未读消息")
            } else {
                "全部消息已读".to_string()
            };
            r.draw_text(
                &sub,
                RectF::new(x0, y + 34.0, (w - 110.0).max(140.0), 20.0),
                12.8,
                400,
                bili_text_secondary(is_light),
                TextAlign::Left,
                true,
                false,
            );
            self.draw_bili_pill_button(
                r,
                RectF::new(x0 + w - 82.0, y + 6.0, 82.0, 32.0),
                "bili_msg",
                "refresh",
                Some(SfIcon::Refresh),
                "刷新",
                false,
                UiAction::RefreshBiliMessages,
            );
            y += 66.0;
        } else {
            y += 42.0;
            y = self.draw_bili_login_prompt(
                r,
                x0,
                y,
                w,
                SfIcon::Bell,
                "登录后查看 B 站消息",
                "支持回复我的、@我的、收到的赞与系统通知",
            );
            return y + 110.0;
        }

        // 4-tab pill bar with per-tab unread badges.
        let active_tab = self.bili_social.msg_tab;
        let mut tx = x0;
        let tab_h = 34.0;
        for tab in BiliMessageTab::ALL {
            let label = tab.label();
            let count = unread_for_tab(unread, tab);
            let is_act = tab == active_tab;
            let lw = r.measure_single_line_text_width(label, 13.0, if is_act { 600 } else { 500 });
            let badge_extra = if count > 0 {
                let bs = format_unread_badge(count);
                (r.measure_single_line_text_width(&bs, 10.2, 700) + 10.0).max(18.0) + 6.0
            } else {
                0.0
            };
            let pw = lw + 28.0 + badge_extra;
            if tx > x0 && tx + pw > x0 + w {
                tx = x0;
                y += tab_h + 8.0;
            }
            let pr = RectF::new(tx, y, pw, tab_h);
            let hov = pr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bili_msg_tab", label), hov);
            r.fill_rounded_rect(
                pr,
                17.0,
                if is_act {
                    BILI_PINK.with_alpha(if is_light { 0.13 } else { 0.22 })
                } else {
                    bili_surface(is_light).lerp(bili_pill_hover(is_light), hov_t)
                },
            );
            r.stroke_rounded_rect(
                pr,
                17.0,
                if is_act { BILI_PINK.with_alpha(0.55) } else { bili_border(is_light) },
                1.0,
            );
            r.draw_text(
                label,
                RectF::new(pr.x + 14.0, pr.y, lw + 2.0, pr.h),
                13.0,
                if is_act { 600 } else { 500 },
                if is_act {
                    bili_pink_text(is_light)
                } else {
                    bili_text_secondary(is_light).lerp(bili_text_primary(is_light), hov_t)
                },
                TextAlign::Left,
                true,
                false,
            );
            if count > 0 {
                let bs = format_unread_badge(count);
                let bw = badge_extra - 6.0;
                let br = RectF::new(pr.x + 14.0 + lw + 6.0, pr.center_y() - 9.0, bw, 18.0);
                r.fill_rounded_rect(br, 9.0, BILI_PINK);
                r.draw_text(&bs, br, 10.2, 700, Color::rgb(255, 255, 255), TextAlign::Center, true, false);
            }
            self.hit_regions.push(HitRegion {
                rect: pr,
                action: UiAction::SelectBiliMessageTab(tab),
            });
            tx += pw + 10.0;
        }
        y += tab_h + 16.0;

        let loading = self.bili_social.msg_loading;
        let err_opt = self.bili_social.msg_error.clone();
        if self.bili_social.msg_items.is_empty() {
            if loading {
                y = self.draw_bili_centered_spinner(r, x0, y, w, "正在加载消息…");
            } else if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, false, UiAction::RefreshBiliMessages);
            } else {
                y = self.draw_bili_empty_card(r, x0, y, w, SfIcon::Bell, "暂无新消息");
            }
        } else {
            if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, true, UiAction::RefreshBiliMessages);
            }
            let owned = std::mem::take(&mut self.bili_social.msg_items);
            y = self.draw_bili_messages_list(r, x0, y, w, &owned);
            self.bili_social.msg_items = owned;
        }
        y + 110.0
    }

    fn draw_bili_dynamic_up_strip(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        ups: &[BiliDynamicUp],
    ) -> f32 {
        let is_light = Theme::is_light();
        let strip_h = 92.0;
        let strip = RectF::new(x0, y, w, strip_h);
        r.fill_rounded_rect(strip, 12.0, bili_surface(is_light));
        r.stroke_rounded_rect(strip, 12.0, bili_border(is_light), 1.0);

        let arrow_sz = 28.0;
        let arrow_y = strip.y + 34.0 - arrow_sz * 0.5;
        let prev_r = RectF::new(strip.x + 10.0, arrow_y, arrow_sz, arrow_sz);
        let next_r = RectF::new(strip.right() - 10.0 - arrow_sz, arrow_y, arrow_sz, arrow_sz);
        let track_x0 = strip.x + 44.0;
        let track_w = (strip.w - 88.0).max(64.0);

        let slot_w = 64.0;
        let slot_gap = 10.0;
        let divider_extra = 13.0;
        let up_area_w = (track_w - slot_w - divider_extra).max(0.0);
        let up_slots = if up_area_w >= slot_w {
            ((up_area_w + slot_gap) / (slot_w + slot_gap)).floor() as usize
        } else {
            0
        };
        let eff_up_slots = up_slots.max(1);
        self.bili_social.dyn_up_visible_slots = eff_up_slots;
        let max_offset = ups.len().saturating_sub(up_slots);
        let offset = self.bili_social.dyn_up_page_offset.min(max_offset);
        self.bili_social.dyn_up_page_offset = offset;
        let can_prev = offset > 0 && up_slots > 0;
        let can_next = up_slots > 0 && offset + up_slots < ups.len();

        let selected_mid = self.bili_social.dyn_selected_mid;

        // Slot 0: pinned `全部动态`.
        let mut sx = track_x0;
        let all_r = RectF::new(sx, strip.y + 10.0, slot_w, 72.0);
        let all_sel = selected_mid.is_none();
        let all_hov = all_r.contains(self.mouse_pos.0, self.mouse_pos.1);
        if all_hov {
            r.fill_rounded_rect(all_r, 8.0, bili_pill_bg(is_light));
        }
        let av_cx = all_r.center_x();
        let av_cy = all_r.y + 24.0;
        r.fill_circle(
            av_cx,
            av_cy,
            22.0,
            BILI_PINK.with_alpha(if is_light { 0.14 } else { 0.22 }),
        );
        r.draw_icon(
            SfIcon::Sparkles,
            RectF::new(av_cx - 10.0, av_cy - 10.0, 20.0, 20.0),
            BILI_PINK,
        );
        if all_sel {
            r.stroke_circle(av_cx, av_cy, 24.0, BILI_PINK, 2.0);
        }
        r.draw_text(
            "全部动态",
            RectF::new(all_r.x, all_r.y + 52.0, all_r.w, 16.0),
            11.2,
            if all_sel { 600 } else { 400 },
            if all_sel { bili_pink_text(is_light) } else { bili_text_secondary(is_light) },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: all_r,
            action: UiAction::SelectBiliDynamicUp(None),
        });
        sx += slot_w + 6.0;

        if up_slots > 0 {
            r.draw_line(sx, strip.y + 16.0, sx, strip.bottom() - 16.0, bili_border(is_light), 1.0);
            sx += 7.0;
            let track_clip = RectF::new(sx - 2.0, strip.y, (next_r.x - 4.0 - sx).max(0.0), strip.h);
            r.push_clip(track_clip);
            for up in ups.iter().skip(offset).take(up_slots) {
                let sr = RectF::new(sx, strip.y + 10.0, slot_w, 72.0);
                let is_sel = selected_mid == Some(up.mid);
                let s_hov = sr.contains(self.mouse_pos.0, self.mouse_pos.1);
                if s_hov {
                    r.fill_rounded_rect(sr, 8.0, bili_pill_bg(is_light));
                }
                let av_r = RectF::new(sr.center_x() - 22.0, sr.y + 2.0, 44.0, 44.0);
                self.draw_bili_avatar_circle(
                    r,
                    av_r,
                    up.avatar_url.as_deref(),
                    &up.name,
                    Color::rgb(96, 114, 140),
                    128,
                );
                if is_sel {
                    r.stroke_circle(av_r.center_x(), av_r.center_y(), 24.0, BILI_PINK, 2.0);
                }
                if up.has_update {
                    let dx = av_r.right() - 5.0;
                    let dy = av_r.y + 5.0;
                    r.fill_circle(dx, dy, 5.5, bili_surface(is_light));
                    r.fill_circle(dx, dy, 4.0, BILI_PINK);
                }
                let nr = RectF::new(sr.x, sr.y + 52.0, sr.w, 16.0);
                r.push_clip(nr);
                r.draw_text(
                    up.name.trim(),
                    nr,
                    11.2,
                    if is_sel { 600 } else { 400 },
                    if is_sel { bili_pink_text(is_light) } else { bili_text_secondary(is_light) },
                    TextAlign::Center,
                    true,
                    false,
                );
                r.pop_clip();
                if let Some(cr) = intersect_rect(sr, track_clip) {
                    self.hit_regions.push(HitRegion {
                        rect: cr,
                        action: UiAction::SelectBiliDynamicUp(Some(up.mid)),
                    });
                }
                sx += slot_w + slot_gap;
            }
            r.pop_clip();
        }

        // Bilibili-web style left/right circular pagination arrows
        for (br, icon, enabled, dir, key) in [
            (prev_r, SfIcon::ChevronLeft, can_prev, -1i32, "prev"),
            (next_r, SfIcon::ChevronRight, can_next, 1i32, "next"),
        ] {
            let hov = enabled && br.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("bdyn_up_nav", key), hov);
            let bg = if enabled {
                bili_pill_bg(is_light).lerp(bili_pill_hover(is_light), hov_t)
            } else {
                bili_pill_bg(is_light).with_alpha(0.32)
            };
            let bd = if enabled {
                bili_border(is_light)
            } else {
                bili_border(is_light).with_alpha(0.32)
            };
            let fg = if enabled {
                bili_text_primary(is_light).lerp(BILI_PINK, hov_t)
            } else {
                bili_text_muted(is_light).with_alpha(0.32)
            };
            r.fill_circle(br.center_x(), br.center_y(), arrow_sz * 0.5, bg);
            r.stroke_circle(br.center_x(), br.center_y(), arrow_sz * 0.5, bd, 0.9);
            r.draw_icon(icon, br.inset(7.0, 7.0), fg);
            if enabled {
                self.hit_regions.push(HitRegion {
                    rect: br,
                    action: UiAction::StepBiliDynamicUpStrip(dir),
                });
            }
        }

        strip.bottom() + 18.0
    }

    fn draw_bili_dynamic_items(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        items: &[BiliDynamicItem],
    ) -> f32 {
        let is_light = Theme::is_light();
        if self.bili_social.dyn_filter == BiliDynamicFilter::Video {
            let videos: Vec<_> = items.iter().filter_map(|it| it.video.as_ref()).collect();
            if videos.is_empty() {
                return self.draw_bili_empty_card(r, x0, y, w, SfIcon::Sparkles, "暂无视频动态");
            }
            let cols = bili_grid_columns(w);
            let gap_x = 16.0;
            let gap_y = 20.0;
            let col_w = ((w - gap_x * (cols - 1) as f32) / cols as f32).max(140.0);
            let card_h = (col_w * 9.0 / 16.0).round() + 68.0;
            for (i, video) in videos.iter().enumerate() {
                let row = i / cols;
                let col = i % cols;
                let cx = x0 + col as f32 * (col_w + gap_x);
                let cy = y + row as f32 * (card_h + gap_y);
                self.draw_bili_video_card(r, RectF::new(cx, cy, col_w, card_h), video, None, "bdyn_v");
            }
            return y + videos.len().div_ceil(cols) as f32 * (card_h + gap_y);
        }

        let win_h = r.logical_height();
        let feed_w = w;
        let fx = x0;
        let pad = 16.0;
        let body_indent = 50.0;
        let inner_w = (feed_w - pad * 2.0 - body_indent).max(140.0);

        for item in items {
            let ch = dynamic_card_height(item, inner_w);
            let card = RectF::new(fx, y, feed_w, ch);
            if card.bottom() >= -80.0 && card.y <= win_h + 120.0 {
                r.fill_rounded_rect(card, 12.0, bili_surface(is_light));
                r.stroke_rounded_rect(card, 12.0, bili_border(is_light), 1.0);

                // Author header.
                let av_r = RectF::new(card.x + pad, card.y + pad, 38.0, 38.0);
                self.draw_bili_avatar_circle(
                    r,
                    av_r,
                    item.author_avatar.as_deref(),
                    &item.author_name,
                    BILI_PINK,
                    128,
                );
                let bx = av_r.right() + 12.0;
                let mut cy = card.y + pad;
                r.draw_text(
                    item.author_name.trim(),
                    RectF::new(bx, cy, inner_w, 20.0),
                    14.2,
                    600,
                    bili_text_primary(is_light),
                    TextAlign::Left,
                    true,
                    false,
                );
                let time_lbl = if !item.pub_label.trim().is_empty() {
                    item.pub_label.trim().to_string()
                } else {
                    format_bili_pubdate(item.pub_ts, None)
                };
                if !time_lbl.is_empty() {
                    r.draw_text(
                        &time_lbl,
                        RectF::new(bx, cy + 20.0, inner_w, 16.0),
                        11.6,
                        400,
                        bili_text_muted(is_light),
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                cy += 42.0;

                // Body text.
                let text_lines = estimate_wrapped_lines(&item.text, inner_w, 13.8, 6);
                if text_lines > 0 {
                    let th = text_lines as f32 * 21.0;
                    let tr = RectF::new(bx, cy, inner_w, th);
                    r.push_clip(tr);
                    r.draw_text(
                        item.text.trim(),
                        tr,
                        13.8,
                        400,
                        bili_text_primary(is_light),
                        TextAlign::Left,
                        false,
                        true,
                    );
                    r.pop_clip();
                    cy += th + 10.0;
                }

                // Embedded clickable 16:9 video card.
                if let Some(ref vid) = item.video {
                    let vr = RectF::new(bx, cy, inner_w.min(640.0), 116.0);
                    let v_hov = vr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let v_hov_t = self.eval_hover_alpha(fnv1a_hover_key("bdyn_vc", &item.id), v_hov);
                    r.fill_rounded_rect(
                        vr,
                        8.0,
                        bili_pill_bg(is_light).lerp(bili_pill_hover(is_light), v_hov_t * 0.7),
                    );
                    r.stroke_rounded_rect(vr, 8.0, bili_border(is_light), 0.9);
                    let cov_w = (vr.w * 0.38).clamp(136.0, 204.0);
                    let cov = RectF::new(vr.x, vr.y, cov_w, vr.h);
                    r.fill_rounded_rect(cov, 8.0, Color::rgb(22, 24, 30));
                    if let Some(ref u) = vid.cover_url {
                        let trimmed = u.trim();
                        if !trimmed.is_empty() {
                            self.request_artwork_sized(r, trimmed, false, 480);
                            let _ = r.draw_rounded_artwork(trimmed, false, cov, 8.0, 1.0);
                        }
                    }
                    if vid.duration_sec > 0.0 {
                        let ds = format_bili_duration(vid.duration_sec);
                        let dw = r.measure_single_line_text_width(&ds, 10.6, 500) + 10.0;
                        let dr = RectF::new(cov.right() - dw - 6.0, cov.bottom() - 22.0, dw, 16.0);
                        r.fill_rounded_rect(dr, 4.0, Color::rgba(0, 0, 0, 0.70));
                        r.draw_mono_text(&ds, dr, 10.6, 500, Color::rgb(255, 255, 255), TextAlign::Center, true);
                    }
                    let info_x = cov.right() + 14.0;
                    let info_w = (vr.right() - info_x - 14.0).max(60.0);
                    let vtr = RectF::new(info_x, vr.y + 12.0, info_w, 40.0);
                    r.push_clip(vtr);
                    r.draw_text(
                        &vid.title,
                        vtr,
                        13.6,
                        600,
                        bili_text_primary(is_light).lerp(bili_pink_text(is_light), v_hov_t),
                        TextAlign::Left,
                        false,
                        true,
                    );
                    r.pop_clip();
                    let stats = if vid.play_count > 0 {
                        format!("{}播放 · {}弹幕", format_bili_count(vid.play_count), format_bili_count(vid.danmaku_count))
                    } else {
                        vid.author.trim().to_string()
                    };
                    if !stats.is_empty() {
                        r.draw_text(
                            &stats,
                            RectF::new(info_x, vr.y + 58.0, info_w, 18.0),
                            11.6,
                            400,
                            bili_text_muted(is_light),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    // Push card body first, then audio-only / watch-later buttons.
                    self.hit_regions.push(HitRegion {
                        rect: vr,
                        action: UiAction::PlayBiliVideo {
                            track: vid.track_input.clone(),
                            open_stage: true,
                        },
                    });
                    if info_w >= 110.0 {
                        let audio_btn = RectF::new(info_x, vr.bottom() - 32.0, 82.0, 24.0);
                        self.draw_bili_pill_button(
                            r,
                            audio_btn,
                            "bdyn_au",
                            &item.id,
                            Some(SfIcon::MusicNote),
                            "听音频",
                            false,
                            UiAction::PlayBiliVideo {
                                track: vid.track_input.clone(),
                                open_stage: false,
                            },
                        );
                    }
                    cy += vr.h + 12.0;
                }

                // Optional up to 3 image thumbnails.
                let img_n = item.images.len().min(3);
                if img_n > 0 {
                    let gap = 8.0;
                    let (tw, th) = if img_n == 1 {
                        (inner_w.min(240.0), 160.0)
                    } else {
                        let sz = ((inner_w.min(480.0) - gap * (img_n - 1) as f32) / img_n as f32)
                            .clamp(80.0, 154.0);
                        (sz, sz)
                    };
                    for (idx, img_url) in item.images.iter().take(img_n).enumerate() {
                        let ir = RectF::new(bx + idx as f32 * (tw + gap), cy, tw, th);
                        r.fill_rounded_rect(ir, 8.0, bili_pill_bg(is_light));
                        let trimmed = img_url.trim();
                        if !trimmed.is_empty() {
                            self.request_artwork_sized(r, trimmed, false, 400);
                            let _ = r.draw_rounded_artwork(trimmed, false, ir, 8.0, 1.0);
                        }
                        r.stroke_rounded_rect(ir, 8.0, bili_border(is_light), 0.75);
                    }
                    cy += th + 12.0;
                }

                // Optional quoted repost box.
                if has_forward_content(item) {
                    let fa = item.forward_author.as_deref().map(str::trim).unwrap_or("");
                    let ft = item.forward_text.as_deref().map(str::trim).unwrap_or("");
                    let fl = estimate_wrapped_lines(ft, (inner_w - 28.0).max(80.0), 12.6, 3);
                    let fh = 20.0 + if fa.is_empty() { 0.0 } else { 20.0 } + fl as f32 * 19.0;
                    let fr = RectF::new(bx, cy, inner_w, fh);
                    r.fill_rounded_rect(fr, 8.0, bili_pill_bg(is_light));
                    r.fill_rounded_rect(
                        RectF::new(fr.x + 8.0, fr.y + 10.0, 3.0, (fr.h - 20.0).max(12.0)),
                        1.5,
                        BILI_PINK.with_alpha(0.55),
                    );
                    let mut fy = fr.y + 10.0;
                    if !fa.is_empty() {
                        let fa_lbl = format!("@{fa}");
                        r.draw_text(
                            &fa_lbl,
                            RectF::new(fr.x + 18.0, fy, (fr.w - 28.0).max(40.0), 18.0),
                            12.4,
                            600,
                            bili_text_primary(is_light),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        fy += 20.0;
                    }
                    if fl > 0 {
                        let ftr = RectF::new(fr.x + 18.0, fy, (fr.w - 28.0).max(40.0), fl as f32 * 19.0);
                        r.push_clip(ftr);
                        r.draw_text(
                            ft,
                            ftr,
                            12.6,
                            400,
                            bili_text_secondary(is_light),
                            TextAlign::Left,
                            false,
                            true,
                        );
                        r.pop_clip();
                    }
                    cy += fh + 12.0;
                }

                // Bottom like & comment counters.
                let muted = bili_text_muted(is_light);
                let like_s = format_bili_count(item.like_count);
                let cmt_s = format_bili_count(item.comment_count);
                r.draw_icon(SfIcon::ThumbUp, RectF::new(bx, cy + 4.0, 13.0, 13.0), muted);
                r.draw_text(&like_s, RectF::new(bx + 18.0, cy, 68.0, 20.0), 12.0, 400, muted, TextAlign::Left, true, false);
                r.draw_icon(SfIcon::Comment, RectF::new(bx + 92.0, cy + 4.0, 13.0, 13.0), muted);
                r.draw_text(&cmt_s, RectF::new(bx + 110.0, cy, 68.0, 20.0), 12.0, 400, muted, TextAlign::Left, true, false);
            }
            y += ch + 14.0;
        }
        y
    }

    /// Renders the native Bilibili Dynamics (`动态`) page.
    pub(in crate::app_ui) fn draw_bili_dynamic_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let col_w = if self.bili_social.dyn_filter == BiliDynamicFilter::Video {
            w.min(1380.0)
        } else {
            w.min(920.0)
        };
        let x0 = x0 + ((w - col_w) * 0.5).max(0.0);
        let w = col_w;
        r.draw_text(
            "动态",
            RectF::new(x0, y, 88.0, 34.0),
            26.0,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        if !self.bili_is_logged_in() {
            y += 42.0;
            y = self.draw_bili_login_prompt(
                r,
                x0,
                y,
                w,
                SfIcon::Sparkles,
                "登录后查看关注 UP 主动态",
                "浏览关注 UP 主的视频更新与日常动态",
            );
            return y + 110.0;
        }

        // Filter segmented pills (`BiliDynamicFilter::ALL`: 视频 / 全部动态).
        let active_filter = self.bili_social.dyn_filter;
        let mut fx = x0 + 78.0;
        for filter in BiliDynamicFilter::ALL {
            let lbl = filter.label();
            let pw = (r.measure_single_line_text_width(lbl, 12.6, 600) + 24.0).max(74.0);
            if fx + pw < x0 + w - 90.0 {
                self.draw_bili_pill_button(
                    r,
                    RectF::new(fx, y + 3.0, pw, 30.0),
                    "bili_dyn_f",
                    lbl,
                    None,
                    lbl,
                    filter == active_filter,
                    UiAction::SelectBiliDynamicFilter(filter),
                );
                fx += pw + 8.0;
            }
        }
        self.draw_bili_pill_button(
            r,
            RectF::new(x0 + w - 82.0, y + 3.0, 82.0, 30.0),
            "bili_dyn",
            "refresh",
            Some(SfIcon::Refresh),
            "刷新",
            false,
            UiAction::RefreshBiliDynamic,
        );
        y += 48.0;

        // Followed UP horizontal avatar strip.
        let ups = std::mem::take(&mut self.bili_social.dyn_ups);
        y = self.draw_bili_dynamic_up_strip(r, x0, y, w, &ups);
        self.bili_social.dyn_ups = ups;

        let loading = self.bili_social.dyn_loading;
        let err_opt = self.bili_social.dyn_error.clone();
        if self.bili_social.dyn_items.is_empty() {
            if loading {
                y = if active_filter == BiliDynamicFilter::Video {
                    self.draw_bili_skeleton_grid(r, x0, y, w, 2)
                } else {
                    self.draw_bili_centered_spinner(r, x0, y, w, "正在加载动态…")
                };
            } else if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, false, UiAction::RefreshBiliDynamic);
            } else {
                y = self.draw_bili_empty_card(r, x0, y, w, SfIcon::Sparkles, "暂无动态");
            }
        } else {
            if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, true, UiAction::RefreshBiliDynamic);
            }
            let owned = std::mem::take(&mut self.bili_social.dyn_items);
            y = self.draw_bili_dynamic_items(r, x0, y, w, &owned);
            self.bili_social.dyn_items = owned;

            if self.bili_social.dyn_has_more || loading {
                y = self.draw_bili_load_more_button(
                    r,
                    x0,
                    y,
                    w,
                    "bili_dyn",
                    loading,
                    UiAction::LoadMoreBiliDynamic,
                );
            }
        }
        y + 110.0
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bili_load_more_button(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        key: &str,
        loading: bool,
        action: UiAction,
    ) -> f32 {
        let is_light = Theme::is_light();
        let btn = RectF::new(x0 + (w - 160.0) * 0.5, y + 6.0, 160.0, 36.0);
        let hov = !loading && btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key(key, "more"), hov);
        r.fill_rounded_rect(
            btn,
            18.0,
            bili_surface(is_light).lerp(bili_pill_hover(is_light), hov_t),
        );
        r.stroke_rounded_rect(btn, 18.0, bili_border(is_light), 1.0);
        if loading {
            r.draw_loading_spinner(btn.center_x() - 32.0, btn.center_y(), 7.5, self.spinner_phase, BILI_PINK);
            r.draw_text(
                "正在加载…",
                RectF::new(btn.center_x() - 18.0, btn.y, 88.0, btn.h),
                12.8,
                500,
                bili_text_secondary(is_light),
                TextAlign::Left,
                true,
                false,
            );
        } else {
            r.draw_text("加载更多", btn, 13.0, 500, bili_text_primary(is_light), TextAlign::Center, true, false);
            self.hit_regions.push(HitRegion { rect: btn, action });
        }
        y + 54.0
    }

    /// Page to continue a favourites detail page from, or `None` when all of it is shown.
    pub(in crate::app_ui) fn bili_fav_detail_next_page(&self, detail: &ContainerDetailData) -> Option<u32> {
        if detail.kind != "bili-fav" {
            return None;
        }
        let more = &self.bili_social.fav_detail_more;
        let shown = detail.tracks.len();
        if more.folder_id == detail.id && more.shown == shown {
            return more.next_page;
        }
        let first_batch = bilibili_api::BILI_FAV_PAGES_PER_BATCH;
        bilibili_api::fav_detail_next_page(&detail.id).unwrap_or_else(|| {
            // From the cache: unknown, but a folder this long probably goes on.
            (shown > (first_batch as usize - 1) * 40).then_some(first_batch + 1)
        })
    }

    pub(in crate::app_ui) fn draw_bili_fav_detail_more(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        detail: &ContainerDetailData,
    ) -> f32 {
        if self.bili_fav_detail_next_page(detail).is_none() {
            return y;
        }
        let more = &self.bili_social.fav_detail_more;
        let loading = more.loading && more.folder_id == detail.id;
        self.draw_bili_load_more_button(
            r,
            x0,
            y + 6.0,
            w,
            "bili_fav_detail",
            loading,
            UiAction::LoadMoreBiliFavDetail,
        )
    }

    fn draw_bili_favorite_tracks_grid(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        tracks: &[AgentTrackInput],
    ) -> f32 {
        self.draw_bili_video_track_grid(r, x0, y, w, tracks, "bfav")
    }

    /// Renders the native Bilibili Favorites (`我的收藏`) page.
    pub(in crate::app_ui) fn draw_bili_favorites_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        r.draw_text(
            "我的收藏",
            RectF::new(x0, y, (w - 200.0).max(120.0), 34.0),
            26.0,
            700,
            bili_text_primary(is_light),
            TextAlign::Left,
            true,
            false,
        );
        if !self.bili_is_logged_in() {
            y += 42.0;
            y = self.draw_bili_login_prompt(
                r,
                x0,
                y,
                w,
                SfIcon::Star,
                "登录后查看与管理 B 站收藏夹",
                "浏览你的 B 站收藏夹，一键播放视频或纯音频",
            );
            return y + 110.0;
        }

        let ref_r = RectF::new(x0 + w - 82.0, y + 2.0, 82.0, 30.0);
        let tv_r = RectF::new(ref_r.x - 102.0, y + 2.0, 94.0, 30.0);
        self.draw_bili_pill_button(
            r,
            tv_r,
            "bili_fav",
            "toview",
            Some(SfIcon::PlaylistGrid),
            "稍后再看",
            false,
            UiAction::Navigate(PageRoute::ContainerDetail {
                kind: "bili-toview".to_string(),
                id: "toview".to_string(),
                title_hint: "稍后再看".to_string(),
            }),
        );
        self.draw_bili_pill_button(
            r,
            ref_r,
            "bili_fav",
            "refresh",
            Some(SfIcon::Refresh),
            "刷新",
            false,
            UiAction::RefreshBiliFavorites,
        );
        y += 48.0;

        // Folder selector strip (wrapping pills from `fav_folders`, falling back to `sidebar_playlists`).
        let folders: Vec<(String, String)> = if !self.bili_social.fav_folders.is_empty() {
            self.bili_social
                .fav_folders
                .iter()
                .map(|f| (f.id.clone(), f.title.clone()))
                .collect()
        } else {
            let bili_only: Vec<(String, String)> = self
                .sidebar_playlists
                .iter()
                .filter(|p| p.kind == "bili-fav")
                .map(|p| (p.id.clone(), p.title.clone()))
                .collect();
            if !bili_only.is_empty() {
                bili_only
            } else {
                self.sidebar_playlists
                    .iter()
                    .map(|p| (p.id.clone(), p.title.clone()))
                    .collect()
            }
        };

        if !folders.is_empty() {
            let selected_id = self.bili_social.fav_selected_id.clone();
            let mut px = x0;
            let pill_h = 32.0;
            let gap_x = 8.0;
            let gap_y = 8.0;
            for (idx, (id, title)) in folders.iter().enumerate() {
                let is_act = if selected_id.is_empty() {
                    idx == 0
                } else {
                    selected_id == *id
                };
                let pw = (r.measure_single_line_text_width(title, 12.6, 600) + 44.0)
                    .clamp(72.0, 240.0);
                if px > x0 && px + pw > x0 + w {
                    px = x0;
                    y += pill_h + gap_y;
                }
                self.draw_bili_pill_button(
                    r,
                    RectF::new(px, y, pw, pill_h),
                    "bili_fav_f",
                    id,
                    Some(SfIcon::Folder),
                    title,
                    is_act,
                    UiAction::SelectBiliFavoriteFolder(id.clone()),
                );
                px += pw + gap_x;
            }
            y += pill_h + 18.0;
        }

        let loading = self.bili_social.fav_loading;
        let err_opt = self.bili_social.fav_error.clone();
        if self.bili_social.fav_tracks.is_empty() {
            if loading {
                y = self.draw_bili_skeleton_grid(r, x0, y, w, 2);
            } else if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, false, UiAction::RefreshBiliFavorites);
            } else {
                y = self.draw_bili_empty_card(r, x0, y, w, SfIcon::Star, "该收藏夹暂无视频");
            }
        } else {
            if let Some(ref err) = err_opt {
                y = self.draw_bili_error_card(r, x0, y, w, err, true, UiAction::RefreshBiliFavorites);
            }
            let owned = std::mem::take(&mut self.bili_social.fav_tracks);
            y = self.draw_bili_favorite_tracks_grid(r, x0, y, w, &owned);
            self.bili_social.fav_tracks = owned;
        }
        if self.bili_social.fav_next_page.is_some()
            && (!loading || !self.bili_social.fav_tracks.is_empty())
        {
            y = self.draw_bili_load_more_button(
                r,
                x0,
                y,
                w,
                "bili_fav",
                loading,
                UiAction::LoadMoreBiliFavorites,
            );
        }
        y + 110.0
    }
}
