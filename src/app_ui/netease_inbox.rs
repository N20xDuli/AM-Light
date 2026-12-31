//! NetEase Cloud Music Private Messages (`私信`), Comments (`评论`), Mentions (`@我`), and Notices (`通知`)
//! popover modal, plus lightweight `创建歌单` modal for the sidebar `+` button.
//!
//! Styled as a clean solid surface (zero Liquid Glass) matching AM-Light's Settings/What's New dialogs,
//! with full dark & light mode parity and continuous squircle corners.

use super::*;
use crate::netease_api::{
    NeMsgUnreadCounts, NeNoticeItem, NePrivateConversation, NePrivateMessageItem,
};

#[derive(Clone, Debug)]
pub struct NetEaseInboxUiState {
    /// Counts sign-ins and sign-outs, so that answers for the previous account are dropped.
    pub account: u64,
    pub open: bool,
    /// `0` = 私信, `1` = 评论, `2` = @我, `3` = 通知
    pub active_tab: u8,
    pub modal_rect: RectF,
    pub unread: NeMsgUnreadCounts,
    pub conversations: Vec<NePrivateConversation>,
    pub comments: Vec<NeNoticeItem>,
    pub mentions: Vec<NeNoticeItem>,
    pub notices: Vec<NeNoticeItem>,
    pub loading: bool,
    pub error: Option<String>,
    /// Active private chat thread `(peer_uid, nickname, avatar_url)`.
    pub active_thread: Option<(u64, String, Option<String>)>,
    pub thread_messages: Vec<NePrivateMessageItem>,
    pub thread_loading: bool,
    pub composer_text: String,
    /// Whom the text in the box is for.
    pub composer_peer: u64,
    pub composer_focused: bool,
    pub sending: bool,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    /// The next frame shows the newest message of the thread.
    pub scroll_to_end: bool,
    pub last_unread_poll: Option<Instant>,
    pub create_playlist_open: bool,
    pub create_playlist_name: String,
    pub create_playlist_busy: bool,
}

impl Default for NetEaseInboxUiState {
    fn default() -> Self {
        Self {
            account: 0,
            open: false,
            active_tab: 0,
            modal_rect: RectF::default(),
            unread: NeMsgUnreadCounts::default(),
            conversations: Vec::new(),
            comments: Vec::new(),
            mentions: Vec::new(),
            notices: Vec::new(),
            loading: false,
            error: None,
            active_thread: None,
            thread_messages: Vec::new(),
            thread_loading: false,
            composer_text: String::new(),
            composer_peer: 0,
            composer_focused: false,
            sending: false,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            scroll_to_end: false,
            last_unread_poll: None,
            create_playlist_open: false,
            create_playlist_name: String::new(),
            create_playlist_busy: false,
        }
    }
}

impl NetEaseInboxUiState {
    /// Forgets everything of the account that was signed in.
    pub fn reset(&mut self) {
        *self = Self { account: self.account.wrapping_add(1), ..Self::default() };
    }

    pub fn open_thread(&mut self, peer_uid: u64, nickname: String, avatar_url: Option<String>) {
        self.active_thread = Some((peer_uid, nickname, avatar_url));
        self.thread_messages.clear();
        // What was typed for somebody else must not be sent to this person.
        if self.composer_peer != peer_uid {
            self.composer_text.clear();
            self.composer_peer = peer_uid;
        }
        self.composer_focused = true;
        self.scroll_y = 0.0;
    }

    /// Takes the typed text to send it. The box is free for the next message at once.
    pub fn take_message(&mut self) -> Option<(u64, String)> {
        let peer_uid = self.active_thread.as_ref()?.0;
        let text = self.composer_text.trim().to_string();
        if text.is_empty() || self.sending {
            return None;
        }
        self.composer_text.clear();
        self.sending = true;
        Some((peer_uid, text))
    }

    /// Puts a message that was not sent back into the box it came from, unless a new one is there.
    /// The box keeps its text while the list is shown.
    pub fn give_back_message(&mut self, peer_uid: u64, text: String) {
        if self.composer_peer == peer_uid && self.composer_text.is_empty() {
            self.composer_text = text;
        }
    }

    /// The answer for one tab. The user may be looking at another one by now, which is still
    /// loading or has an error of its own.
    pub fn finish_tab_load(&mut self, tab: u8, res: Result<(), String>) {
        if tab == self.active_tab {
            self.loading = false;
            self.error = res.err();
        }
    }

    pub fn is_open_thread(&self, peer_uid: u64) -> bool {
        self.active_thread.as_ref().is_some_and(|t| t.0 == peer_uid)
    }

    pub fn scroll_by(&mut self, delta_px: f32) {
        self.scroll_y = (self.scroll_y - delta_px).clamp(0.0, self.max_scroll_y);
    }

    pub fn push_composer_char(&mut self, ch: char) {
        if self.composer_text.chars().count() < 280 && !ch.is_control() {
            self.composer_text.push(ch);
        }
    }

    pub fn pop_composer_char(&mut self) {
        self.composer_text.pop();
    }
}

fn push_clipped(hits: &mut Vec<HitRegion>, clip: RectF, rect: RectF, action: UiAction) {
    if let Some(r) = intersect_rect(clip, rect) {
        hits.push(HitRegion { rect: r, action });
    }
}

fn draw_verified_v_badge(r: &mut D2DRenderer, avatar: RectF, ring_bg: Color) {
    let cx = avatar.right() - 6.0;
    let cy = avatar.bottom() - 6.0;
    r.fill_circle(cx, cy, 8.2, ring_bg);
    r.fill_circle(cx, cy, 6.8, Color::rgb(236, 65, 65));
    r.draw_text_raw(
        "V",
        RectF::new(cx - 6.0, cy - 6.5, 12.0, 13.0),
        8.6,
        800,
        Color::rgb(255, 255, 255),
        TextAlign::Center,
        true,
        false,
    );
}

fn draw_unread_pill(r: &mut D2DRenderer, cx: f32, cy: f32, count: u32) {
    if count == 0 {
        return;
    }
    let text = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    let h = 16.5f32;
    let w = if text.len() == 1 {
        h
    } else {
        (r.measure_single_line_text_width(&text, 10.0, 700).ceil() + 9.0).max(h)
    };
    let pill = RectF::new(cx - w * 0.5, cy - h * 0.5, w, h);
    r.fill_rounded_rect(pill, h * 0.5, Color::rgb(236, 65, 65));
    r.draw_text_raw(
        &text,
        pill,
        10.0,
        700,
        Color::rgb(255, 255, 255),
        TextAlign::Center,
        true,
        false,
    );
}

impl AppUi {
    /// Dispatches background polling for NetEase unread message counts (throttled every 60s).
    pub(in crate::app_ui) fn maybe_poll_netease_unread_counts(&mut self) {
        if self.settings.playback_backend != PlaybackBackend::NetEase
            || !self.netease_account.logged_in
            || !netease_api::has_music_u_cookie(&self.settings.netease_cookie)
        {
            return;
        }
        let due = self
            .ne_inbox
            .last_unread_poll
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60));
        if !due {
            return;
        }
        self.ne_inbox.last_unread_poll = Some(Instant::now());
        let account = self.ne_inbox.account;
        let ck = self.settings.netease_cookie.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            if let Ok(counts) = netease_api::fetch_msg_unread_counts(&ck).await {
                let _ = tx.send(AsyncMsg::NetEaseInboxUnreadLoaded { account, counts });
                Self::post_ui_wake(hwnd);
            }
        });
    }

    pub(in crate::app_ui) fn dispatch_netease_inbox_tab_fetch(&mut self, tab: u8) {
        let ck = self.settings.netease_cookie.clone();
        if !netease_api::has_music_u_cookie(&ck) {
            self.ne_inbox.loading = false;
            self.ne_inbox.error = Some("请先登录网易云账号".to_string());
            return;
        }
        let uid = self.settings.netease_uid;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let account = self.ne_inbox.account;
        self.ne_inbox.loading = true;
        self.ne_inbox.error = None;
        self.rt.spawn(async move {
            match tab {
                0 => {
                    let res = netease_api::fetch_private_conversations(&ck, 0, 30).await;
                    let _ = tx.send(AsyncMsg::NetEaseInboxConversationsLoaded { account, res });
                }
                1 => {
                    let res = netease_api::fetch_comment_notices(&ck, uid, 30).await;
                    let _ = tx.send(AsyncMsg::NetEaseInboxNoticesLoaded { account, tab: 1, res });
                }
                2 => {
                    let res = netease_api::fetch_at_mentions(&ck, 30).await;
                    let _ = tx.send(AsyncMsg::NetEaseInboxNoticesLoaded { account, tab: 2, res });
                }
                _ => {
                    let res = netease_api::fetch_system_notices(&ck, 30).await;
                    let _ = tx.send(AsyncMsg::NetEaseInboxNoticesLoaded { account, tab: 3, res });
                }
            }
            Self::post_ui_wake(hwnd);
            if let Ok(counts) = netease_api::fetch_msg_unread_counts(&ck).await {
                let _ = tx.send(AsyncMsg::NetEaseInboxUnreadLoaded { account, counts });
                Self::post_ui_wake(hwnd);
            }
        });
    }

    pub(in crate::app_ui) fn dispatch_netease_inbox_thread_fetch(&mut self, peer_uid: u64) {
        let ck = self.settings.netease_cookie.clone();
        let self_uid = self.settings.netease_uid;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let account = self.ne_inbox.account;
        self.ne_inbox.thread_loading = true;
        self.rt.spawn(async move {
            let res = netease_api::fetch_private_history(&ck, peer_uid, self_uid, 40).await;
            let _ = tx.send(AsyncMsg::NetEaseInboxThreadLoaded { account, peer_uid, res });
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn draw_netease_inbox_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        if !self.ne_inbox.open {
            self.ne_inbox.modal_rect = RectF::default();
            return;
        }
        let is_light = Theme::is_light();
        let accent = PlaybackBackend::NetEase.accent_color();
        let name_blue = if is_light {
            Color::rgb(82, 122, 178)
        } else {
            Color::rgb(138, 180, 248)
        };
        let panel_bg = if is_light {
            Color::rgb(255, 255, 255)
        } else {
            Theme::settings_canvas_bg().with_alpha(1.0)
        };

        // Light scrim so clicking outside cleanly closes the popover
        r.fill_rect(win_rect, Theme::scrim(if is_light { 0.14 } else { 0.34 }));
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::CloseNetEaseInbox,
        });

        let pw = 392.0f32.min((win_rect.w - 28.0).max(280.0));
        let ph = 548.0f32.min((win_rect.h - 80.0).max(320.0));
        let anchor = self.ne_inbox_btn_anchor;
        let (mx, my) = if anchor.w > 1.0 && win_rect.w >= 520.0 {
            let x = (anchor.right() - pw + 8.0)
                .clamp(win_rect.x + 14.0, (win_rect.right() - pw - 14.0).max(win_rect.x + 14.0));
            let y = (anchor.bottom() + 8.0)
                .clamp(win_rect.y + 44.0, (win_rect.bottom() - ph - 14.0).max(win_rect.y + 44.0));
            (x, y)
        } else {
            (win_rect.center_x() - pw * 0.5, win_rect.center_y() - ph * 0.5)
        };
        let modal = RectF::new(mx, my, pw, ph);
        self.ne_inbox.modal_rect = modal;
        self.hit_regions.push(HitRegion {
            rect: modal,
            action: UiAction::SwallowClick,
        });

        let radius = 16.0f32;
        if !is_light {
            r.fill_rounded_rect(
                RectF::new(modal.x, modal.y + 8.0, modal.w, modal.h),
                radius,
                Color::rgba(0, 0, 0, 0.42),
            );
        }
        let pushed_clip = r.push_rounded_clip(modal, radius);
        r.fill_rect(modal, panel_bg);

        let inner_x = modal.x + 18.0;
        let inner_w = modal.w - 36.0;
        let header_h = 52.0f32;

        let mut inbox = std::mem::take(&mut self.ne_inbox);
        if let Some((peer_uid, ref peer_name, ref peer_av)) = inbox.active_thread.clone() {
            // ================= THREAD DETAIL VIEW =================
            let back_r = RectF::new(modal.x + 12.0, modal.y + 11.0, 30.0, 30.0);
            let back_hov = back_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            if back_hov {
                r.fill_rounded_rect(back_r, 8.0, Theme::row_hover());
            }
            r.draw_icon(SfIcon::ChevronLeft, back_r.inset(7.5, 7.5), Theme::text_primary());
            self.hit_regions.push(HitRegion {
                rect: back_r,
                action: UiAction::NetEaseInboxBackToList,
            });
            let av_r = RectF::new(back_r.right() + 6.0, modal.y + 11.0, 30.0, 30.0);
            let drew_av = peer_av
                .as_deref()
                .filter(|u| !u.is_empty())
                .is_some_and(|u| {
                    self.request_artwork_sized(r, u, false, 160);
                    r.draw_rounded_artwork(u, false, av_r, 15.0, 1.0)
                });
            if !drew_av {
                r.fill_rounded_rect(av_r, 15.0, accent.with_alpha(0.32));
            }
            r.draw_text_raw(
                peer_name,
                RectF::new(av_r.right() + 10.0, modal.y + 12.0, modal.right() - av_r.right() - 62.0, 28.0),
                14.5,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let close_r = RectF::new(modal.right() - 42.0, modal.y + 12.0, 28.0, 28.0);
            self.draw_inbox_close_btn(r, close_r);
            r.draw_line(modal.x, modal.y + header_h, modal.right(), modal.y + header_h, Theme::separator(), 1.0);

            let composer_h = 56.0f32;
            let body_r = RectF::new(modal.x, modal.y + header_h, modal.w, modal.h - header_h - composer_h);
            let now_sec = current_unix_sec();
            let bubble_max_w = (inner_w * 0.74).max(160.0);
            let bubble_h = |r: &mut D2DRenderer, msg: &NePrivateMessageItem| {
                let txt_h = r
                    .measure_wrapped_text_height(&msg.text, bubble_max_w - 22.0, 12.6, 400)
                    .ceil()
                    .max(18.0);
                let invite_h = if msg.invite_room_id.is_some() { 36.0 } else { 0.0 };
                (txt_h, txt_h + 16.0 + invite_h)
            };
            if std::mem::take(&mut inbox.scroll_to_end) {
                let time_h = |m: &NePrivateMessageItem| if m.time_ms > 0 { 16.0 } else { 0.0 };
                let total_h: f32 = (inbox.thread_messages.iter())
                    .map(|m| time_h(m) + bubble_h(r, m).1 + 12.0)
                    .sum();
                inbox.scroll_y = (total_h + 12.0 - body_r.h).max(0.0);
            }
            let mut cy = body_r.y + 12.0 - inbox.scroll_y;
            let start_y = cy;

            r.push_clip(body_r);
            if inbox.thread_loading && inbox.thread_messages.is_empty() {
                r.draw_text(
                    "正在加载聊天记录...",
                    body_r,
                    12.5,
                    400,
                    Theme::text_muted(),
                    TextAlign::Center,
                    true,
                    false,
                );
            } else if inbox.thread_messages.is_empty() {
                r.draw_text(
                    "暂无私信记录，发条消息打个招呼吧",
                    body_r,
                    12.5,
                    400,
                    Theme::text_muted(),
                    TextAlign::Center,
                    true,
                    false,
                );
            } else {
                for msg in &inbox.thread_messages {
                    let has_invite = msg.invite_room_id.is_some();
                    let (txt_h, bh) = bubble_h(r, msg);
                    let bw = (r.measure_single_line_text_width(&msg.text, 12.6, 400).ceil() + 24.0)
                        .clamp(if has_invite { 164.0 } else { 48.0 }, bubble_max_w);
                    let bx = if msg.is_self {
                        inner_x + inner_w - bw
                    } else {
                        inner_x
                    };
                    let time_s = netease_api::format_relative_msg_time(now_sec, msg.time_ms);
                    if !time_s.is_empty() {
                        r.draw_text_raw(
                            &time_s,
                            RectF::new(inner_x, cy, inner_w, 14.0),
                            10.2,
                            400,
                            Theme::text_muted(),
                            if msg.is_self { TextAlign::Right } else { TextAlign::Left },
                            true,
                            false,
                        );
                        cy += 16.0;
                    }
                    let bubble = RectF::new(bx, cy, bw, bh);
                    if bubble.bottom() >= body_r.y && bubble.y <= body_r.bottom() {
                        let fill = if msg.is_self {
                            accent
                        } else if is_light {
                            Color::rgb(240, 242, 246)
                        } else {
                            Color::rgba(255, 255, 255, 0.10)
                        };
                        let fg = if msg.is_self {
                            Theme::on_accent(accent)
                        } else {
                            Theme::text_primary()
                        };
                        r.fill_rounded_rect(bubble, 12.0, fill);
                        r.draw_text_raw(
                            &msg.text,
                            RectF::new(bubble.x + 11.0, bubble.y + 8.0, bubble.w - 22.0, txt_h + 2.0),
                            12.6,
                            400,
                            fg,
                            TextAlign::Left,
                            false,
                            true,
                        );
                        if let Some(ref room_id) = msg.invite_room_id {
                            let jbtn = RectF::new(bubble.x + 11.0, bubble.bottom() - 32.0, 96.0, 24.0);
                            let jhov = body_r.contains(self.mouse_pos.0, self.mouse_pos.1)
                                && jbtn.contains(self.mouse_pos.0, self.mouse_pos.1);
                            r.fill_rounded_rect(
                                jbtn,
                                7.0,
                                if msg.is_self {
                                    Color::rgba(255, 255, 255, if jhov { 0.30 } else { 0.22 })
                                } else {
                                    accent.with_alpha(if jhov { 0.92 } else { 1.0 })
                                },
                            );
                            r.draw_text(
                                "加入一起听",
                                jbtn,
                                11.2,
                                600,
                                Color::rgb(255, 255, 255),
                                TextAlign::Center,
                                true,
                                false,
                            );
                            push_clipped(
                                &mut self.hit_regions,
                                body_r,
                                jbtn,
                                UiAction::LtJoinInvite {
                                    room_id: room_id.clone(),
                                    inviter_id: (!msg.is_self).then_some(peer_uid),
                                },
                            );
                        }
                    }
                    cy += bh + 12.0;
                }
            }
            r.pop_clip();
            let total_h = (cy - start_y + 12.0).max(0.0);
            inbox.max_scroll_y = (total_h - body_r.h).max(0.0);
            inbox.scroll_y = inbox.scroll_y.clamp(0.0, inbox.max_scroll_y);

            // Bottom composer bar
            let comp_y = modal.bottom() - composer_h;
            r.draw_line(modal.x, comp_y, modal.right(), comp_y, Theme::separator(), 1.0);
            let send_w = 62.0f32;
            let input_r = RectF::new(inner_x, comp_y + 11.0, inner_w - send_w - 8.0, 34.0);
            r.fill_rounded_rect(
                input_r,
                9.0,
                if is_light {
                    Color::rgb(244, 245, 248)
                } else {
                    Color::rgba(255, 255, 255, 0.08)
                },
            );
            if inbox.composer_focused {
                r.stroke_rounded_rect_inset(input_r, 9.0, accent.with_alpha(0.65), 1.0);
            }
            let display = if inbox.composer_text.is_empty() {
                "输入私信内容，Enter 发送"
            } else {
                inbox.composer_text.as_str()
            };
            if inbox.composer_text.is_empty() {
                r.draw_text(
                    display,
                    input_r.inset(10.0, 0.0),
                    12.4,
                    400,
                    Theme::text_muted(),
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                r.draw_text_raw(
                    display,
                    input_r.inset(10.0, 0.0),
                    12.4,
                    400,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            self.hit_regions.push(HitRegion {
                rect: input_r,
                action: UiAction::NetEaseInboxFocusComposer,
            });
            let send_r = RectF::new(input_r.right() + 8.0, comp_y + 11.0, send_w, 34.0);
            let can_send = !inbox.sending && !inbox.composer_text.trim().is_empty();
            let shov = can_send && send_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.fill_rounded_rect(
                send_r,
                9.0,
                if can_send {
                    if shov { accent.lerp(Color::rgb(0, 0, 0), 0.10) } else { accent }
                } else {
                    Theme::control_fill()
                },
            );
            r.draw_text(
                "发送",
                send_r,
                12.6,
                600,
                if can_send { Theme::on_accent(accent) } else { Theme::text_muted() },
                TextAlign::Center,
                true,
                false,
            );
            if can_send {
                self.hit_regions.push(HitRegion {
                    rect: send_r,
                    action: UiAction::NetEaseInboxSend,
                });
            }
        } else {
            // ================= 4-TAB LIST VIEW (`私信` | `评论` | `@我` | `通知` + `一键全读`) =================
            let tabs = [
                (0u8, "私信", inbox.unread.private_msg),
                (1u8, "评论", inbox.unread.comment),
                (2u8, "@我", inbox.unread.forward),
                (3u8, "通知", inbox.unread.notice),
            ];
            let mut tx = inner_x;
            for (ti, lbl, badge_n) in tabs {
                let sel = inbox.active_tab == ti;
                let tr_lbl = i18n::translate_ui_text(lbl);
                let tw = r.measure_single_line_text_width(&tr_lbl, 15.0, if sel { 700 } else { 500 }).ceil() + 14.0;
                let tab_r = RectF::new(tx, modal.y + 12.0, tw, 32.0);
                let thov = tab_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                r.draw_text(
                    lbl,
                    tab_r,
                    15.0,
                    if sel { 700 } else { 500 },
                    if sel {
                        Theme::text_primary()
                    } else {
                        Theme::text_secondary().lerp(Theme::text_primary(), if thov { 0.6 } else { 0.0 })
                    },
                    TextAlign::Center,
                    true,
                    false,
                );
                if ti == 0 && badge_n > 0 {
                    draw_unread_pill(r, tab_r.right() - 2.0, tab_r.y + 4.0, badge_n);
                } else if badge_n > 0 {
                    r.fill_circle(tab_r.right() - 2.0, tab_r.y + 6.0, 3.6, Color::rgb(236, 65, 65));
                }
                if sel {
                    r.fill_rounded_rect(
                        RectF::new(tab_r.center_x() - 10.0, modal.y + header_h - 4.0, 20.0, 2.8),
                        1.4,
                        accent,
                    );
                }
                self.hit_regions.push(HitRegion {
                    rect: tab_r,
                    action: UiAction::NetEaseInboxSetTab(ti),
                });
                tx += tw + 10.0;
            }
            // Right-aligned `一键全读` button
            let read_all_r = RectF::new(modal.right() - 88.0, modal.y + 14.0, 74.0, 26.0);
            let rhov = read_all_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            if rhov {
                r.fill_rounded_rect(read_all_r, 7.0, Theme::row_hover());
            }
            r.draw_text(
                "一键全读",
                read_all_r,
                11.8,
                500,
                Theme::text_secondary().lerp(Theme::text_primary(), if rhov { 0.8 } else { 0.0 }),
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: read_all_r,
                action: UiAction::NetEaseInboxMarkAllRead,
            });
            r.draw_line(modal.x, modal.y + header_h, modal.right(), modal.y + header_h, Theme::separator(), 1.0);

            let body_r = RectF::new(modal.x, modal.y + header_h, modal.w, modal.h - header_h);
            let start_y = body_r.y - inbox.scroll_y;
            let mut cy = start_y;
            let now_sec = current_unix_sec();

            r.push_clip(body_r);
            if let Some(ref err) = inbox.error {
                r.draw_text(err, RectF::new(inner_x, body_r.y + 80.0, inner_w, 40.0), 13.0, 500, Theme::text_secondary(), TextAlign::Center, false, true);
                let retry_r = RectF::new(modal.center_x() - 48.0, body_r.y + 128.0, 96.0, 32.0);
                r.fill_rounded_rect(retry_r, 8.0, accent);
                r.draw_text("重试", retry_r, 12.6, 600, Theme::on_accent(accent), TextAlign::Center, true, false);
                push_clipped(&mut self.hit_regions, body_r, retry_r, UiAction::NetEaseInboxRefresh);
            } else if inbox.active_tab == 0 {
                if inbox.loading && inbox.conversations.is_empty() {
                    r.draw_text("正在加载私信...", body_r, 12.8, 400, Theme::text_muted(), TextAlign::Center, true, false);
                } else if inbox.conversations.is_empty() {
                    r.draw_text("暂无私信", body_r, 13.0, 400, Theme::text_muted(), TextAlign::Center, true, false);
                } else {
                    const ROW_H: f32 = 68.0;
                    for conv in &inbox.conversations {
                        let row = RectF::new(modal.x, cy, modal.w, ROW_H);
                        if row.bottom() >= body_r.y && row.y <= body_r.bottom() {
                            let hov = body_r.contains(self.mouse_pos.0, self.mouse_pos.1)
                                && row.contains(self.mouse_pos.0, self.mouse_pos.1);
                            if hov {
                                r.fill_rect(row, Theme::row_hover());
                            }
                            let av_r = RectF::new(inner_x, row.y + 12.0, 44.0, 44.0);
                            let drew_av = conv
                                .avatar_url
                                .as_deref()
                                .filter(|u| !u.is_empty())
                                .is_some_and(|u| {
                                    self.request_artwork_sized(r, u, false, 160);
                                    r.draw_rounded_artwork(u, false, av_r, 22.0, 1.0)
                                });
                            if !drew_av {
                                r.fill_rounded_rect(av_r, 22.0, accent.with_alpha(0.28));
                                r.draw_icon(SfIcon::PersonSquare, av_r.inset(12.0, 12.0), accent);
                            }
                            if conv.is_verified {
                                draw_verified_v_badge(r, av_r, panel_bg);
                            }
                            let time_s = netease_api::format_relative_msg_time(now_sec, conv.last_msg_time_ms);
                            let time_w = 72.0f32;
                            let tx = av_r.right() + 12.0;
                            let name_w = (modal.right() - 18.0 - tx - time_w - 6.0).max(80.0);
                            r.draw_text_raw(
                                &conv.nickname,
                                RectF::new(tx, row.y + 12.0, name_w, 20.0),
                                13.8,
                                500,
                                name_blue,
                                TextAlign::Left,
                                true,
                                false,
                            );
                            r.draw_text_raw(
                                &time_s,
                                RectF::new(modal.right() - 18.0 - time_w, row.y + 13.0, time_w, 18.0),
                                11.2,
                                400,
                                Theme::text_muted(),
                                TextAlign::Right,
                                true,
                                false,
                            );
                            let prev_w = (modal.right() - 18.0 - tx - if conv.new_msg_count > 0 { 28.0 } else { 0.0 }).max(80.0);
                            r.draw_text_raw(
                                &conv.last_msg_preview,
                                RectF::new(tx, row.y + 36.0, prev_w, 18.0),
                                12.2,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                            if conv.new_msg_count > 0 {
                                draw_unread_pill(r, modal.right() - 26.0, row.y + 45.0, conv.new_msg_count);
                            }
                            r.draw_line(tx, row.bottom(), modal.right() - 18.0, row.bottom(), Theme::separator(), 0.7);
                            push_clipped(
                                &mut self.hit_regions,
                                body_r,
                                row,
                                UiAction::NetEaseInboxOpenThread {
                                    peer_uid: conv.user_id,
                                    nickname: conv.nickname.clone(),
                                    avatar_url: conv.avatar_url.clone(),
                                },
                            );
                        }
                        cy += ROW_H;
                    }
                }
            } else {
                let items = match inbox.active_tab {
                    1 => &inbox.comments,
                    2 => &inbox.mentions,
                    _ => &inbox.notices,
                };
                if inbox.loading && items.is_empty() {
                    r.draw_text("正在加载...", body_r, 12.8, 400, Theme::text_muted(), TextAlign::Center, true, false);
                } else if items.is_empty() {
                    let empty_lbl = match inbox.active_tab {
                        1 => "暂无评论消息",
                        2 => "暂无 @我 消息",
                        _ => "暂无通知",
                    };
                    r.draw_text(empty_lbl, body_r, 13.0, 400, Theme::text_muted(), TextAlign::Center, true, false);
                } else {
                    for it in items {
                        let ctx_h = if it.context.is_empty() { 0.0 } else { 20.0 };
                        let row_h = 66.0 + ctx_h;
                        let row = RectF::new(modal.x, cy, modal.w, row_h);
                        if row.bottom() >= body_r.y && row.y <= body_r.bottom() {
                            let av_r = RectF::new(inner_x, row.y + 12.0, 40.0, 40.0);
                            let drew_av = it
                                .avatar_url
                                .as_deref()
                                .filter(|u| !u.is_empty())
                                .is_some_and(|u| {
                                    self.request_artwork_sized(r, u, false, 160);
                                    r.draw_rounded_artwork(u, false, av_r, 20.0, 1.0)
                                });
                            if !drew_av {
                                r.fill_rounded_rect(av_r, 20.0, accent.with_alpha(0.24));
                            }
                            if it.is_verified {
                                draw_verified_v_badge(r, av_r, panel_bg);
                            }
                            let tx = av_r.right() + 12.0;
                            let time_s = netease_api::format_relative_msg_time(now_sec, it.time_ms);
                            r.draw_text_raw(
                                &it.user_name,
                                RectF::new(tx, row.y + 11.0, (modal.right() - 96.0 - tx).max(70.0), 19.0),
                                13.4,
                                600,
                                name_blue,
                                TextAlign::Left,
                                true,
                                false,
                            );
                            r.draw_text_raw(
                                &time_s,
                                RectF::new(modal.right() - 88.0, row.y + 12.0, 70.0, 17.0),
                                11.0,
                                400,
                                Theme::text_muted(),
                                TextAlign::Right,
                                true,
                                false,
                            );
                            r.draw_text_raw(
                                &it.content,
                                RectF::new(tx, row.y + 34.0, modal.right() - 18.0 - tx, 20.0),
                                12.4,
                                400,
                                Theme::text_primary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                            if !it.context.is_empty() {
                                r.draw_text_raw(
                                    &it.context,
                                    RectF::new(tx, row.y + 56.0, modal.right() - 18.0 - tx, 18.0),
                                    11.4,
                                    400,
                                    Theme::text_muted(),
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                            }
                            r.draw_line(tx, row.bottom(), modal.right() - 18.0, row.bottom(), Theme::separator(), 0.7);
                        }
                        cy += row_h;
                    }
                }
            }
            r.pop_clip();
            let total_h = (cy - start_y).max(0.0);
            inbox.max_scroll_y = (total_h - body_r.h).max(0.0);
            inbox.scroll_y = inbox.scroll_y.clamp(0.0, inbox.max_scroll_y);
        }

        if pushed_clip {
            r.pop_layer();
        }
        r.stroke_rounded_rect_inset(modal, radius, Theme::separator(), 1.0);
        self.ne_inbox = inbox;
    }

    fn draw_inbox_close_btn(&mut self, r: &mut D2DRenderer, btn: RectF) {
        let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        if hov {
            r.fill_rounded_rect(btn, 8.0, Theme::row_hover());
        }
        r.draw_icon(SfIcon::WinClose, btn.inset(7.5, 7.5), Theme::text_secondary());
        self.hit_regions.push(HitRegion {
            rect: btn,
            action: UiAction::CloseNetEaseInbox,
        });
    }

    /// Compact solid dialog to create a new NetEase playlist from the sidebar `+` button.
    pub(in crate::app_ui) fn draw_ne_create_playlist_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        if !self.ne_inbox.create_playlist_open {
            return;
        }
        let is_light = Theme::is_light();
        let accent = PlaybackBackend::NetEase.accent_color();
        r.fill_rect(win_rect, Theme::scrim(0.36));
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::CloseNetEaseCreatePlaylist,
        });
        let mw = 360.0f32.min(win_rect.w - 32.0);
        let mh = 176.0f32;
        let modal = RectF::new(win_rect.center_x() - mw * 0.5, win_rect.center_y() - mh * 0.5, mw, mh);
        self.hit_regions.push(HitRegion {
            rect: modal,
            action: UiAction::SwallowClick,
        });
        let bg = if is_light {
            Color::rgb(255, 255, 255)
        } else {
            Theme::settings_canvas_bg().with_alpha(1.0)
        };
        r.fill_rounded_rect(modal, 16.0, bg);
        r.stroke_rounded_rect_inset(modal, 16.0, Theme::separator(), 1.0);
        r.draw_text(
            "新建网易云歌单",
            RectF::new(modal.x + 22.0, modal.y + 18.0, modal.w - 44.0, 26.0),
            16.5,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let input_r = RectF::new(modal.x + 22.0, modal.y + 58.0, modal.w - 44.0, 38.0);
        r.fill_rounded_rect(
            input_r,
            9.0,
            if is_light { Color::rgb(244, 245, 248) } else { Color::rgba(255, 255, 255, 0.08) },
        );
        r.stroke_rounded_rect_inset(input_r, 9.0, accent.with_alpha(0.65), 1.0);
        if self.ne_inbox.create_playlist_name.is_empty() {
            r.draw_text("输入歌单名称", input_r.inset(12.0, 0.0), 13.0, 400, Theme::text_muted(), TextAlign::Left, true, false);
        } else {
            r.draw_text_raw(&self.ne_inbox.create_playlist_name, input_r.inset(12.0, 0.0), 13.0, 400, Theme::text_primary(), TextAlign::Left, true, false);
        }
        let cancel_r = RectF::new(modal.right() - 184.0, modal.bottom() - 52.0, 74.0, 32.0);
        let ok_r = RectF::new(modal.right() - 98.0, modal.bottom() - 52.0, 76.0, 32.0);
        r.fill_rounded_rect(cancel_r, 8.0, Theme::control_fill());
        r.draw_text("取消", cancel_r, 12.8, 500, Theme::text_primary(), TextAlign::Center, true, false);
        self.hit_regions.push(HitRegion {
            rect: cancel_r,
            action: UiAction::CloseNetEaseCreatePlaylist,
        });
        let can_ok = !self.ne_inbox.create_playlist_busy && !self.ne_inbox.create_playlist_name.trim().is_empty();
        r.fill_rounded_rect(ok_r, 8.0, if can_ok { accent } else { Theme::control_fill() });
        r.draw_text(
            "创建",
            ok_r,
            12.8,
            600,
            if can_ok { Theme::on_accent(accent) } else { Theme::text_muted() },
            TextAlign::Center,
            true,
            false,
        );
        if can_ok {
            self.hit_regions.push(HitRegion {
                rect: ok_r,
                action: UiAction::SubmitNetEaseCreatePlaylist,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_only_goes_to_the_person_it_was_typed_for() {
        let mut inbox = NetEaseInboxUiState::default();
        let write = |inbox: &mut NetEaseInboxUiState, text: &str| {
            text.chars().for_each(|c| inbox.push_composer_char(c));
        };
        inbox.open_thread(1, "A".to_string(), None);
        write(&mut inbox, "for A");
        inbox.open_thread(2, "B".to_string(), None);
        assert_eq!(inbox.take_message(), None, "the draft for A is not in B's box");

        write(&mut inbox, "hello");
        assert_eq!(inbox.take_message(), Some((2, "hello".to_string())));
        write(&mut inbox, "next");
        assert_eq!(inbox.take_message(), None, "one at a time");
        inbox.sending = false;
        inbox.give_back_message(2, "hello".to_string());
        assert_eq!(inbox.composer_text, "next", "a failed message does not replace a newer one");

        inbox.composer_text.clear();
        inbox.give_back_message(1, "for A".to_string());
        assert_eq!(inbox.composer_text, "");
        inbox.active_thread = None;
        inbox.give_back_message(2, "hello".to_string());
        inbox.open_thread(2, "B".to_string(), None);
        assert_eq!(inbox.composer_text, "hello", "it failed while the list was open");
    }

    #[test]
    fn an_answer_belongs_to_its_tab_and_account() {
        let mut inbox = NetEaseInboxUiState { active_tab: 2, loading: true, ..Default::default() };
        inbox.finish_tab_load(1, Err("offline".to_string()));
        assert!(inbox.loading && inbox.error.is_none());
        inbox.finish_tab_load(2, Err("offline".to_string()));
        assert!(!inbox.loading && inbox.error.is_some());

        inbox.conversations.push(NePrivateConversation::default());
        inbox.reset();
        assert_eq!(inbox.account, 1);
        assert!(inbox.conversations.is_empty());
    }
}
