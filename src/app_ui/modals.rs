use super::*;

#[derive(Clone, Copy)]
enum BannerIcon {
    Alert,
    Done,
}

impl AppUi {
    /// Opens a Settings-style floating modal shell: optional backdrop blur + dimming scrim,
    /// a lift that goes with `open_t`, solid `Theme::settings_canvas_bg()` fill (no outer Liquid Glass),
    /// and rounded `corner_radius` DIP clip.
    /// Returns `Some((panel_rect, ease, pushed_fade, pushed_clip))` when content should render.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn begin_settings_style_modal_shell(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
        base_panel: RectF,
        open_t: f32,
        is_closing: bool,
        backdrop_action: UiAction,
        blur_backdrop: bool,
        corner_radius: f32,
    ) -> Option<(RectF, f32, bool, bool)> {
        let raw_t = open_t.clamp(0.0, 1.0);
        if raw_t <= 0.012 {
            return None;
        }
        let ease = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            smoothstep(0.0, 0.7, raw_t)
        };
        if ease <= 0.005 {
            return None;
        }

        if blur_backdrop && !self.settings.reduce_transparency {
            let blurred = r.draw_window_backdrop_blur(win_rect, 11.0 * ease, ease);
            let scrim_a = if blurred { 0.24 } else { 0.36 };
            r.fill_rect(win_rect, Theme::scrim(scrim_a * ease));
        } else {
            r.fill_rect(win_rect, Theme::scrim(0.36 * ease));
        }
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: win_rect,
                action: backdrop_action,
            });
        }

        let lift_y = if self.settings.reduce_motion { 0.0 } else { (1.0 - raw_t) * 12.0 };
        let panel = RectF::new(base_panel.x, base_panel.y + lift_y, base_panel.w, base_panel.h);
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: panel,
                action: UiAction::SwallowClick,
            });
        }

        let pushed_fade = ease < 0.995 && r.push_opacity_layer(panel.inset(-2.0, -2.0), ease);
        let pushed_clip = r.push_rounded_clip(panel, corner_radius);
        let sheet_bg = if Theme::is_light() {
            Color::rgb(255, 255, 255)
        } else {
            Theme::settings_canvas_bg().with_alpha(1.0)
        };
        r.fill_rect(panel, sheet_bg);
        Some((panel, ease, pushed_fade, pushed_clip))
    }

    pub(in crate::app_ui) fn finish_settings_style_modal_shell(
        r: &D2DRenderer,
        panel: RectF,
        ease: f32,
        pushed_fade: bool,
        pushed_clip: bool,
        corner_radius: f32,
    ) {
        if pushed_clip {
            r.pop_layer();
        }
        if !Theme::is_light() {
            r.stroke_rounded_rect(
                panel.inset(0.5, 0.5),
                (corner_radius - 0.5).max(1.0),
                Color::rgba(255, 255, 255, 0.12 * ease),
                1.0,
            );
        }
        if pushed_fade {
            r.pop_layer();
        }
    }

    /// Clean macOS-style solid rounded-rectangle modal button (zero Liquid Glass).
    #[allow(clippy::too_many_arguments)]
    fn draw_modal_rect_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        radius: f32,
        solid_accent: Option<Color>,
        label: &str,
        font_size: f32,
        weight: u16,
        text_color: Color,
        action: Option<UiAction>,
    ) {
        let enabled = action.is_some();
        let hov = enabled && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        let down = enabled && self.mouse_down && hov;
        let is_light = Theme::is_light();
        if let Some(acc) = solid_accent {
            let fill = if down {
                acc.lerp(Color::rgb(0, 0, 0), if is_light { 0.16 } else { 0.14 })
            } else if hov {
                if is_light {
                    acc.lerp(Color::rgb(0, 0, 0), 0.08)
                } else {
                    acc.lerp(Color::rgb(255, 255, 255), 0.10)
                }
            } else {
                acc
            };
            r.fill_rounded_rect(rect, radius, fill);
        } else {
            let fill = if is_light {
                Color::rgba(
                    15,
                    23,
                    42,
                    if down {
                        0.12
                    } else if hov {
                        0.09
                    } else {
                        0.05
                    },
                )
            } else {
                Color::rgba(
                    255,
                    255,
                    255,
                    if down {
                        0.14
                    } else if hov {
                        0.10
                    } else {
                        0.06
                    },
                )
            };
            r.fill_rounded_rect(rect, radius, fill);
            r.stroke_rounded_rect(
                rect.inset(0.5, 0.5),
                (radius - 0.5).max(1.0),
                Theme::separator(),
                1.0,
            );
        }
        r.draw_text(
            label,
            rect.inset(8.0, 0.0),
            font_size,
            weight,
            text_color,
            TextAlign::Center,
            true,
            false,
        );
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    /// Clean macOS-style solid rounded-rectangle close button (zero Liquid Glass).
    fn draw_modal_close_rect_button(
        &mut self,
        r: &mut D2DRenderer,
        btn: RectF,
        radius: f32,
        action: UiAction,
    ) {
        let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        let down = self.mouse_down && hov;
        let fill = if Theme::is_light() {
            Color::rgba(
                15,
                23,
                42,
                if down {
                    0.12
                } else if hov {
                    0.09
                } else {
                    0.05
                },
            )
        } else {
            Color::rgba(
                255,
                255,
                255,
                if down {
                    0.14
                } else if hov {
                    0.10
                } else {
                    0.06
                },
            )
        };
        r.fill_rounded_rect(btn, radius, fill);
        r.stroke_rounded_rect(
            btn.inset(0.5, 0.5),
            (radius - 0.5).max(1.0),
            Theme::separator(),
            1.0,
        );
        r.draw_icon(
            SfIcon::WinClose,
            btn.inset(8.5, 8.5),
            if hov {
                Theme::text_primary()
            } else {
                Theme::text_secondary()
            },
        );
        self.hit_regions.push(HitRegion { rect: btn, action });
    }

    #[inline]
    pub(in crate::app_ui) fn modal_tinted_fg(tint: Color) -> Color {
        let eff = if Theme::is_light() {
            tint.lerp(Color::rgb(255, 255, 255), 0.14)
        } else {
            Theme::settings_canvas_bg().lerp(tint, 0.58)
        };
        let white = Color::rgb(255, 255, 255);
        // White like every coloured button of the system; dark only on light green or yellow.
        if white.contrast_ratio(eff) >= 2.8 { white } else { Theme::on_accent(eff) }
    }

    /// `size`, or as much smaller as `text` needs to fit in `w`, but not below `min`.
    fn fitted_size(r: &mut D2DRenderer, text: &str, w: f32, size: f32, min: f32) -> f32 {
        let text = i18n::translate_ui_text(text);
        let needs = r.measure_single_line_text_width(&text, size, 700) + 2.0;
        (size * (w / needs.max(1.0)).min(1.0)).max(min)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_modal_capsule_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        variant: GlassBtnVariant,
        label: &str,
        font_size: f32,
        weight: u16,
        text_color: Color,
        action: Option<UiAction>,
    ) {
        let enabled = action.is_some();
        let hov = enabled && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        let is_light = Theme::is_light();
        if is_light && matches!(variant, GlassBtnVariant::Regular | GlassBtnVariant::Subtle) {
            let down = enabled && self.mouse_down && hov;
            let fill = Color::rgba(
                15,
                23,
                42,
                if down {
                    0.12
                } else if hov {
                    0.095
                } else if matches!(variant, GlassBtnVariant::Subtle) {
                    0.04
                } else {
                    0.06
                },
            );
            r.fill_rounded_rect(rect, rect.h * 0.5, fill);
        } else {
            r.draw_liquid_glass_button(
                rect,
                rect.h * 0.5,
                variant,
                hov,
                enabled && self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
        }
        r.draw_text(
            label,
            rect.inset(8.0, 0.0),
            font_size,
            weight,
            text_color,
            TextAlign::Center,
            true,
            false,
        );
        if let Some(act) = action {
            self.hit_regions.push(HitRegion { rect, action: act });
        }
    }

    fn draw_modal_close_capsule(
        &mut self,
        r: &mut D2DRenderer,
        btn: RectF,
        action: UiAction,
    ) {
        let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        if Theme::is_light() {
            let fill = Color::rgba(
                15,
                23,
                42,
                if self.mouse_down && hov {
                    0.12
                } else if hov {
                    0.095
                } else {
                    0.055
                },
            );
            r.fill_rounded_rect(btn, btn.h * 0.5, fill);
        } else {
            r.draw_liquid_glass_button(
                btn,
                btn.h * 0.5,
                GlassBtnVariant::Regular,
                hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
        }
        r.draw_icon(
            SfIcon::WinClose,
            btn.inset(10.0, 10.0),
            if hov {
                Theme::text_primary()
            } else {
                Theme::text_secondary()
            },
        );
        self.hit_regions.push(HitRegion { rect: btn, action });
    }

    pub(in crate::app_ui) fn draw_playlist_transfer_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = self.transfer_modal.is_none();
        let Some(mut tm) = (if is_closing {
            self.closing_transfer_modal.take()
        } else {
            self.transfer_modal.take()
        }) else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.transfer_modal_open_spring.value
        };
        if open_t <= 0.012 {
            if !is_closing {
                self.transfer_modal = Some(tm);
            }
            return;
        }

        let is_light = Theme::is_light();
        let hit_mark = self.hit_regions.len();
        let is_am_target = tm.target_backend.is_apple_music();
        let is_ne_target = tm.target_backend == PlaybackBackend::NetEase;
        let has_toggle = !tm.running && !tm.done && (is_am_target || is_ne_target);
        let has_unmatched = tm.done && !tm.unmatched_tracks.is_empty();
        let mw = 456.0f32.min((win_rect.w - 40.0).max(320.0));
        let mh = if has_unmatched {
            (246.0 + tm.unmatched_tracks.len() as f32 * 28.0 + 34.0)
                .clamp(336.0, 476.0)
                .min((win_rect.h - 48.0).max(320.0))
        } else if tm.running {
            272.0f32
        } else if tm.done {
            278.0f32
        } else if has_toggle {
            368.0f32
        } else {
            306.0f32
        }
        .min((win_rect.h - 40.0).max(260.0));
        let base_panel = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        let backdrop_act = if tm.running {
            UiAction::MinimizePlaylistTransferModal
        } else {
            UiAction::ClosePlaylistTransferModal
        };
        let modal_radius = 14.0f32;
        let Some((modal, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_panel,
            open_t,
            is_closing,
            backdrop_act.clone(),
            false,
            modal_radius,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_transfer_modal = Some(tm);
            } else {
                self.transfer_modal = Some(tm);
            }
            return;
        };

        let pad_x = 20.0f32;
        let px = modal.x + pad_x;
        let pw = modal.w - pad_x * 2.0;

        // Compact header + plain solid rounded-rect close button
        r.draw_text(
            "跨平台歌单复制",
            RectF::new(px, modal.y + 16.0, pw - 36.0, 24.0),
            17.5,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let src_sub = i18n::translate_ui_text(&format!("源歌单：「{}」 · 共 {} 首歌曲", tm.source_title, tm.total)).into_owned();
        r.draw_text_raw(
            &src_sub,
            RectF::new(px, modal.y + 42.0, pw - 36.0, 18.0),
            12.0,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let close_x_btn = RectF::new(modal.right() - 16.0 - 28.0, modal.y + 16.0, 28.0, 28.0);
        self.draw_modal_close_rect_button(r, close_x_btn, 7.0, backdrop_act);

        let mut cursor_y = modal.y + 68.0;
        r.draw_line(px, cursor_y - 4.0, px + pw, cursor_y - 4.0, Theme::separator(), 1.0);

        if !tm.running && !tm.done {
            // Target platform selector (compact 2x2 solid rounded-rect grid)
            r.draw_text(
                "选择目标平台",
                RectF::new(px, cursor_y + 2.0, pw, 16.0),
                12.0,
                600,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            cursor_y += 22.0;
            let targets = [
                (PlaybackBackend::AppleMusicNative, "Apple Music"),
                (PlaybackBackend::NetEase, "网易云音乐"),
                (PlaybackBackend::QQMusic, "QQ 音乐"),
                (PlaybackBackend::Spotify, "Spotify"),
            ];
            let gap_x = 8.0f32;
            let gap_y = 8.0f32;
            let bh = 32.0f32;
            let bw = (pw - gap_x) * 0.5;
            for (idx, (be, lbl)) in targets.into_iter().enumerate() {
                let col = (idx % 2) as f32;
                let row = (idx / 2) as f32;
                let br = RectF::new(
                    px + col * (bw + gap_x),
                    cursor_y + row * (bh + gap_y),
                    bw,
                    bh,
                );
                let sel = tm.target_backend == be;
                let acc = be.accent_color();
                self.draw_modal_rect_button(
                    r,
                    br,
                    8.0,
                    sel.then_some(acc),
                    lbl,
                    12.2,
                    if sel { 600 } else { 500 },
                    if sel {
                        Theme::on_accent(acc)
                    } else {
                        Theme::text_primary()
                    },
                    Some(UiAction::SelectTransferTarget(be)),
                );
            }
            cursor_y += bh * 2.0 + gap_y + 10.0;

            // Optional fallback download row directly on sheet canvas (no inner card box)
            if is_am_target || is_ne_target {
                r.draw_line(px, cursor_y, px + pw, cursor_y, Theme::separator(), 1.0);
                cursor_y += 6.0;
                let is_on = if is_am_target {
                    tm.fallback_download_to_am_library
                } else {
                    tm.fallback_download_to_netease_cloud
                };
                let (title, desc, act) = if is_am_target {
                    (
                        "多源上传资料库 (实验性)",
                        "未命中自动下载 · NCM解密 · FLAC转ALAC · 暂存待同步至 Apple Music",
                        UiAction::ToggleTransferFallbackUpload,
                    )
                } else {
                    (
                        "未命中歌曲上传至网易云云盘",
                        "未命中自动下载完整音频并上传至网易云音乐云盘，随后加入目标歌单",
                        UiAction::ToggleTransferNetEaseCloudUpload,
                    )
                };
                let desc_h = r
                    .measure_wrapped_text_height(desc, pw - 50.0, 11.0, 400)
                    .clamp(16.0, 32.0)
                    .ceil();
                let opt_r = RectF::new(px - 6.0, cursor_y, pw + 12.0, 34.0 + desc_h);
                if opt_r.contains(self.mouse_pos.0, self.mouse_pos.1) {
                    r.fill_rounded_rect(opt_r, 10.0, Theme::row_hover());
                }
                r.draw_text(
                    title,
                    RectF::new(px, opt_r.y + 6.0, pw - 50.0, 18.0),
                    12.6,
                    600,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.draw_text(
                    desc,
                    RectF::new(px, opt_r.y + 26.0, pw - 50.0, desc_h + 2.0),
                    11.0,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    false,
                    true,
                );
                let sw = RectF::new(px + pw - 36.0, opt_r.center_y() - 10.0, 36.0, 20.0);
                r.fill_rounded_rect(
                    sw,
                    10.0,
                    if is_on {
                        Color::rgba(52, 199, 89, 0.96)
                    } else {
                        Theme::ink(0.18)
                    },
                );
                let knob_x = if is_on { sw.right() - 10.0 } else { sw.x + 10.0 };
                r.fill_circle(knob_x, sw.center_y(), 7.6, Color::rgb(255, 255, 255));
                self.hit_regions.push(HitRegion { rect: opt_r, action: act });
                cursor_y += opt_r.h + 6.0;
            }

            // Readiness hint / error directly on sheet canvas below a hairline separator
            r.draw_line(px, cursor_y, px + pw, cursor_y, Theme::separator(), 1.0);
            cursor_y += 10.0;
            let status_h = (modal.bottom() - 56.0 - cursor_y).max(36.0);
            let status_r = RectF::new(px, cursor_y, pw, status_h);
            if let Some(ref err) = tm.error_msg {
                r.draw_text(
                    err,
                    status_r,
                    12.0,
                    500,
                    Theme::accent(),
                    TextAlign::Left,
                    false,
                    true,
                );
            } else {
                let ready_hint = match tm.target_backend {
                    PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                        if !self.has_am_user_token()
                            && !tm.fallback_download_to_am_library
                        {
                            "提示：尚未绑定 Apple Music Media-User-Token，请先前往「设置」绑定后再复制。"
                        } else if tm.fallback_download_to_am_library {
                            "已开启未命中自动补录：曲库命中的歌曲直接写入云端歌单，未命中歌曲自动下载并转为 ALAC/MP3 导入 Apple Music 资料库。"
                        } else {
                            "已连接 Apple Music 账号：将自动逐首匹配曲库歌曲并新建 Apple Music 云端歌单。"
                        }
                    }
                    PlaybackBackend::NetEase => {
                        if self.settings.netease_cookie.trim().is_empty() {
                            "提示：尚未登录网易云音乐账号，请先前往「设置」扫码或粘贴 Cookie 登录。"
                        } else if tm.fallback_download_to_netease_cloud {
                            "已开启网易云云盘补录：未命中歌曲将自动下载并上传至网易云音乐云盘后加入歌单。"
                        } else {
                            "已连接网易云音乐账号：将自动逐首匹配网易云曲库并新建云端歌单。"
                        }
                    }
                    PlaybackBackend::Spotify => {
                        if self.settings.spotify_token.trim().is_empty()
                            && !spotify_api::has_saved_session()
                        {
                            "提示：尚未登录 Spotify 账号，将先在 Spotify 曲库逐首匹配（登录后可自动写入云端歌单）。"
                        } else {
                            "已连接 Spotify 账号：将自动逐首匹配 Spotify 曲库并新建云端歌单。"
                        }
                    }
                    _ => "将在 QQ 音乐全库逐首匹配并生成可一键切换直出播放的跨平台队列。",
                };
                r.draw_text(
                    ready_hint,
                    status_r,
                    11.8,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    false,
                    true,
                );
            }

            // Bottom solid rounded-rect buttons
            let widths = [
                dialog_button_width(r, "取消", 12.4, 500, 84.0),
                dialog_button_width(r, "开始跨平台复制", 12.6, 600, 144.0),
            ];
            let rects =
                layout_dialog_buttons(&widths, px, pw, modal.bottom() - 16.0, 32.0, true);
            let (cancel_btn, go_btn) = (rects[0], rects[1]);
            self.draw_modal_rect_button(
                r,
                cancel_btn,
                8.0,
                None,
                "取消",
                12.4,
                500,
                Theme::text_primary(),
                Some(UiAction::ClosePlaylistTransferModal),
            );
            let target_acc = tm.target_backend.accent_color();
            self.draw_modal_rect_button(
                r,
                go_btn,
                8.0,
                Some(target_acc),
                "开始跨平台复制",
                12.6,
                600,
                Theme::on_accent(target_acc),
                Some(UiAction::StartPlaylistTransfer),
            );
        } else if tm.running {
            // Running state directly on sheet canvas (no nested box)
            let card_r = RectF::new(px, cursor_y + 8.0, pw, 92.0);
            let pct = if tm.total > 0 {
                (tm.completed.min(tm.total) as f32 / tm.total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let phase_hdr = if !tm.phase_label.is_empty() {
                tm.phase_label.clone()
            } else if tm.fallback_cloud_uploaded > 0 {
                "正在上传至网易云云盘".to_string()
            } else if tm.fallback_imported > 0 || tm.fallback_failed > 0 {
                "正在下载并导入资料库".to_string()
            } else {
                "正在匹配歌曲".to_string()
            };
            r.draw_text(
                &phase_hdr,
                RectF::new(card_r.x, card_r.y + 2.0, card_r.w - 80.0, 20.0),
                13.8,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let pct_lbl = format!("{}%", (pct * 100.0).round() as u32);
            r.draw_mono_text(
                &pct_lbl,
                RectF::new(card_r.right() - 72.0, card_r.y + 2.0, 72.0, 20.0),
                13.2,
                600,
                tm.target_backend.accent_color(),
                TextAlign::Right,
                true,
            );
            let stat_line = if tm.fallback_cloud_uploaded > 0 {
                format!(
                    "已命中 {} 首 · 云盘上传 {} 首 · 进度 {}/{}",
                    tm.matched, tm.fallback_cloud_uploaded, tm.completed, tm.total
                )
            } else if tm.fallback_imported > 0 || tm.fallback_failed > 0 {
                format!(
                    "已命中 {} 首 · 暂存导入 {} 首 · 进度 {}/{}",
                    tm.matched, tm.fallback_imported, tm.completed, tm.total
                )
            } else {
                format!(
                    "已命中 {} 首 · 进度 {}/{}",
                    tm.matched, tm.completed, tm.total
                )
            };
            r.draw_text(
                &stat_line,
                RectF::new(card_r.x, card_r.y + 26.0, card_r.w, 18.0),
                11.8,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text_raw(
                &tm.current_track_name,
                RectF::new(card_r.x, card_r.y + 48.0, card_r.w, 16.0),
                11.4,
                400,
                Theme::text_muted(),
                TextAlign::Left,
                true,
                false,
            );
            let bar = RectF::new(card_r.x, card_r.y + 74.0, card_r.w, 6.0);
            r.fill_rounded_rect(bar, 3.0, Theme::ink(0.14));
            let sweep_w = (bar.w * pct.max(0.05)).min(bar.w);
            r.fill_rounded_rect(
                RectF::new(bar.x, bar.y, sweep_w, bar.h),
                3.0,
                tm.target_backend.accent_color(),
            );

            let hint_y = card_r.bottom() + 10.0;
            r.draw_text(
                "可点击「后台运行」或空白处收起窗口，复制将在左下角进度环中继续进行。",
                RectF::new(px, hint_y, pw, 32.0),
                11.6,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );

            let widths = [
                dialog_button_width(r, "停止复制", 12.2, 500, 102.0),
                dialog_button_width(r, "后台运行", 12.4, 600, 116.0),
            ];
            let rects =
                layout_dialog_buttons(&widths, px, pw, modal.bottom() - 16.0, 32.0, true);
            let (stop_btn, bg_btn) = (rects[0], rects[1]);
            self.draw_modal_rect_button(
                r,
                stop_btn,
                8.0,
                None,
                "停止复制",
                12.2,
                500,
                if is_light {
                    Color::rgb(215, 0, 21)
                } else {
                    Color::rgb(255, 105, 97)
                },
                Some(UiAction::CancelPlaylistTransfer),
            );
            let target_acc = tm.target_backend.accent_color();
            self.draw_modal_rect_button(
                r,
                bg_btn,
                8.0,
                Some(target_acc),
                "后台运行",
                12.4,
                600,
                Theme::on_accent(target_acc),
                Some(UiAction::MinimizePlaylistTransferModal),
            );
        } else {
            // Completed confirmation state: stats pills + contextual prompt + scrollable unmatched list
            let matched_n = tm.matched_tracks.len();
            let unmatched_n = tm.unmatched_tracks.len();
            let pill_h = 26.0;
            let mut sx = px;
            let green = Theme::signal_green();
            let amber = if is_light {
                Color::rgb(194, 104, 0)
            } else {
                Color::rgb(255, 189, 76)
            };
            let hit_lbl = i18n::translate_ui_text(&format!("命中 {matched_n} 首")).into_owned();
            let hit_w = (r.measure_single_line_text_width(&hit_lbl, 11.8, 600) + 22.0).max(78.0);
            let hit_pill = RectF::new(sx, cursor_y + 4.0, hit_w, pill_h);
            r.fill_rounded_rect(hit_pill, pill_h * 0.5, green.with_alpha(if is_light { 0.14 } else { 0.22 }));
            r.draw_text_raw(&hit_lbl, hit_pill, 11.8, 600, green, TextAlign::Center, true, false);
            sx = hit_pill.right() + 6.0;

            let miss_col = if unmatched_n > 0 { amber } else { Theme::text_secondary() };
            let miss_lbl = i18n::translate_ui_text(&format!("未命中 {unmatched_n} 首")).into_owned();
            let miss_w = (r.measure_single_line_text_width(&miss_lbl, 11.8, 600) + 22.0).max(86.0);
            let miss_pill = RectF::new(sx, cursor_y + 4.0, miss_w, pill_h);
            r.fill_rounded_rect(miss_pill, pill_h * 0.5, miss_col.with_alpha(if is_light { 0.14 } else { 0.20 }));
            r.draw_text_raw(&miss_lbl, miss_pill, 11.8, 600, miss_col, TextAlign::Center, true, false);
            sx = miss_pill.right() + 6.0;

            if tm.fallback_imported > 0 {
                let imp_lbl = i18n::translate_ui_text(&format!("已导入 {} 首", tm.fallback_imported)).into_owned();
                let imp_w = (r.measure_single_line_text_width(&imp_lbl, 11.8, 600) + 22.0).max(82.0);
                let imp_pill = RectF::new(sx, cursor_y + 4.0, imp_w, pill_h);
                r.fill_rounded_rect(imp_pill, pill_h * 0.5, Theme::accent().with_alpha(0.16));
                r.draw_text_raw(&imp_lbl, imp_pill, 11.8, 600, Theme::accent(), TextAlign::Center, true, false);
            } else if tm.fallback_cloud_uploaded > 0 {
                let up_lbl = i18n::translate_ui_text(&format!("云盘上传 {} 首", tm.fallback_cloud_uploaded)).into_owned();
                let up_w = (r.measure_single_line_text_width(&up_lbl, 11.8, 600) + 22.0).max(94.0);
                let up_pill = RectF::new(sx, cursor_y + 4.0, up_w, pill_h);
                r.fill_rounded_rect(up_pill, pill_h * 0.5, tm.target_backend.accent_color().with_alpha(0.16));
                r.draw_text_raw(&up_lbl, up_pill, 11.8, 600, tm.target_backend.accent_color(), TextAlign::Center, true, false);
            }
            cursor_y += 38.0;

            // Contextual confirmation / next-step prompt
            let offer_am_stage2 = is_am_target && !tm.used_fallback_sync && unmatched_n > 0;
            let offer_ne_stage2 = is_ne_target && !tm.used_fallback_sync && unmatched_n > 0;
            let (prompt_txt, prompt_col) = if is_am_target && tm.used_fallback_sync && tm.fallback_imported > 0 {
                (
                    i18n::translate_ui_text("未命中歌曲已转为本地音频并暂存，请打开 Apple Music 官方客户端完成资料库同步。").into_owned(),
                    Theme::text_primary(),
                )
            } else if offer_am_stage2 {
                (
                    i18n::translate_ui_text(&format!(
                        "有 {unmatched_n} 首歌曲未命中。是否下载这些未命中歌曲，之后再上传同步到 Apple Music 资料库？"
                    )).into_owned(),
                    Theme::text_primary(),
                )
            } else if offer_ne_stage2 {
                (
                    i18n::translate_ui_text(&format!(
                        "有 {unmatched_n} 首歌曲未在网易云命中。是否下载这些歌曲并上传至网易云音乐云盘？"
                    )).into_owned(),
                    Theme::text_primary(),
                )
            } else if is_ne_target && tm.used_fallback_sync && tm.fallback_cloud_uploaded > 0 {
                (
                    i18n::translate_ui_text(&format!(
                        "已将 {} 首未命中歌曲上传至网易云音乐云盘并加入歌单。",
                        tm.fallback_cloud_uploaded
                    )).into_owned(),
                    green,
                )
            } else if let Some(ref err) = tm.error_msg {
                (i18n::translate_ui_text(err).into_owned(), Theme::accent())
            } else if let Some(ref ok_msg) = tm.result_msg {
                (i18n::translate_ui_text(ok_msg).into_owned(), green)
            } else {
                (i18n::translate_ui_text("复制完成").into_owned(), green)
            };
            let prompt_inner_w = pw.max(120.0);
            let prompt_txt_h = r
                .measure_wrapped_text_height_raw(&prompt_txt, prompt_inner_w, 12.0, 400)
                .max(16.0);
            let prompt_h = prompt_txt_h + 4.0;
            r.draw_text_raw(
                &prompt_txt,
                RectF::new(px, cursor_y + 2.0, prompt_inner_w, prompt_txt_h + 2.0),
                12.0,
                400,
                prompt_col,
                TextAlign::Left,
                false,
                true,
            );
            cursor_y += prompt_h + 10.0;

            // Borderless scrollable unmatched song list directly on sheet canvas
            let footer_top = modal.bottom() - 56.0;
            if unmatched_n > 0 && footer_top - cursor_y > 56.0 {
                r.draw_line(px, cursor_y, px + pw, cursor_y, Theme::separator(), 1.0);
                cursor_y += 8.0;
                r.draw_text_raw(
                    &i18n::translate_ui_text(&format!("未命中歌曲（{unmatched_n} 首）")),
                    RectF::new(px, cursor_y, pw, 18.0),
                    11.8,
                    600,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                let row_h = 28.0f32;
                let inner_y = cursor_y + 22.0;
                let avail_h = (footer_top - inner_y - 4.0).max(24.0);
                let total_h = unmatched_n as f32 * row_h;
                let inner_r = RectF::new(px, inner_y, pw, total_h.min(avail_h));
                tm.unmatched_max_scroll_y = (total_h - inner_r.h).max(0.0);
                tm.unmatched_scroll_y = tm.unmatched_scroll_y.clamp(0.0, tm.unmatched_max_scroll_y);
                let right_pad = if tm.unmatched_max_scroll_y > 1.0 { 10.0 } else { 0.0 };

                r.push_clip(inner_r);
                let first_vis =
                    ((tm.unmatched_scroll_y / row_h).floor().max(0.0) as usize).min(unmatched_n);
                let last_vis =
                    (((tm.unmatched_scroll_y + inner_r.h) / row_h).ceil().max(0.0) as usize + 1)
                        .min(unmatched_n);
                for (offset, tr) in tm.unmatched_tracks[first_vis..last_vis].iter().enumerate() {
                    let i = first_vis + offset;
                    let y = inner_r.y + i as f32 * row_h - tm.unmatched_scroll_y;
                    if y + row_h < inner_r.y || y > inner_r.bottom() {
                        continue;
                    }
                    if i > 0 {
                        r.draw_line(
                            inner_r.x + 6.0,
                            y,
                            inner_r.right() - right_pad - 6.0,
                            y,
                            Theme::separator(),
                            1.0,
                        );
                    }
                    let idx_txt = format!("{}", i + 1);
                    r.draw_mono_text(
                        &idx_txt,
                        RectF::new(inner_r.x + 4.0, y, 22.0, row_h),
                        10.8,
                        500,
                        Theme::text_muted(),
                        TextAlign::Right,
                        true,
                    );
                    let line_txt = if tr.artist_name.trim().is_empty() {
                        tr.name.clone()
                    } else {
                        format!("{} — {}", tr.name, tr.artist_name)
                    };
                    r.draw_text_raw(
                        &line_txt,
                        RectF::new(
                            inner_r.x + 32.0,
                            y,
                            (inner_r.w - 38.0 - right_pad).max(60.0),
                            row_h,
                        ),
                        11.8,
                        400,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                r.pop_clip();
                if tm.unmatched_max_scroll_y > 1.0 {
                    let track_h = (inner_r.h - 4.0).max(16.0);
                    let thumb_h = ((inner_r.h / total_h.max(1.0)) * track_h)
                        .clamp(20.0f32.min(track_h), track_h);
                    let frac = (tm.unmatched_scroll_y / tm.unmatched_max_scroll_y).clamp(0.0, 1.0);
                    let thumb_y = inner_r.y + 2.0 + frac * (track_h - thumb_h);
                    r.fill_rounded_rect(
                        RectF::new(inner_r.right() - 4.0, inner_r.y + 2.0, 3.5, track_h),
                        2.0,
                        Theme::ink(0.08),
                    );
                    r.fill_rounded_rect(
                        RectF::new(inner_r.right() - 4.0, thumb_y, 3.5, thumb_h),
                        2.0,
                        Theme::ink(0.32),
                    );
                }
            } else {
                tm.unmatched_max_scroll_y = 0.0;
                tm.unmatched_scroll_y = 0.0;
            }

            // Bottom solid rounded-rect buttons row (zero overlap, responsive width scaling)
            let btn_y = modal.bottom() - 48.0;
            let btn_h = 32.0;
            let mut right_specs: Vec<(String, Option<Color>, Color, UiAction)> = Vec::new();
            let target_acc = tm.target_backend.accent_color();
            if is_am_target && tm.fallback_imported > 0 {
                right_specs.push((
                    i18n::translate_ui_text("打开导入目录").into_owned(),
                    None,
                    Theme::text_primary(),
                    UiAction::OpenAmAutoAddFolder,
                ));
                right_specs.push((
                    i18n::translate_ui_text("打开并同步 Apple Music").into_owned(),
                    Some(Theme::accent()),
                    Theme::on_accent(Theme::accent()),
                    UiAction::SyncAmLibraryAndVerify {
                        playlist_id: tm.created_playlist_id.clone(),
                    },
                ));
            } else if offer_am_stage2 {
                right_specs.push((
                    i18n::translate_ui_text("下载并同步未命中歌曲").into_owned(),
                    Some(Theme::accent()),
                    Theme::on_accent(Theme::accent()),
                    UiAction::StartTransferFallbackForUnmatched,
                ));
            } else if offer_ne_stage2 {
                right_specs.push((
                    i18n::translate_ui_text("下载并上传至云盘").into_owned(),
                    Some(target_acc),
                    Theme::on_accent(target_acc),
                    UiAction::StartTransferFallbackForUnmatched,
                ));
            }
            if !tm.matched_tracks.is_empty() {
                let primary_play = right_specs.is_empty();
                right_specs.push((
                    i18n::translate_ui_text("切换平台并播放").into_owned(),
                    primary_play.then_some(target_acc),
                    if primary_play {
                        Theme::on_accent(target_acc)
                    } else {
                        Theme::text_primary()
                    },
                    UiAction::PlayTransferMatchedTracks,
                ));
            }

            let done_w = 72.0f32;
            let done_btn = RectF::new(px, btn_y, done_w, btn_h);
            self.draw_modal_rect_button(
                r,
                done_btn,
                8.0,
                None,
                "完成",
                12.2,
                500,
                Theme::text_primary(),
                Some(UiAction::ClosePlaylistTransferModal),
            );

            if !right_specs.is_empty() {
                let gap = 8.0f32;
                let avail = (pw - done_w - 10.0).max(120.0);
                let mut widths: Vec<f32> = right_specs
                    .iter()
                    .map(|(lbl, _, _, _)| {
                        (r.measure_single_line_text_width(lbl, 11.8, 600) + 22.0).clamp(72.0, 184.0)
                    })
                    .collect();
                let sum_w: f32 = widths.iter().sum::<f32>() + gap * (widths.len() as f32 - 1.0);
                if sum_w > avail {
                    let gaps_total = gap * (widths.len() as f32 - 1.0);
                    let avail_buttons = (avail - gaps_total).max(widths.len() as f32 * 36.0);
                    let s = (avail_buttons / widths.iter().sum::<f32>().max(1.0)).clamp(0.35, 1.0);
                    let min_bw = (avail_buttons / widths.len() as f32).clamp(36.0, 60.0);
                    for w in &mut widths {
                        *w = (*w * s).floor().max(min_bw);
                    }
                }
                let mut rx = px + pw;
                for ((lbl, fill, col, act), bw) in right_specs.into_iter().rev().zip(widths.into_iter().rev()) {
                    let br = RectF::new(rx - bw, btn_y, bw, btn_h);
                    self.draw_modal_rect_button(r, br, 8.0, fill, &lbl, 11.8, 600, col, Some(act));
                    rx = br.x - gap;
                }
            }
        }

        Self::finish_settings_style_modal_shell(
            r,
            modal,
            ease,
            pushed_fade,
            pushed_clip,
            modal_radius,
        );
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_transfer_modal = Some(tm);
        } else {
            self.transfer_modal = Some(tm);
        }
    }

    // ========================================================================
    // Apple-Style Update Available & Post-Update What's New (更新概要) Modals
    // ========================================================================
    pub(in crate::app_ui) fn draw_update_available_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = self.update_modal.is_none();
        let Some(modal_st) = (if is_closing {
            self.closing_update_modal.take()
        } else {
            self.update_modal.take()
        }) else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.update_modal_open_spring.value
        };
        if open_t <= 0.012 {
            if !is_closing {
                self.update_modal = Some(modal_st);
            }
            return;
        }
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();

        // The mini window (264 DIP) has room for the essentials only.
        let tiny = win_rect.w < 340.0 || win_rect.h < 360.0;
        let (edge, pad) = if tiny { (8.0f32, 16.0f32) } else { (20.0, 24.0) };
        let mw = 516.0f32.min(win_rect.w - edge * 2.0);
        let widths = [
            dialog_button_width(r, "关闭自动检查", 12.4, 500, 104.0),
            dialog_button_width(r, "跳过本次更新", 12.6, 500, 104.0),
            dialog_button_width(r, "自动更新", 13.0, 600, 132.0),
        ];
        let buttons_h = dialog_buttons_height(&widths, mw - pad * 2.0, 34.0);
        let line_heights: Vec<f32> = modal_st
            .notes_lines
            .iter()
            .map(|line| {
                r.measure_wrapped_text_height(line, mw - pad * 2.0, 12.6, 400).max(18.0).ceil()
            })
            .collect();
        let notes_h = line_heights.iter().map(|h| h + 6.0).sum::<f32>().clamp(60.0, 210.0);
        let mh = (184.0 + notes_h + buttons_h).min(win_rect.h - edge * 2.0);
        let base_panel = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        let backdrop_act = if modal_st.downloading {
            UiAction::SwallowClick
        } else {
            UiAction::CloseUpdateModal
        };
        let Some((modal, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_panel,
            open_t,
            is_closing,
            backdrop_act,
            true,
            18.0,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_update_modal = Some(modal_st);
            } else {
                self.update_modal = Some(modal_st);
            }
            return;
        };

        let ios_blue = if is_light {
            Color::rgb(0, 113, 227)
        } else {
            Color::rgb(10, 132, 255)
        };
        let px = modal.x + pad;
        let pw = modal.w - pad * 2.0;

        let title = format!("发现新版本 {}", modal_st.info.tag);
        let title_size = Self::fitted_size(r, &title, pw - 40.0, 19.5, 13.5);
        r.draw_text(
            &title,
            RectF::new(px, modal.y + 20.0, pw - 40.0, 28.0),
            title_size,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if !modal_st.downloading {
            let close_btn = RectF::new(modal.right() - pad - 30.0, modal.y + 18.0, 32.0, 32.0);
            self.draw_modal_close_capsule(r, close_btn, UiAction::CloseUpdateModal);
        }

        // Progress and errors take the place of the versions when both do not fit.
        let has_status = modal_st.downloading
            || modal_st.error_msg.is_some()
            || modal_st.status_text.is_some();
        if !(tiny && has_status) {
            r.draw_text(
                &format!(
                    "当前版本 {} → {}",
                    updater::current_display_version(),
                    modal_st.info.tag
                ),
                RectF::new(px, modal.y + 52.0, pw, 20.0),
                12.8,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
        }

        let buttons_bottom = modal.bottom() - if tiny { 14.0 } else { 18.0 };
        let rects = layout_dialog_buttons(&widths, px, pw, buttons_bottom, 34.0, true);
        let buttons_top = buttons_bottom - buttons_h;

        // Release notes preview directly on sheet canvas (no nested box)
        let notes_y = modal.y + 82.0;
        let status_h = 50.0;
        let notes_bottom = buttons_top - 16.0 - status_h - 10.0;
        let shows_notes = notes_bottom - notes_y > 40.0;
        if shows_notes {
            r.draw_line(px, notes_y - 4.0, px + pw, notes_y - 4.0, Theme::separator(), 1.0);
            let mut ly = notes_y + 8.0;
            for (line, line_h) in modal_st.notes_lines.iter().zip(line_heights) {
                if ly + line_h > notes_bottom - 4.0 {
                    break;
                }
                r.draw_text(
                    line,
                    RectF::new(px, ly, pw, line_h + 2.0),
                    12.6,
                    400,
                    Theme::ink(0.88),
                    TextAlign::Left,
                    false,
                    true,
                );
                ly += line_h + 6.0;
            }
        }

        // Download progress / ready / error status strip separated by hairline
        if shows_notes {
            r.draw_line(px, notes_bottom, px + pw, notes_bottom, Theme::separator(), 1.0);
        }
        let st_box = RectF::new(px, buttons_top - 12.0 - status_h, pw, status_h);
        if modal_st.downloading {
            let pct_i = (modal_st.download_progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            let dl_mb = (modal_st.downloaded_bytes as f64) / (1024.0 * 1024.0);
            let lbl = match modal_st.total_bytes {
                Some(tot) if tot > 0 => {
                    let tot_mb = (tot as f64) / (1024.0 * 1024.0);
                    format!("正在下载更新 {pct_i}% ({dl_mb:.1} / {tot_mb:.1} MB)")
                }
                _ => format!("正在下载更新 {pct_i}% ({dl_mb:.1} MB)"),
            };
            r.draw_text(
                &lbl,
                RectF::new(st_box.x, st_box.y + 6.0, st_box.w, 18.0),
                12.2,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let bar = RectF::new(st_box.x, st_box.y + 30.0, st_box.w, 6.0);
            r.fill_rounded_rect(bar, 3.0, Theme::ink(0.14));
            let fill_w = (bar.w * modal_st.download_progress.clamp(0.06, 1.0)).min(bar.w);
            r.fill_rounded_rect(RectF::new(bar.x, bar.y, fill_w, bar.h), 3.0, ios_blue);
        } else if let Some(ref err) = modal_st.error_msg {
            r.draw_text(
                err,
                st_box.inset(0.0, 6.0),
                12.2,
                500,
                Theme::accent(),
                TextAlign::Left,
                false,
                true,
            );
        } else if let Some(ref st_txt) = modal_st.status_text {
            r.draw_text(
                st_txt,
                st_box,
                12.5,
                500,
                Theme::signal_green(),
                TextAlign::Left,
                true,
                false,
            );
        } else if shows_notes || !tiny {
            r.draw_text(
                "点击「自动更新」下载并静默安装最新安装包，更新完成后自动重启。",
                st_box.inset(0.0, 6.0),
                12.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );
        }

        let (remind_btn, skip_btn, auto_btn) = (rects[0], rects[1], rects[2]);
        self.draw_modal_capsule_button(
            r,
            remind_btn,
            GlassBtnVariant::Subtle,
            "关闭自动检查",
            12.4,
            500,
            Theme::text_secondary(),
            Some(UiAction::DisableAutoCheckUpdates),
        );
        self.draw_modal_capsule_button(
            r,
            skip_btn,
            GlassBtnVariant::Regular,
            "跳过本次更新",
            12.6,
            500,
            Theme::text_primary(),
            Some(UiAction::SkipThisUpdateVersion),
        );
        self.draw_modal_capsule_button(
            r,
            auto_btn,
            GlassBtnVariant::Tinted(ios_blue),
            if modal_st.downloading {
                "下载中..."
            } else {
                "自动更新"
            },
            13.0,
            600,
            Self::modal_tinted_fg(ios_blue),
            (!modal_st.downloading).then_some(UiAction::StartAutoUpdateNow),
        );

        Self::finish_settings_style_modal_shell(r, modal, ease, pushed_fade, pushed_clip, 18.0);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_update_modal = Some(modal_st);
        } else {
            self.update_modal = Some(modal_st);
        }
    }

    /// The dialogs about a new version, which open by themselves on any page.
    pub(in crate::app_ui) fn draw_version_dialogs(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let closing = self.closing_update_modal.is_some() && self.update_modal_open_spring.value > 0.012;
        if (self.update_modal.is_some() || closing) && self.whats_new_modal.is_none() {
            self.draw_update_available_modal(r, win_rect);
        }
        let closing =
            self.closing_whats_new_modal.is_some() && self.whats_new_modal_open_spring.value > 0.012;
        if self.whats_new_modal.is_some() || closing {
            self.draw_whats_new_modal(r, win_rect);
        }
    }

    pub(in crate::app_ui) fn draw_whats_new_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = self.whats_new_modal.is_none();
        let Some(mut wn) = (if is_closing {
            self.closing_whats_new_modal.take()
        } else {
            self.whats_new_modal.take()
        }) else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.whats_new_modal_open_spring.value
        };
        if open_t <= 0.012 {
            if !is_closing {
                self.whats_new_modal = Some(wn);
            }
            return;
        }
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();

        let base_panel = Self::settings_overlay_panel_rect(win_rect);
        let Some((modal, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_panel,
            open_t,
            is_closing,
            UiAction::DismissWhatsNewModal,
            true,
            18.0,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_whats_new_modal = Some(wn);
            } else {
                self.whats_new_modal = Some(wn);
            }
            return;
        };

        if wn.sections.is_empty() && !wn.summary_lines.is_empty() {
            wn.sections = updater::parse_structured_changelog(&wn.summary_lines.join("\n"));
        }

        let ios_blue = if is_light {
            Color::rgb(0, 113, 227)
        } else {
            Color::rgb(10, 132, 255)
        };
        let px = modal.x + 28.0;
        let pw = modal.w - 56.0;
        let ver_tag = format!("v{}", updater::normalize_version(&wn.version));

        // Header (matching Settings overlay typography and clean close capsule)
        r.draw_text(
            "更新日志",
            RectF::new(px, modal.y + 18.0, pw - 160.0, 30.0),
            23.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text_raw(
            &i18n::translate_ui_text(&if wn.show_history {
                "历史更新记录（v0.4.1 之后）".to_string()
            } else {
                format!("已更新至 {ver_tag}")
            }),
            RectF::new(px, modal.y + 50.0, pw - 160.0, 18.0),
            12.8,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let close_btn = RectF::new(modal.right() - 24.0 - 32.0, modal.y + 22.0, 32.0, 32.0);
        let ver_pill = RectF::new(close_btn.x - 10.0 - 84.0, modal.y + 25.0, 84.0, 26.0);
        r.fill_rounded_rect(
            ver_pill,
            13.0,
            Theme::signal_green().with_alpha(if is_light { 0.14 } else { 0.22 }),
        );
        r.draw_mono_text(
            &ver_tag,
            ver_pill,
            11.8,
            600,
            Theme::signal_green(),
            TextAlign::Center,
            true,
        );
        self.draw_modal_close_capsule(r, close_btn, UiAction::DismissWhatsNewModal);

        let header_bottom = modal.y + 78.0;
        let footer_top = modal.bottom() - 66.0;
        r.draw_line(px, header_bottom, px + pw, header_bottom, Theme::separator(), 1.0);
        r.draw_line(px, footer_top, px + pw, footer_top, Theme::separator(), 1.0);

        // Scrollable categorized cards body
        let body_r = RectF::new(px, header_bottom + 1.0, pw, (footer_top - header_bottom - 2.0).max(80.0));
        let card_pad_x = 0.0;
        let card_w = (body_r.w - 14.0).max(200.0);
        let text_x_off = 18.0;
        let text_w = (card_w - text_x_off - 8.0).max(120.0);
        let section_gap = 20.0;
        let top_pad = 16.0;
        let bottom_pad = 16.0;

        let display_blocks: Vec<updater::ChangelogVersionBlock> = if wn.show_history {
            if wn.version_blocks.is_empty() {
                updater::embedded_changelog_history_after_041(&wn.version)
            } else {
                wn.version_blocks.clone()
            }
        } else {
            vec![updater::ChangelogVersionBlock {
                version: wn.version.clone(),
                sections: wn.sections.clone(),
            }]
        };
        let multi_version = wn.show_history && !display_blocks.is_empty();
        let ver_banner_h = 34.0f32;
        let ver_gap = 26.0f32;
        let mut block_layouts: Vec<(usize, f32, Vec<(usize, f32, Vec<(f32, f32)>)>)> =
            Vec::with_capacity(display_blocks.len());
        let mut total_h = top_pad;
        for (bi, blk) in display_blocks.iter().enumerate() {
            let mut card_layouts = Vec::with_capacity(blk.sections.len());
            let mut blk_h = if multi_version { ver_banner_h + 10.0 } else { 0.0 };
            for (si, sec) in blk.sections.iter().enumerate() {
                let mut row_heights = Vec::with_capacity(sec.entries.len());
                let mut entries_h = 0.0f32;
                for entry in &sec.entries {
                    let txt_h = r
                        .measure_wrapped_text_height_raw(&entry.text, text_w, 13.4, 400)
                        .max(19.0);
                    let extra_contrib = if entry.contributor.is_some() { 26.0 } else { 0.0 };
                    let rh = (txt_h + extra_contrib + 16.0).max(36.0);
                    row_heights.push((rh, txt_h));
                    entries_h += rh;
                }
                let card_h = 46.0 + entries_h + 6.0;
                card_layouts.push((si, card_h, row_heights));
                blk_h += card_h + section_gap;
            }
            if !blk.sections.is_empty() {
                blk_h -= section_gap;
            }
            block_layouts.push((bi, blk_h, card_layouts));
            total_h += blk_h + if multi_version { ver_gap } else { section_gap };
        }
        if !block_layouts.is_empty() {
            total_h -= if multi_version { ver_gap } else { section_gap };
        }
        total_h = (total_h + bottom_pad).max(0.0);
        wn.max_scroll_y = (total_h - body_r.h).max(0.0);
        wn.scroll_y = wn.scroll_y.clamp(0.0, wn.max_scroll_y);

        let indigo = if is_light {
            Color::rgb(88, 86, 214)
        } else {
            Color::rgb(125, 122, 255)
        };
        let amber = if is_light {
            Color::rgb(194, 104, 0)
        } else {
            Color::rgb(255, 189, 76)
        };

        r.push_clip(body_r);
        let mut cy = body_r.y + top_pad - wn.scroll_y;
        for (bi, blk_h, card_layouts) in &block_layouts {
            let blk = &display_blocks[*bi];
            let mut inner_y = cy;
            if multi_version {
                if inner_y + ver_banner_h >= body_r.y && inner_y <= body_r.bottom() {
                    let vlabel = format!("v{}", updater::normalize_version(&blk.version));
                    let pill_col = if *bi == 0 { Theme::signal_green() } else { ios_blue };
                    let vpill = RectF::new(body_r.x, inner_y + 4.0, 74.0, 26.0);
                    r.fill_rounded_rect(
                        vpill,
                        13.0,
                        pill_col.with_alpha(if is_light { 0.14 } else { 0.22 }),
                    );
                    r.draw_mono_text(&vlabel, vpill, 12.0, 700, pill_col, TextAlign::Center, true);
                    if *bi == 0 {
                        r.draw_text(
                            "当前版本",
                            RectF::new(vpill.right() + 10.0, inner_y + 4.0, 120.0, 26.0),
                            13.0,
                            600,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    r.draw_line(
                        body_r.x,
                        inner_y + ver_banner_h,
                        body_r.x + card_w,
                        inner_y + ver_banner_h,
                        Theme::separator(),
                        1.0,
                    );
                }
                inner_y += ver_banner_h + 10.0;
            }
            for (si, card_h, row_heights) in card_layouts {
                let sec = &blk.sections[*si];
                if inner_y + card_h >= body_r.y && inner_y <= body_r.bottom() {
                    let card = RectF::new(body_r.x, inner_y, card_w, *card_h);
                    let (cat_icon, cat_col) = match sec.category {
                        updater::ChangelogCategory::NewFeatures => (SfIcon::SparklesOutline, ios_blue),
                        updater::ChangelogCategory::BugFixes => (SfIcon::Check, Theme::signal_green()),
                        updater::ChangelogCategory::OtherChanges => (SfIcon::Layers, indigo),
                        updater::ChangelogCategory::Experimental => (SfIcon::Bell, amber),
                    };
                    let badge = RectF::new(card.x + card_pad_x, card.y + 11.0, 26.0, 26.0);
                    r.fill_rounded_rect(
                        badge,
                        8.0,
                        cat_col.with_alpha(if is_light { 0.14 } else { 0.22 }),
                    );
                    r.draw_icon(cat_icon, badge.inset(5.5, 5.5), cat_col);
                    r.draw_text(
                        sec.category.title(),
                        RectF::new(badge.right() + 10.0, card.y + 11.0, card_w - 130.0, 26.0),
                        14.5,
                        600,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let cnt_lbl = i18n::translate_ui_text(&format!("{} 项", sec.entries.len())).into_owned();
                    let cnt_w = (r.measure_single_line_text_width(&cnt_lbl, 11.2, 600) + 18.0).max(46.0);
                    let cnt_pill = RectF::new(card.right() - card_pad_x - cnt_w, card.y + 13.0, cnt_w, 22.0);
                    r.fill_rounded_rect(cnt_pill, 11.0, Theme::ink(0.07));
                    r.draw_text_raw(
                        &cnt_lbl,
                        cnt_pill,
                        11.2,
                        600,
                        Theme::text_secondary(),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    r.draw_line(
                        card.x + card_pad_x,
                        card.y + 45.0,
                        card.right() - card_pad_x,
                        card.y + 45.0,
                        Theme::separator(),
                        1.0,
                    );

                    let mut ey = card.y + 46.0;
                    for (ei, entry) in sec.entries.iter().enumerate() {
                        let (rh, txt_h) = row_heights[ei];
                        if ey + rh >= body_r.y && ey <= body_r.bottom() {
                            if ei > 0 {
                                r.draw_line(
                                    card.x + card_pad_x + 16.0,
                                    ey,
                                    card.right() - card_pad_x,
                                    ey,
                                    Theme::separator(),
                                    1.0,
                                );
                            }
                            r.fill_circle(card.x + card_pad_x + 6.0, ey + 17.5, 2.8, cat_col);
                            r.draw_text_raw(
                                &entry.text,
                                RectF::new(card.x + text_x_off + 2.0, ey + 8.0, text_w, txt_h + 2.0),
                                13.4,
                                400,
                                Theme::text_primary(),
                                TextAlign::Left,
                                false,
                                true,
                            );
                            if let Some(ref handle) = entry.contributor {
                                let contrib_txt = i18n::translate_ui_text(&format!("贡献者 · {handle}")).into_owned();
                                let cw = (r.measure_single_line_text_width(&contrib_txt, 11.0, 600) + 34.0)
                                    .clamp(88.0, text_w);
                                let c_pill = RectF::new(
                                    card.x + text_x_off + 2.0,
                                    ey + 8.0 + txt_h + 5.0,
                                    cw,
                                    20.0,
                                );
                                r.fill_rounded_rect(
                                    c_pill,
                                    10.0,
                                    indigo.with_alpha(if is_light { 0.12 } else { 0.22 }),
                                );
                                r.draw_icon(
                                    SfIcon::PersonSquare,
                                    RectF::new(c_pill.x + 7.0, c_pill.center_y() - 5.5, 11.0, 11.0),
                                    indigo,
                                );
                                r.draw_text_raw(
                                    &contrib_txt,
                                    RectF::new(c_pill.x + 22.0, c_pill.y, c_pill.w - 28.0, c_pill.h),
                                    11.0,
                                    600,
                                    indigo,
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                            }
                        }
                        ey += rh;
                    }
                }
                inner_y += card_h + section_gap;
            }
            cy += blk_h + if multi_version { ver_gap } else { section_gap };
        }
        r.pop_clip();

        if wn.max_scroll_y > 1.0 {
            let track_h = (body_r.h - 16.0).max(24.0);
            let thumb_h = ((body_r.h / total_h.max(1.0)) * track_h)
                .clamp(28.0f32.min(track_h), track_h);
            let frac = (wn.scroll_y / wn.max_scroll_y).clamp(0.0, 1.0);
            let thumb_y = body_r.y + 8.0 + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(body_r.right() - 5.0, body_r.y + 8.0, 4.0, track_h),
                2.0,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(body_r.right() - 5.0, thumb_y, 4.0, thumb_h),
                2.0,
                Theme::ink(0.32),
            );
        }

        // Bottom compact macOS-style solid rounded-rect CTA
        let ok_w = 96.0;
        let ok_btn = RectF::new(modal.right() - 28.0 - ok_w, modal.bottom() - 49.0, ok_w, 32.0);
        self.draw_modal_rect_button(
            r,
            ok_btn,
            8.0,
            Some(ios_blue),
            "知道了",
            13.0,
            600,
            Color::rgb(255, 255, 255),
            Some(UiAction::DismissWhatsNewModal),
        );

        Self::finish_settings_style_modal_shell(r, modal, ease, pushed_fade, pushed_clip, 18.0);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_whats_new_modal = Some(wn);
        } else {
            self.whats_new_modal = Some(wn);
        }
    }

    pub(in crate::app_ui) fn draw_artist_picker_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = self.artist_picker_modal.is_none();
        let Some(mut ap) = (if is_closing {
            self.closing_artist_picker_modal.take()
        } else {
            self.artist_picker_modal.take()
        }) else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.artist_picker_modal_open_spring.value
        };
        if open_t <= 0.012 {
            if !is_closing {
                self.artist_picker_modal = Some(ap);
            }
            return;
        }
        let scrim_a = open_t.clamp(0.0, 1.0);
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();

        let has_subtitle = !ap.source_title.trim().is_empty();
        let layout = compute_artist_picker_modal_layout(win_rect, ap.artists.len(), has_subtitle);
        ap.max_scroll_y = layout.max_scroll_y;
        ap.scroll_y = ap.scroll_y.clamp(0.0, ap.max_scroll_y);

        // Backdrop dimming scrim (clicking outside dismisses cleanly)
        r.fill_rect(win_rect, Theme::scrim(0.58 * scrim_a));
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: win_rect,
                action: UiAction::CloseArtistPicker,
            });
        }

        let modal = layout.modal;
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: modal,
                action: UiAction::SwallowClick,
            });
        }

        let morph = self.dialog_frame(modal, RectF::default(), 20.0, open_t, is_closing);
        r.draw_liquid_glass_ex(
            morph.rect,
            morph.radius,
            22.0,
            if is_light {
                Color::rgba(252, 252, 255, 0.80)
            } else {
                Color::rgba(24, 26, 34, 0.28)
            },
            Theme::glass_rim_light(),
            morph.alpha,
            morph.shadow_scale,
            morph.blur_boost,
            self.glass_off(),
        );
        if morph.content_alpha <= 0.015 {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_artist_picker_modal = Some(ap);
            } else {
                self.artist_picker_modal = Some(ap);
            }
            return;
        }
        let morph_guard = self.begin_liquid_glass_more_content(r, modal, &morph);

        r.draw_text(
            "选择要前往的艺人",
            layout.header_rect,
            if layout.compact { 16.0 } else { 19.0 },
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if let Some(sub_rect) = layout.subtitle_rect {
            r.draw_text(
                ap.source_title.trim(),
                sub_rect,
                if layout.compact { 11.4 } else { 12.6 },
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
        }

        let list_rect = layout.list_rect;
        let div_y = list_rect.y - if layout.compact { 5.0 } else { 7.0 };
        r.draw_line(
            layout.header_rect.x,
            div_y,
            layout.header_rect.right(),
            div_y,
            Theme::separator(),
            1.0,
        );

        let right_pad = if ap.max_scroll_y > 1.0 { 10.0 } else { 0.0 };
        let badge_sz = if layout.compact { 19.0 } else { 22.0 };
        let icon_sz = if layout.compact { 15.0 } else { 17.0 };
        let chev_sz = if layout.compact { 11.0 } else { 12.5 };

        r.push_clip(list_rect);
        for (idx, artist) in ap.artists.iter().enumerate() {
            let y = list_rect.y + (idx as f32) * layout.row_stride - ap.scroll_y;
            if y + layout.row_h < list_rect.y || y > list_rect.bottom() {
                continue;
            }
            let row = RectF::new(
                list_rect.x,
                y,
                (list_rect.w - right_pad).max(80.0),
                layout.row_h,
            );
            let clip_y0 = row.y.max(list_rect.y);
            let clip_y1 = row.bottom().min(list_rect.bottom());
            let hit_r = RectF::new(row.x, clip_y0, row.w, (clip_y1 - clip_y0).max(0.0));
            let hov = hit_r.h > 1.0 && hit_r.contains(self.mouse_pos.0, self.mouse_pos.1);

            r.fill_rounded_rect(
                row,
                10.0,
                Theme::ink(if hov {
                    if is_light { 0.09 } else { 0.14 }
                } else {
                    0.055
                }),
            );
            if hov {
                r.stroke_rounded_rect_inset(row, 10.0, Theme::ink(0.16), 1.0);
            }

            let badge_r = RectF::new(
                row.x + if layout.compact { 8.0 } else { 10.0 },
                row.center_y() - badge_sz * 0.5,
                badge_sz,
                badge_sz,
            );
            r.fill_rounded_rect(
                badge_r,
                badge_sz * 0.5,
                if hov {
                    Theme::accent().with_alpha(if is_light { 0.16 } else { 0.28 })
                } else {
                    Theme::ink(0.09)
                },
            );
            r.draw_mono_text(
                &format!("{}", idx + 1),
                badge_r,
                if layout.compact { 10.5 } else { 11.4 },
                600,
                if hov {
                    if is_light {
                        Theme::accent()
                    } else {
                        Theme::accent().lerp(Theme::TEXT_PRIMARY, 0.35)
                    }
                } else {
                    Theme::text_secondary()
                },
                TextAlign::Center,
                true,
            );

            let icon_r = RectF::new(
                badge_r.right() + if layout.compact { 7.0 } else { 9.0 },
                row.center_y() - icon_sz * 0.5,
                icon_sz,
                icon_sz,
            );
            r.draw_icon(
                SfIcon::Mic,
                icon_r,
                if hov {
                    Theme::text_primary()
                } else {
                    Theme::text_secondary()
                },
            );

            let chev_r = RectF::new(
                row.right() - if layout.compact { 8.0 } else { 11.0 } - chev_sz,
                row.center_y() - chev_sz * 0.5,
                chev_sz,
                chev_sz,
            );
            r.draw_icon(
                SfIcon::ChevronRight,
                chev_r,
                if hov {
                    Theme::text_primary()
                } else {
                    Theme::text_muted()
                },
            );

            let name_x = icon_r.right() + if layout.compact { 7.0 } else { 9.0 };
            let name_w = (chev_r.x - name_x - 6.0).max(40.0);
            r.draw_text(
                artist,
                RectF::new(name_x, row.y, name_w, row.h),
                if layout.compact { 12.6 } else { 13.6 },
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );

            if hit_r.h > 2.0 {
                self.hit_regions.push(HitRegion {
                    rect: hit_r,
                    action: UiAction::GoToArtistExact(artist.clone()),
                });
            }
        }
        r.pop_clip();

        if ap.max_scroll_y > 1.0 {
            let track_h = (list_rect.h - 4.0).max(20.0);
            let thumb_h = ((list_rect.h / layout.total_list_h.max(1.0)) * track_h)
                .clamp(20.0f32.min(track_h), track_h);
            let frac = (ap.scroll_y / ap.max_scroll_y).clamp(0.0, 1.0);
            let thumb_y = list_rect.y + 2.0 + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(list_rect.right() - 4.0, list_rect.y + 2.0, 3.5, track_h),
                2.0,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(list_rect.right() - 4.0, thumb_y, 3.5, thumb_h),
                2.0,
                Theme::ink(0.32),
            );
        }

        self.draw_modal_capsule_button(
            r,
            layout.cancel_btn,
            GlassBtnVariant::Regular,
            "取消",
            if layout.compact { 12.2 } else { 13.0 },
            500,
            Theme::text_primary(),
            Some(UiAction::CloseArtistPicker),
        );

        Self::end_popover_morph_content(r, morph_guard);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_artist_picker_modal = Some(ap);
        } else {
            self.artist_picker_modal = Some(ap);
        }
    }

    fn draw_confirm_prompt_content(
        &mut self,
        r: &mut D2DRenderer,
        modal: RectF,
        px: f32,
        pw: f32,
        prompt: &ConfirmPrompt,
    ) {
        let title_size = Self::fitted_size(r, prompt.title, pw, 19.5, 13.5);
        r.draw_text(
            prompt.title,
            RectF::new(px, modal.y + 20.0, pw, 28.0),
            title_size,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text_raw(
            &prompt.subject,
            RectF::new(px, modal.y + 58.0, pw, 42.0),
            14.0,
            600,
            Theme::text_primary(),
            TextAlign::Left,
            false,
            true,
        );
        r.draw_text(
            prompt.note,
            RectF::new(px, modal.y + 106.0, pw, 40.0),
            13.4,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            false,
            true,
        );

        let blue = if Theme::is_light() {
            Color::rgb(0, 113, 227)
        } else {
            Color::rgb(10, 132, 255)
        };
        let white = Color::rgb(255, 255, 255);
        let red = Color::rgb(255, 69, 58);
        let (cancel_look, confirm_look) = if prompt.destructive {
            ((GlassBtnVariant::Tinted(blue), white), (GlassBtnVariant::Regular, red))
        } else {
            (
                (GlassBtnVariant::Regular, Theme::text_secondary()),
                (GlassBtnVariant::Tinted(blue), white),
            )
        };
        let widths = [
            dialog_button_width(r, "取消", 13.0, 600, 84.0),
            dialog_button_width(r, prompt.confirm_label, 13.0, 600, 84.0),
        ];
        let rects = layout_dialog_buttons(&widths, px, pw, modal.bottom() - 18.0, 34.0, false);
        for (rect, label, (variant, color), action) in [
            (rects[0], "取消", cancel_look, UiAction::ClosePromptCancel),
            (rects[1], prompt.confirm_label, confirm_look, UiAction::ConfirmPromptAccept),
        ] {
            self.draw_modal_capsule_button(r, rect, variant, label, 13.0, 600, color, Some(action));
        }
    }

    pub(in crate::app_ui) fn draw_close_prompt_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = !self.close_prompt_open;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.close_prompt_open_spring.value
        };
        if open_t <= 0.012 {
            return;
        }
        let scrim_a = open_t.clamp(0.0, 1.0);
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();
        let ios_blue = if is_light {
            Color::rgb(0, 113, 227)
        } else {
            Color::rgb(10, 132, 255)
        };

        // Backdrop dimming scrim (clicking outside cancels cleanly)
        r.fill_rect(win_rect, Theme::scrim(0.60 * scrim_a));
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: win_rect,
                action: UiAction::ClosePromptCancel,
            });
        }

        let mw = if win_rect.w >= 312.0 {
            442.0f32.min(win_rect.w - 32.0)
        } else {
            (win_rect.w - 12.0).max(200.0)
        };
        let pad_x = if mw < 340.0 { 14.0 } else { 24.0 };
        let labels: Vec<&'static str> = match &self.confirm_prompt {
            Some(prompt) => vec!["取消", prompt.confirm_label],
            None => vec!["取消", "直接退出", "最小化到托盘"],
        };
        let widths: Vec<f32> =
            labels.iter().map(|label| dialog_button_width(r, label, 13.0, 600, 84.0)).collect();
        let buttons_h = dialog_buttons_height(&widths, mw - pad_x * 2.0, 34.0);
        let mh = (172.0 + buttons_h).min((win_rect.h - 16.0).max(196.0));
        let modal = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: modal,
                action: UiAction::SwallowClick,
            });
        }

        let morph = self.dialog_frame(modal, RectF::default(), 20.0, open_t, is_closing);
        r.draw_liquid_glass_ex(
            morph.rect,
            morph.radius,
            22.0,
            if is_light {
                Color::rgba(252, 252, 255, 0.80)
            } else {
                Color::rgba(24, 26, 34, 0.28)
            },
            Theme::glass_rim_light(),
            morph.alpha,
            morph.shadow_scale,
            morph.blur_boost,
            self.glass_off(),
        );
        if morph.content_alpha <= 0.015 {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }
        let morph_guard = self.begin_liquid_glass_more_content(r, modal, &morph);

        let px = modal.x + pad_x;
        let pw = modal.w - pad_x * 2.0;

        if let Some(prompt) = self.confirm_prompt.clone() {
            self.draw_confirm_prompt_content(r, modal, px, pw, &prompt);
            Self::end_popover_morph_content(r, morph_guard);
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }

        r.draw_text(
            "关闭 AM Light",
            RectF::new(px, modal.y + 20.0, pw, 28.0),
            19.5,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            "要最小化到托盘还是退出？",
            RectF::new(px, modal.y + 52.0, pw, 40.0),
            13.4,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            false,
            true,
        );

        // Remember choice checkbox row (default checked!)
        let cb_row =
            RectF::new(px - 6.0, modal.bottom() - buttons_h - 64.0, pw + 12.0, 32.0);
        let cb_hov = cb_row.contains(self.mouse_pos.0, self.mouse_pos.1);
        if cb_hov {
            r.fill_rounded_rect(cb_row, 8.0, Theme::row_hover());
        }
        let cb_box = RectF::new(px, cb_row.center_y() - 9.0, 18.0, 18.0);
        if self.close_prompt_remember {
            r.fill_rounded_rect(cb_box, 5.0, ios_blue);
            r.draw_icon(SfIcon::Check, cb_box.inset(3.0, 3.0), Color::rgb(255, 255, 255));
        } else {
            r.fill_rounded_rect(cb_box, 5.0, Theme::ink(0.05));
            r.stroke_rounded_rect_inset(cb_box, 5.0, Theme::ink(0.32), 1.2);
        }
        let remember = "记住我的选择（可在设置中修改）";
        let remember_r = RectF::new(
            cb_box.right() + 10.0,
            cb_row.y,
            (cb_row.right() - cb_box.right() - 14.0).max(80.0),
            cb_row.h,
        );
        let remember_w =
            r.measure_single_line_text_width(&i18n::translate_ui_text(remember), 12.8, 400);
        let wraps = remember_w > remember_r.w;
        r.draw_text(
            remember,
            remember_r,
            if wraps { 11.6 } else { 12.8 },
            400,
            Theme::ink(0.86),
            TextAlign::Left,
            true,
            wraps,
        );
        self.hit_regions.push(HitRegion {
            rect: cb_row,
            action: UiAction::ClosePromptToggleRemember,
        });

        // Bottom action buttons: [取消]    [直接退出] [最小化到托盘]
        let rects = layout_dialog_buttons(&widths, px, pw, modal.bottom() - 18.0, 34.0, true);
        let white = Color::rgb(255, 255, 255);
        for (rect, label, variant, color, action) in [
            (
                rects[0],
                labels[0],
                GlassBtnVariant::Regular,
                Theme::text_secondary(),
                UiAction::ClosePromptCancel,
            ),
            (
                rects[1],
                labels[1],
                GlassBtnVariant::Regular,
                Theme::text_primary(),
                UiAction::ClosePromptChoose(CloseWindowAction::Exit),
            ),
            (
                rects[2],
                labels[2],
                GlassBtnVariant::Tinted(ios_blue),
                white,
                UiAction::ClosePromptChoose(CloseWindowAction::MinimizeToTray),
            ),
        ] {
            self.draw_modal_capsule_button(r, rect, variant, label, 13.0, 600, color, Some(action));
        }
        Self::end_popover_morph_content(r, morph_guard);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    // ========================================================================
    // NetEase Listen Together (网易云「一起听」) Sync Engine & Modal UI
    // ========================================================================

    pub fn build_listen_together_pill_info(&self) -> Option<(bool, String)> {
        if self.show_lyrics_overlay || self.settings.playback_backend != PlaybackBackend::NetEase {
            return None;
        }
        let lt_active = self.listen_together.in_room;
        let lt_lbl = if lt_active {
            let partner = self
                .listen_together
                .users
                .iter()
                .find(|u| u.user_id != self.settings.netease_uid && !u.nickname.is_empty())
                .map(|u| u.nickname.as_str());
            if let Some(name) = partner {
                format!("一起听 · {name}")
            } else {
                format!("一起听 · {}人", self.listen_together.users.len().max(1))
            }
        } else {
            "一起听".to_string()
        };
        Some((lt_active, lt_lbl))
    }

    pub fn stop_listen_together_poller(&mut self) {
        if let Some(flag) = self.listen_together.poller_stop.take() {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        self.listen_together.cmd_tx = None;
        self.listen_together.cmds_in_flight = Default::default();
        self.listen_together.remote_loading_song_id = None;
        self.listen_together.remote_failed_retry = None;
    }

    pub(in crate::app_ui) fn start_listen_together_poller(&mut self) {
        self.stop_listen_together_poller();
        if self.wake_hwnd == 0
            || !self.listen_together.in_room
            || self.listen_together.room_id.is_empty()
            || self.settings.netease_cookie.trim().is_empty()
        {
            return;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.listen_together.poller_stop = Some(stop.clone());
        let (cmd_tx, mut cmd_rx) =
            tokio::sync::mpsc::unbounded_channel::<listen_together::OutboundCmd>();
        self.listen_together.cmd_tx = Some(cmd_tx);
        let room_id = self.listen_together.room_id.clone();
        let cookie = self.settings.netease_cookie.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        // Strictly FIFO outbound command worker so rapid track switches, list syncs, and seeks
        // never arrive out of order at NetEase's server.
        let cmd_stop = stop.clone();
        let cmd_cookie = cookie.clone();
        let cmd_tx_msg = tx.clone();
        let in_flight = self.listen_together.cmds_in_flight.clone();
        self.rt.spawn(async move {
            let mut pending: Option<listen_together::OutboundCmd> = None;
            loop {
                let mut cmd = match pending.take() {
                    Some(c) => c,
                    None => match cmd_rx.recv().await {
                        Some(c) => c,
                        None => break,
                    },
                };
                if cmd_stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                // Drain consecutive queued seeks so only the newest target hits the network.
                while let Ok(next_cmd) = cmd_rx.try_recv() {
                    if cmd.is_seek() && next_cmd.is_seek() {
                        cmd = next_cmd;
                        in_flight.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    } else {
                        pending = Some(next_cmd);
                        break;
                    }
                }
                // A command that got lost is sent again, unless a newer one makes it pointless. It
                // keeps its `clientSeq`, so it is old news to a server that has it already.
                let started = Instant::now();
                let mut tries = 0;
                let err_opt = loop {
                    let Err(e) = cmd.send(started.elapsed(), &cmd_cookie).await else {
                        break None;
                    };
                    tries += 1;
                    if tries >= 3 || listen_together::is_server_refusal(&e) {
                        break Some(e);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                    if pending.is_none() {
                        pending = cmd_rx.try_recv().ok();
                    }
                    if pending.is_some() || cmd_stop.load(std::sync::atomic::Ordering::Acquire) {
                        break Some(e);
                    }
                };
                in_flight.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                if let Some(err) = err_opt {
                    let is_closed = err.contains("code 488");
                    let _ = cmd_tx_msg.send(AsyncMsg::ListenTogetherCommandError {
                        code: if is_closed { 488 } else { 0 },
                        message: err,
                    });
                    Self::post_ui_wake(hwnd);
                    if is_closed {
                        break;
                    }
                }
            }
        });

        let seed_sid = self.listen_together.last_synced_song_id.clone();
        self.rt.spawn(async move {
            let mut tick: u64 = 0;
            let mut adaptive = listen_together::AdaptivePollState::new();
            let mut next_delay_ms: u64 = listen_together::POLL_INTERVAL_ACTIVE_MS;
            let mut last_valid_sid = seed_sid;
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(next_delay_ms)).await;
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let snap = native_player::get_playback_state();
                let raw_sid = snap
                    .adam_id
                    .as_deref()
                    .map(netease_api::strip_ne_id)
                    .unwrap_or_default();
                let sid_to_send = if !raw_sid.is_empty() && raw_sid.chars().all(|c| c.is_ascii_digit()) {
                    last_valid_sid = raw_sid.clone();
                    raw_sid
                } else if !last_valid_sid.is_empty() {
                    last_valid_sid.clone()
                } else {
                    "0".to_string()
                };
                let local_playing = snap.status == "Playing";
                let play_st = if local_playing { "PLAY" } else { "PAUSE" };
                let prog_ms = (snap.position_sec.max(0.0) * 1000.0).round() as i64;
                // Adaptive cadence: 750ms while playing/active; backs off 2s -> 3s when paused & unchanged!
                let fetch_users = adaptive.should_fetch_users(tick, local_playing);
                tick = tick.wrapping_add(1);
                let st = listen_together::poll_room_sync(
                    &room_id,
                    &sid_to_send,
                    play_st,
                    prog_ms,
                    fetch_users,
                    false,
                    &cookie,
                )
                .await;
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                next_delay_ms = adaptive.next_delay_ms(local_playing, st.as_ref().ok());
                let closed = st
                    .as_ref()
                    .is_ok_and(|s| s.room_closed || (s.code == 200 && s.explicit_not_in_room));
                let _ = tx.send(AsyncMsg::ListenTogetherStatusPolled(st));
                Self::post_ui_wake(hwnd);
                if closed {
                    break;
                }
            }
        });
    }

    fn queue_room_command(&mut self, cmd: listen_together::OutboundCmd) {
        if self.listen_together.cmd_tx.is_none() {
            self.start_listen_together_poller();
        }
        if let Some(tx) = &self.listen_together.cmd_tx {
            self.listen_together
                .cmds_in_flight
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            let _ = tx.send(cmd);
        }
    }

    pub fn join_listen_together_from_text(&mut self, raw: &str) -> bool {
        if let Some(parsed) = listen_together::parse_invite_input(raw) {
            self.execute_action(UiAction::LtJoinInvite {
                room_id: parsed.room_id,
                inviter_id: parsed.inviter_id,
            });
            return true;
        }
        // Support NetEase mobile share copy containing short links like `https://163cn.tv/blBIyEiR`!
        if listen_together::extract_first_http_url(raw).is_some() {
            if self.settings.netease_cookie.trim().is_empty() {
                self.set_banner("请先在「设置 -> 网易云音乐」登录账号后再加入房间".to_string(), true);
                return true;
            }
            self.listen_together.busy = true;
            self.listen_together.status_text = "正在解析网易云一起听短链...".to_string();
            let raw_owned = raw.to_string();
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                let res = listen_together::resolve_invite_input(&raw_owned).await;
                let _ = tx.send(AsyncMsg::ListenTogetherShortLinkResolved(res));
                Self::post_ui_wake(hwnd);
            });
            return true;
        }
        false
    }

    pub(in crate::app_ui) fn report_listen_together_local_play(
        &mut self,
        tracks: &[AgentTrackInput],
        start_idx: usize,
    ) {
        if !self.listen_together.in_room
            || self.listen_together.room_id.is_empty()
            || self.settings.netease_cookie.trim().is_empty()
        {
            return;
        }
        let Some(target) = tracks.get(start_idx) else {
            return;
        };
        let target_id = netease_api::strip_ne_id(&target.effective_adam_id());
        if target_id.is_empty() || !target_id.chars().all(|c| c.is_ascii_digit()) {
            return;
        }
        let former_id = self
            .smtc
            .adam_id
            .as_deref()
            .map(netease_api::strip_ne_id)
            .unwrap_or_else(|| "-1".to_string());
        self.listen_together.client_seq += 1;
        self.listen_together.list_version += 1;
        let now = Instant::now();
        self.listen_together.last_local_cmd_at = now;
        self.listen_together.last_local_cmd_seq = self.listen_together.client_seq;
        self.listen_together.last_applied_remote_seq = self
            .listen_together
            .last_applied_remote_seq
            .max(self.listen_together.client_seq);
        self.listen_together.last_synced_list_version = self.listen_together.list_version;
        self.listen_together.remote_loading_song_id = None;
        self.listen_together.remote_failed_retry = None;
        self.listen_together.remote_apply_guard_until = now;
        self.listen_together.last_synced_song_id = target_id.clone();
        self.listen_together.pending_local_track_broadcast = false;

        let room_id = self.listen_together.room_id.clone();
        let uid = self.settings.netease_uid;
        let seq = self.listen_together.client_seq;
        let ver = self.listen_together.list_version;
        let ids: Vec<String> = tracks
            .iter()
            .map(|t| netease_api::strip_ne_id(&t.effective_adam_id()))
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .collect();
        self.listen_together.room_tracks = tracks.iter().take(60).cloned().collect();
        if self.wake_hwnd == 0 {
            return;
        }
        self.queue_room_command(listen_together::OutboundCmd::SyncListAndPlay {
            room_id,
            user_id: uid,
            list_version: ver,
            song_ids: ids,
            target_song_id: target_id,
            former_song_id: former_id,
            play_status: "PLAY".to_string(),
            progress_ms: 0,
            client_seq: seq,
        });
    }

    pub(in crate::app_ui) fn report_listen_together_local_track_switch(&mut self, target_id: &str, former_id: &str) {
        if !self.listen_together.in_room
            || self.listen_together.room_id.is_empty()
            || self.settings.netease_cookie.trim().is_empty()
            || target_id.is_empty()
            || !target_id.chars().all(|c| c.is_ascii_digit())
        {
            return;
        }
        self.listen_together.client_seq += 1;
        self.listen_together.list_version += 1;
        let now = Instant::now();
        self.listen_together.last_local_cmd_at = now;
        self.listen_together.last_local_cmd_seq = self.listen_together.client_seq;
        self.listen_together.last_applied_remote_seq = self
            .listen_together
            .last_applied_remote_seq
            .max(self.listen_together.client_seq);
        self.listen_together.last_synced_list_version = self.listen_together.list_version;
        self.listen_together.last_synced_song_id = target_id.to_string();

        let room_id = self.listen_together.room_id.clone();
        let uid = self.settings.netease_uid;
        let seq = self.listen_together.client_seq;
        let ver = self.listen_together.list_version;
        let tgt = target_id.to_string();
        let frm = if former_id.is_empty() || !former_id.chars().all(|c| c.is_ascii_digit()) {
            "-1".to_string()
        } else {
            former_id.to_string()
        };
        let cur_q = native_player::get_queue_tracks();
        let ids: Vec<String> = cur_q
            .iter()
            .map(|t| netease_api::strip_ne_id(&t.effective_adam_id()))
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .collect();
        if self.wake_hwnd == 0 {
            return;
        }
        self.queue_room_command(listen_together::OutboundCmd::SyncListAndPlay {
            room_id,
            user_id: uid,
            list_version: ver,
            song_ids: ids,
            target_song_id: tgt,
            former_song_id: frm,
            play_status: "PLAY".to_string(),
            progress_ms: 0,
            client_seq: seq,
        });
    }

    pub(in crate::app_ui) fn report_listen_together_local_control(&mut self, action: &str, seek_sec: Option<f64>) {
        if !self.listen_together.in_room
            || self.listen_together.room_id.is_empty()
            || self.settings.netease_cookie.trim().is_empty()
        {
            return;
        }
        let cur_id = self
            .smtc
            .adam_id
            .as_deref()
            .map(netease_api::strip_ne_id)
            .unwrap_or_default();
        if cur_id.is_empty() || !cur_id.chars().all(|c| c.is_ascii_digit()) {
            return;
        }
        let live_pos = self.live_position().max(0.0);
        let live_ms = (live_pos * 1000.0).round() as i64;
        let act_low = action.trim().to_ascii_lowercase();
        let (cmd_type, play_status, prog_ms) = match act_low.as_str() {
            "play" => ("PLAY", "PLAY", live_ms),
            "pause" => ("PAUSE", "PAUSE", live_ms),
            "toggle" => {
                if self.smtc.status == "Playing" {
                    ("PAUSE", "PAUSE", live_ms)
                } else {
                    ("PLAY", "PLAY", live_ms)
                }
            }
            "seek" => {
                let st = if self.smtc.status == "Playing" { "PLAY" } else { "PAUSE" };
                let ms = (seek_sec.unwrap_or(live_pos).max(0.0) * 1000.0).round() as i64;
                ("seek", st, ms)
            }
            "next" => ("NEXT", "PLAY", 0),
            "prev" => ("PREV", "PLAY", 0),
            _ => return,
        };
        self.listen_together.client_seq += 1;
        let now = Instant::now();
        self.listen_together.last_local_cmd_at = now;
        self.listen_together.last_local_cmd_seq = self.listen_together.client_seq;
        self.listen_together.last_applied_remote_seq = self
            .listen_together
            .last_applied_remote_seq
            .max(self.listen_together.client_seq);
        self.listen_together.remote_apply_guard_until = now;
        let seq = self.listen_together.client_seq;
        let room_id = self.listen_together.room_id.clone();
        if self.wake_hwnd == 0 {
            return;
        }
        self.queue_room_command(listen_together::OutboundCmd::PlayControl {
            room_id,
            command_type: cmd_type.to_string(),
            target_song_id: cur_id.clone(),
            former_song_id: cur_id,
            play_status: play_status.to_string(),
            progress_ms: prog_ms,
            client_seq: seq,
        });
    }

    pub(in crate::app_ui) fn refresh_listen_together_vip_warning(&mut self) {
        if !self.listen_together.in_room {
            self.listen_together.vip_warning = None;
            return;
        }
        let cur_sid = self
            .smtc
            .adam_id
            .as_deref()
            .map(netease_api::strip_ne_id)
            .unwrap_or_default();
        let is_trial_stream = self
            .smtc
            .audio_quality
            .as_deref()
            .is_some_and(|q| q.contains("试听") || q.contains("VIP 试听"));
        let active_q = self.active_queue_tracks();
        let track_has_vip_trait = !cur_sid.is_empty()
            && self
                .listen_together
                .room_tracks
                .iter()
                .chain(active_q.iter())
                .any(|t| {
                    netease_api::strip_ne_id(&t.effective_adam_id()) == cur_sid
                        && t.audio_traits.iter().any(|tr| tr.eq_ignore_ascii_case("vip"))
                });
        let song_needs_vip = is_trial_stream || track_has_vip_trait;

        let self_is_vip = self.netease_account.is_vip || self.settings.netease_is_vip;
        let non_vip_partners: Vec<String> = self
            .listen_together
            .users
            .iter()
            .filter(|u| u.user_id != self.settings.netease_uid && !u.is_vip)
            .map(|u| u.nickname.clone())
            .collect();

        let warning = if is_trial_stream {
            Some(
                "VIP 权限提示：当前曲目为黑胶 VIP 歌曲，你的账号仅能播放试听片段，可能与对方进度不同步。"
                    .to_string(),
            )
        } else if song_needs_vip && !self_is_vip && !non_vip_partners.is_empty() {
            Some(format!(
                "VIP 权限提示：当前为 VIP 歌曲，你与「{}」均无黑胶 VIP，双方可能仅能试听或进度偏差。",
                non_vip_partners.join("、")
            ))
        } else if song_needs_vip && !non_vip_partners.is_empty() {
            Some(format!(
                "VIP 权限提示：当前为 VIP 歌曲，对方「{}」暂无黑胶 VIP，可能仅能试听导致进度不同步。",
                non_vip_partners.join("、")
            ))
        } else if song_needs_vip && !self_is_vip {
            Some(
                "VIP 权限提示：当前为 VIP 歌曲，你的账号暂无黑胶 VIP，可能仅能试听片段导致进度不同步。"
                    .to_string(),
            )
        } else {
            None
        };

        self.listen_together.vip_warning = warning.clone();
        if let Some(warn_msg) = warning {
            if !cur_sid.is_empty() && cur_sid != self.listen_together.last_vip_warned_song_id {
                self.listen_together.last_vip_warned_song_id = cur_sid;
                self.set_banner(warn_msg, true);
            }
        }
    }

    pub(in crate::app_ui) fn apply_listen_together_remote_status(
        &mut self,
        st: ListenTogetherStatus,
        r: &mut D2DRenderer,
    ) {
        if st.code != 0 && st.code != 200 && !st.room_closed {
            if !st.message.is_empty() {
                self.listen_together.status_text = st.message;
            }
            return;
        }
        if !st.users.is_empty() {
            for u in &st.users {
                if let Some(ref av) = u.avatar_url {
                    self.request_artwork_sized(r, av, false, 160);
                }
            }
            self.listen_together.users = st.users.clone();
        }
        if st.creator_id != 0 {
            self.listen_together.creator_id = st.creator_id;
        }
        // Adopt server's latest monotonic `clientSeq` & `list_version` so our next local command is NEVER dropped!
        if st.remote_client_seq > self.listen_together.client_seq {
            self.listen_together.client_seq = st.remote_client_seq;
        }
        if st.remote_list_version > self.listen_together.list_version {
            self.listen_together.list_version = st.remote_list_version;
        }
        let retry_list = self.listen_together.room_tracks.is_empty()
            && self
                .listen_together
                .list_requested_at
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(10));
        let playlist_updated = !st.remote_playlist_ids.is_empty()
            && (retry_list
                || st.remote_list_version > self.listen_together.last_synced_list_version);
        if playlist_updated {
            self.listen_together.last_synced_list_version = st.remote_list_version;
            self.execute_action(UiAction::LtSyncRoomPlaylist);
        }

        let online_n = self.listen_together.users.len().max(1);
        self.listen_together.status_text = format!("实时双向同步中 · {online_n} 人在线");

        if st.force_resync {
            self.listen_together.remote_loading_song_id = None;
            self.listen_together.remote_failed_retry = None;
        }
        // Skip duplicate sync ticks while the exact same remote song is still loading/resolving
        // (prevents cancel/restart loops when a track isn't in `room_tracks`!).
        if let Some((ref loading_id, started_at)) = self.listen_together.remote_loading_song_id.clone()
        {
            if started_at.elapsed() >= std::time::Duration::from_secs(12) {
                self.listen_together.remote_loading_song_id = None;
            } else if !st.force_resync
                && st
                    .remote_song_id
                    .as_deref()
                    .map(netease_api::strip_ne_id)
                    .as_deref()
                    == Some(loading_id.as_str())
            {
                self.refresh_listen_together_vip_warning();
                return;
            }
        }

        // Until the room has our command it still tells the old state.
        if self
            .listen_together
            .cmds_in_flight
            .load(std::sync::atomic::Ordering::Acquire)
            > 0
        {
            self.listen_together.last_local_cmd_at = Instant::now();
        }
        let since_local = self.listen_together.last_local_cmd_at.elapsed().as_secs_f32();
        let local_playing = self.smtc.status == "Playing";
        let local_ms = (self.live_position().max(0.0) * 1000.0).round() as i64;
        let act = listen_together::evaluate_remote_sync_action(
            self.smtc.adam_id.as_deref(),
            local_playing,
            local_ms,
            &st,
            since_local,
            self.listen_together.last_applied_remote_seq,
            self.settings.netease_uid,
        );
        if st.remote_client_seq > self.listen_together.last_applied_remote_seq {
            self.listen_together.last_applied_remote_seq = st.remote_client_seq;
        }
        match act {
            RemoteSyncAction::Noop => {
                if st.force_resync {
                    self.set_banner("播放进度已与对方同步".to_string(), false);
                }
            }
            RemoteSyncAction::RoomClosed => {
                self.stop_listen_together_poller();
                self.listen_together.in_room = false;
                self.listen_together.room_id.clear();
                self.listen_together.share_url.clear();
                self.listen_together.users.clear();
                self.listen_together.room_tracks.clear();
                self.listen_together.vip_warning = None;
                self.listen_together.last_vip_warned_song_id.clear();
                self.listen_together.last_applied_remote_seq = 0;
                self.listen_together.last_local_cmd_seq = 0;
                self.listen_together.last_synced_list_version = 0;
                self.listen_together.status_text = "对方已结束一起听房间".to_string();
                self.set_banner("对方已结束网易云一起听房间".to_string(), false);
            }
            RemoteSyncAction::SwitchTrack {
                song_id,
                play,
                progress_ms,
            } => {
                let backing_off = !st.force_resync
                    && self
                        .listen_together
                        .remote_failed_retry
                        .as_ref()
                        .is_some_and(|(fid, fseq, until)| {
                            fid == &song_id
                                && *fseq == st.remote_client_seq
                                && Instant::now() < *until
                        });
                if !backing_off {
                    self.play_remote_listen_together_track(
                        song_id,
                        play,
                        progress_ms,
                        st.remote_client_seq,
                    );
                }
            }
            RemoteSyncAction::SetPlayPause { play, progress_ms } => {
                let now = Instant::now();
                self.listen_together.remote_apply_guard_until =
                    now + std::time::Duration::from_millis(2200);
                let cmd = if play { "play" } else { "pause" };
                let target_sec = (progress_ms as f64 / 1000.0).max(0.0);
                let drift_ms = (progress_ms - local_ms).abs();
                let seek_opt = if progress_ms >= 0 && (st.force_resync || drift_ms > 900) {
                    Some(target_sec)
                } else {
                    None
                };
                self.smtc.status = if play { "Playing" } else { "Paused" }.to_string();
                if play {
                    self.optimistic_pause_until = None;
                } else {
                    self.optimistic_pause_until =
                        Some(now + std::time::Duration::from_millis(1200));
                }
                if let Some(s) = seek_opt {
                    self.smtc.position_sec = s;
                    self.playhead_anchor_sec = s;
                    self.playhead_anchor_inst = now;
                    self.seek_antibounce_lock = Some((s, now));
                    self.smtc_optimistic_seek = Some((s, now));
                    if native_player::is_active() {
                        self.native_seek_wait_seq = native_player::notify_seek_dispatched();
                    }
                }
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    let res = tokio::task::spawn_blocking(move || {
                        if let Some(s) = seek_opt {
                            let _ = native_player::control("seek", Some(s));
                        }
                        native_player::control(cmd, None)
                    })
                    .await;
                    if let Ok(Ok(nst)) = res {
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(nst));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            RemoteSyncAction::SeekTo { progress_ms } => {
                let now = Instant::now();
                let target_sec = (progress_ms as f64 / 1000.0).max(0.0);
                self.listen_together.remote_apply_guard_until =
                    now + std::time::Duration::from_millis(2200);
                self.seek_antibounce_lock = Some((target_sec, now));
                self.smtc_optimistic_seek = Some((target_sec, now));
                if native_player::is_active() {
                    self.native_seek_wait_seq = native_player::notify_seek_dispatched();
                }
                self.smtc.position_sec = target_sec;
                self.playhead_anchor_sec = target_sec;
                self.playhead_anchor_inst = now;
                self.lyrics_view.animator.reset_word_clamps();
                if st.force_resync {
                    self.set_banner("已将进度校准至对方当前位置".to_string(), false);
                }
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                self.rt.spawn(async move {
                    if let Ok(Ok(nst)) = tokio::task::spawn_blocking(move || {
                        native_player::control("seek", Some(target_sec))
                    })
                    .await
                    {
                        let _ = tx.send(AsyncMsg::PlaybackUpdated(nst));
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
        }
        self.refresh_listen_together_vip_warning();
    }

    pub(in crate::app_ui) fn play_remote_listen_together_track(
        &mut self,
        song_id: String,
        play: bool,
        progress_ms: i64,
        remote_seq: i64,
    ) {
        if self
            .listen_together
            .remote_loading_song_id
            .as_ref()
            .is_some_and(|(lid, at)| {
                lid == &song_id && at.elapsed() < std::time::Duration::from_secs(12)
            })
        {
            return;
        }
        let started_at = Instant::now();
        self.listen_together.remote_loading_song_id = Some((song_id.clone(), started_at));
        self.listen_together.last_synced_song_id = song_id.clone();
        self.listen_together.pending_local_track_broadcast = false;
        self.listen_together.remote_apply_guard_until =
            started_at + std::time::Duration::from_secs(4);
        let room_q = self.listen_together.room_tracks.clone();
        let existing_idx = room_q
            .iter()
            .position(|t| netease_api::strip_ne_id(&t.effective_adam_id()) == song_id);
        let cookie = self.settings.netease_cookie.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        self.note_container_start();
        self.activate_playing_backend(PlaybackBackend::NetEase);
        let ticket = self.start_ticket();
        let transition_gen = native_player::begin_track_transition_gen();
        if let Some(idx) = existing_idx {
            let tr = room_q[idx].clone();
            self.begin_optimistic_playback_loading(Some(&tr), None);
        }
        self.rt.spawn(async move {
            let resolved_queue = if let Some(idx) = existing_idx {
                Some((room_q, idx))
            } else if let Ok(id_num) = song_id.parse::<i64>() {
                match netease_api::fetch_songs_detail_batch(&[id_num], Some(&cookie)).await {
                    Ok(mut v) if !v.is_empty() => {
                        let t = v.remove(0);
                        Some((vec![t], 0))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let Some((q, idx)) = resolved_queue else {
                fail_native_start(transition_gen).await;
                let msg = "无法解析一起听房间曲目信息，请稍后重试".to_string();
                let _ = tx.send(AsyncMsg::ListenTogetherRemoteLoadSettled {
                    song_id,
                    remote_seq,
                    ok: false,
                    error: Some(msg.clone()),
                });
                let _ = tx.send(ticket.failed(msg, false));
                Self::post_ui_wake(hwnd);
                return;
            };
            match start_fetched_list("netease", q, idx, transition_gen).await {
                Ok(Ok(mut st)) => {
                    let effective_ms = if play {
                        let elapsed_ms = started_at.elapsed().as_millis() as i64;
                        let raw = progress_ms.max(0).saturating_add(elapsed_ms);
                        if st.duration_sec > 1.0 {
                            raw.min(((st.duration_sec - 0.5).max(0.0) * 1000.0).round() as i64)
                        } else {
                            raw
                        }
                    } else {
                        progress_ms.max(0)
                    };
                    if effective_ms > 800 {
                        let s = effective_ms as f64 / 1000.0;
                        if let Ok(Ok(sk_st)) = tokio::task::spawn_blocking(move || {
                            native_player::control("seek", Some(s))
                        })
                        .await
                        {
                            st = sk_st;
                        }
                    }
                    if !play {
                        if let Ok(Ok(p_st)) =
                            tokio::task::spawn_blocking(|| native_player::control("pause", None))
                                .await
                        {
                            st = p_st;
                        }
                    }
                    let _ = tx.send(AsyncMsg::ListenTogetherRemoteLoadSettled {
                        song_id,
                        remote_seq,
                        ok: true,
                        error: None,
                    });
                    let _ = tx.send(AsyncMsg::PlaybackUpdated(st));
                }
                Ok(Err(e)) => {
                    if native_player::is_download_cancelled_err(&e) {
                        let _ = tx.send(AsyncMsg::ListenTogetherRemoteLoadSettled {
                            song_id,
                            remote_seq,
                            ok: true,
                            error: None,
                        });
                    } else {
                        let _ = tx.send(AsyncMsg::ListenTogetherRemoteLoadSettled {
                            song_id,
                            remote_seq,
                            ok: false,
                            error: Some(e.clone()),
                        });
                        let _ = tx.send(ticket.failed(e, false));
                    }
                }
                Err(_) => {
                    crate::logger::error(
                        "playback",
                        "play_remote_listen_together_track timed out after 25s",
                    );
                    let msg = "播放启动超时，已自动恢复界面，请在设置查看日志".to_string();
                    let _ = tx.send(AsyncMsg::ListenTogetherRemoteLoadSettled {
                        song_id,
                        remote_seq,
                        ok: false,
                        error: Some(msg.clone()),
                    });
                    let _ = tx.send(ticket.failed(msg, false));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn draw_listen_together_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let is_closing = !self.listen_together.modal_open;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.lt_modal_open_spring.value
        };
        if open_t <= 0.012 {
            return;
        }
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();
        let vip_gold_fg = if is_light {
            Color::rgb(154, 96, 0)
        } else {
            Color::rgb(252, 214, 124)
        };
        let mw = 584.0f32.min(win_rect.w - 40.0);
        let mh = 528.0f32.min(win_rect.h - 40.0);
        let base_modal = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        // Clean solid Settings-style modal shell (zero Liquid Glass).
        let Some((modal, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_modal,
            open_t,
            is_closing,
            UiAction::CloseListenTogetherModal,
            false,
            16.0,
        ) else {
            return;
        };
        self.listen_together.modal_rect = modal;

        let px = modal.x + 24.0;
        let pw = modal.w - 48.0;
        let accent = PlaybackBackend::NetEase.accent_color();

        // Header row + signed-in user VIP level pill
        r.draw_text(
            "网易云 · 一起听",
            RectF::new(px, modal.y + 18.0, 200.0, 28.0),
            19.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let close_r = RectF::new(modal.right() - 48.0, modal.y + 16.0, 30.0, 30.0);
        if self.netease_account.logged_in {
            let vip_lbl = if self.netease_account.vip_label.trim().is_empty() {
                if self.netease_account.is_vip {
                    "黑胶 VIP"
                } else {
                    "普通用户"
                }
            } else {
                self.netease_account.vip_label.as_str()
            };
            let vw = (vip_lbl.chars().count() as f32 * 9.8 + 20.0).clamp(64.0, 148.0);
            let vr = RectF::new(close_r.x - 10.0 - vw, modal.y + 20.0, vw, 22.0);
            if self.netease_account.is_vip {
                r.fill_rounded_rect(
                    vr,
                    11.0,
                    if is_light {
                        Color::rgba(217, 146, 0, 0.14)
                    } else {
                        Color::rgba(232, 178, 68, 0.22)
                    },
                );
                r.stroke_rounded_rect(
                    vr,
                    11.0,
                    if is_light {
                        Color::rgba(184, 118, 0, 0.42)
                    } else {
                        Color::rgba(246, 198, 96, 0.65)
                    },
                    1.0,
                );
                r.draw_text(
                    vip_lbl,
                    vr,
                    11.0,
                    700,
                    vip_gold_fg,
                    TextAlign::Center,
                    true,
                    false,
                );
            } else {
                r.fill_rounded_rect(vr, 11.0, Theme::control_fill());
                r.stroke_rounded_rect(vr, 11.0, Theme::separator(), 1.0);
                r.draw_text(
                    vip_lbl,
                    vr,
                    11.0,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
        }
        self.draw_modal_close_rect_button(r, close_r, 8.0, UiAction::CloseListenTogetherModal);

        let mut cy = modal.y + 52.0;

        if !self.netease_account.logged_in || self.settings.netease_cookie.trim().is_empty() {
            self.listen_together.modal_max_scroll_y = 0.0;
            r.draw_text(
                "使用网易云「一起听」需要先登录网易云账号（支持扫码或粘贴 Cookie）。",
                RectF::new(px, cy + 28.0, pw, 42.0),
                13.5,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );
            let go_btn = RectF::new(px, cy + 86.0, 152.0, 36.0);
            self.draw_modal_rect_button(
                r,
                go_btn,
                8.0,
                Some(accent),
                "前往设置登录",
                13.0,
                600,
                Theme::on_accent(accent),
                Some(UiAction::OpenSettingsSubpage(settings_nav::SettingsSectionId::Sources)),
            );
            Self::finish_settings_style_modal_shell(r, modal, ease, pushed_fade, pushed_clip, 16.0);
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        }

        let mut lt = std::mem::take(&mut self.listen_together);
        if !lt.status_text.is_empty() {
            r.draw_text(
                &lt.status_text,
                RectF::new(px, cy, pw, 20.0),
                12.2,
                500,
                if lt.in_room {
                    Theme::signal_green()
                } else {
                    Theme::text_secondary()
                },
                TextAlign::Left,
                true,
                false,
            );
            cy += 24.0;
        }

        // VIP insufficiency warning alert strip (shown whenever playing a VIP song and self or partner lacks VIP!)
        if let Some(ref warn) = lt.vip_warning {
            let warn_box = RectF::new(px, cy, pw, 36.0);
            r.fill_rounded_rect(
                warn_box,
                10.0,
                Color::rgba(245, 166, 35, if is_light { 0.14 } else { 0.16 }),
            );
            r.stroke_rounded_rect(
                warn_box,
                10.0,
                Color::rgba(245, 166, 35, if is_light { 0.45 } else { 0.55 }),
                1.0,
            );
            r.draw_text(
                warn,
                warn_box.inset(12.0, 4.0),
                11.6,
                600,
                if is_light {
                    Color::rgb(148, 86, 0)
                } else {
                    Color::rgb(255, 210, 118)
                },
                TextAlign::Left,
                false,
                true,
            );
            cy += 44.0;
        }

        // 2-Tab Switcher (`房间与互关` | `私信邀请 (N)`)
        let tab_bg = RectF::new(px, cy, pw, 32.0);
        r.fill_rounded_rect(tab_bg, 10.0, Theme::ink(0.055));
        let tab_w = (pw - 6.0) * 0.5;
        let t0_lbl = if lt.in_room {
            "房间控制与互关邀请".to_string()
        } else {
            "创建房间与邀请互关".to_string()
        };
        let t1_lbl = if lt.inbox_invites.is_empty() {
            "私信邀请".to_string()
        } else {
            format!("私信邀请 ({})", lt.inbox_invites.len())
        };
        for (ti, tlbl) in [(0u8, t0_lbl), (1u8, t1_lbl)] {
            let tr = RectF::new(px + 3.0 + (ti as f32) * tab_w, cy + 3.0, tab_w, 26.0);
            let sel = lt.modal_tab == ti;
            let thov = tr.contains(self.mouse_pos.0, self.mouse_pos.1);
            if sel {
                r.fill_rounded_rect(
                    tr,
                    8.0,
                    accent.with_alpha(if is_light { 0.16 } else { 0.32 }),
                );
                r.stroke_rounded_rect_inset(
                    tr,
                    8.0,
                    accent.with_alpha(if is_light { 0.48 } else { 0.65 }),
                    1.0,
                );
            } else if thov {
                r.fill_rounded_rect(tr, 8.0, Theme::row_hover());
            }
            r.draw_text(
                &tlbl,
                tr,
                12.2,
                if sel { 600 } else { 500 },
                if sel {
                    if is_light {
                        accent
                    } else {
                        Theme::TEXT_PRIMARY
                    }
                } else {
                    Theme::text_secondary()
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: tr,
                action: UiAction::LtSetModalTab(ti),
            });
        }
        cy += 42.0;

        // Clipped scrollable body viewport
        let body_rect = RectF::new(px - 2.0, cy, pw + 4.0, (modal.bottom() - 16.0 - cy).max(120.0));
        let scroll_y = lt.modal_scroll_y.clamp(0.0, lt.modal_max_scroll_y);
        let content_start_y = body_rect.y - scroll_y;
        let mut y = content_start_y;
        let inner_w = pw - 8.0;

        let push_clipped_hit = |hits: &mut Vec<HitRegion>, rect: RectF, action: UiAction| {
            let y0 = rect.y.max(body_rect.y);
            let y1 = rect.bottom().min(body_rect.bottom());
            if y1 > y0 + 2.0 {
                hits.push(HitRegion {
                    rect: RectF::new(rect.x, y0, rect.w, y1 - y0),
                    action,
                });
            }
        };

        r.push_clip(body_rect);
        if lt.modal_tab == 1 {
            // ================= TAB 1: INBOX INVITES =================
            r.draw_text(
                "私信一起听邀请",
                RectF::new(px, y + 2.0, inner_w - 96.0, 24.0),
                13.5,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let ref_btn = RectF::new(px + inner_w - 86.0, y, 86.0, 26.0);
            self.draw_modal_rect_button(
                r,
                ref_btn,
                7.5,
                None,
                "刷新私信",
                11.6,
                500,
                Theme::text_primary(),
                None,
            );
            push_clipped_hit(&mut self.hit_regions, ref_btn, UiAction::LtFetchInboxInvites);
            y += 36.0;

            if lt.inbox_invites.is_empty() {
                let empty_card = RectF::new(px, y, inner_w, 84.0);
                r.fill_rounded_rect(empty_card, 12.0, Theme::ink(0.04));
                r.stroke_rounded_rect(empty_card, 12.0, Theme::separator(), 1.0);
                r.draw_text(
                    "暂无私信邀请 · 可直接复制好友分享口令（如 https://163cn.tv/...）按 Ctrl+V 加入",
                    empty_card.inset(16.0, 8.0),
                    12.2,
                    400,
                    Theme::text_muted(),
                    TextAlign::Center,
                    false,
                    true,
                );
                y += 94.0;
            } else {
                for inv in &lt.inbox_invites {
                    let row = RectF::new(px, y, inner_w, 54.0);
                    if row.bottom() >= body_rect.y && row.y <= body_rect.bottom() {
                        r.fill_rounded_rect(row, 11.0, Theme::ink(0.05));
                        r.stroke_rounded_rect(row, 11.0, Theme::separator(), 1.0);
                        let av_r = RectF::new(row.x + 10.0, row.y + 9.0, 36.0, 36.0);
                        let mut drew_av = false;
                        if let Some(ref av) = inv.inviter_avatar {
                            if !av.is_empty() {
                                self.request_artwork_sized(r, av, false, 160);
                                drew_av = r.draw_rounded_artwork(av, false, av_r, 18.0, 1.0);
                            }
                        }
                        if !drew_av {
                            r.fill_rounded_rect(av_r, 18.0, accent.with_alpha(0.35));
                        }
                        r.draw_text(
                            &inv.inviter_name,
                            RectF::new(av_r.right() + 12.0, row.y + 8.0, inner_w - 165.0, 20.0),
                            13.5,
                            600,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &format!("房间号：{}", inv.room_id),
                            RectF::new(av_r.right() + 12.0, row.y + 29.0, inner_w - 165.0, 16.0),
                            11.2,
                            400,
                            Theme::text_muted(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        let join_btn = RectF::new(row.right() - 88.0, row.y + 12.0, 76.0, 30.0);
                        self.draw_modal_rect_button(
                            r,
                            join_btn,
                            8.0,
                            Some(accent),
                            "加入房间",
                            12.0,
                            600,
                            Theme::on_accent(accent),
                            None,
                        );
                        push_clipped_hit(
                            &mut self.hit_regions,
                            join_btn,
                            UiAction::LtJoinInvite {
                                room_id: inv.room_id.clone(),
                                inviter_id: Some(inv.inviter_id),
                            },
                        );
                    }
                    y += 62.0;
                }
            }
        } else if !lt.in_room {
            // ================= TAB 0 (IDLE): CREATE / PASTE / INVITE MUTUAL FRIENDS =================
            let gap = 8.0f32;
            let bw = (inner_w - gap * 2.0) / 3.0;
            for (i, (lbl, tinted, act)) in [
                ("创建一起听房间", true, UiAction::LtCreateRoom),
                ("粘贴口令/链接加入", false, UiAction::LtJoinFromClipboard),
                ("同步手机当前房间", false, UiAction::LtRefreshStatus),
            ]
            .into_iter()
            .enumerate()
            {
                let br = RectF::new(px + (bw + gap) * (i as f32), y, bw, 36.0);
                self.draw_modal_rect_button(
                    r,
                    br,
                    8.5,
                    tinted.then_some(accent),
                    lbl,
                    12.2,
                    if tinted { 600 } else { 500 },
                    if tinted {
                        Theme::on_accent(accent)
                    } else {
                        Theme::text_primary()
                    },
                    None,
                );
                push_clipped_hit(&mut self.hit_regions, br, act);
            }
            y += 46.0;

            r.draw_text(
                "支持网易云手机口令短链（如 https://163cn.tv/...）、完整分享链接或房间号，可直接按 Ctrl+V 加入。",
                RectF::new(px, y, inner_w, 32.0),
                11.5,
                400,
                Theme::text_muted(),
                TextAlign::Left,
                false,
                true,
            );
            y += 38.0;

            r.draw_line(px, y, px + inner_w, y, Theme::separator(), 1.0);
            y += 12.0;

            // Mutual Friends 1-click invite list!
            r.draw_text(
                &format!("主动邀请互关好友 ({})", lt.mutual_friends.len()),
                RectF::new(px, y + 2.0, inner_w - 96.0, 22.0),
                13.4,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let rf_btn = RectF::new(px + inner_w - 84.0, y, 84.0, 26.0);
            self.draw_modal_rect_button(
                r,
                rf_btn,
                7.5,
                None,
                "刷新互关",
                11.5,
                500,
                Theme::text_primary(),
                None,
            );
            push_clipped_hit(&mut self.hit_regions, rf_btn, UiAction::LtFetchMutualFriends);
            y += 34.0;

            if lt.mutual_friends.is_empty() {
                let empty_f = RectF::new(px, y, inner_w, 64.0);
                r.fill_rounded_rect(empty_f, 11.0, Theme::ink(0.04));
                r.stroke_rounded_rect(empty_f, 11.0, Theme::separator(), 1.0);
                r.draw_text(
                    "暂未拉取到互关好友 · 点击右上角「刷新互关」或先创建房间复制链接发给好友",
                    empty_f.inset(14.0, 6.0),
                    12.0,
                    400,
                    Theme::text_muted(),
                    TextAlign::Center,
                    false,
                    true,
                );
                y += 74.0;
            } else {
                for fr in &lt.mutual_friends {
                    let row = RectF::new(px, y, inner_w, 48.0);
                    if row.bottom() >= body_rect.y && row.y <= body_rect.bottom() {
                        r.fill_rounded_rect(row, 10.0, Theme::ink(0.045));
                        r.stroke_rounded_rect(row, 10.0, Theme::separator(), 1.0);
                        let av_r = RectF::new(row.x + 10.0, row.y + 8.0, 32.0, 32.0);
                        let mut drew_av = false;
                        if let Some(ref av) = fr.avatar_url {
                            if !av.is_empty() {
                                self.request_artwork_sized(r, av, false, 160);
                                drew_av = r.draw_rounded_artwork(av, false, av_r, 16.0, 1.0);
                            }
                        }
                        if !drew_av {
                            r.fill_rounded_rect(av_r, 16.0, accent.with_alpha(0.35));
                        }
                        let tag = match (fr.mutual, fr.is_vip) {
                            (true, true) => "互关 · VIP",
                            (true, false) => "互关好友",
                            (false, true) => "关注 · VIP",
                            (false, false) => "关注好友",
                        };
                        r.draw_text(
                            &fr.nickname,
                            RectF::new(av_r.right() + 10.0, row.y + 6.0, inner_w - 166.0, 19.0),
                            13.0,
                            600,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            tag,
                            RectF::new(av_r.right() + 10.0, row.y + 26.0, inner_w - 166.0, 15.0),
                            11.0,
                            400,
                            if fr.is_vip {
                                vip_gold_fg
                            } else {
                                Theme::text_muted()
                            },
                            TextAlign::Left,
                            true,
                            false,
                        );
                        let invited = lt.invited_friend_ids.contains(&fr.user_id);
                        let inv_btn = RectF::new(row.right() - 94.0, row.y + 10.0, 82.0, 28.0);
                        self.draw_modal_rect_button(
                            r,
                            inv_btn,
                            8.0,
                            (!invited).then_some(accent),
                            if invited { "再次邀请" } else { "邀请一起听" },
                            11.6,
                            600,
                            if invited {
                                Theme::signal_green()
                            } else {
                                Theme::on_accent(accent)
                            },
                            None,
                        );
                        push_clipped_hit(
                            &mut self.hit_regions,
                            inv_btn,
                            UiAction::LtInviteFriend {
                                friend_uid: fr.user_id,
                                friend_name: fr.nickname.clone(),
                            },
                        );
                    }
                    y += 54.0;
                }
            }
        } else {
            // ================= TAB 0 (ACTIVE ROOM): INFO + CONTROLS + QUEUE + INVITE MUTUALS =================
            let info_card = RectF::new(px, y, inner_w, 102.0);
            r.fill_rounded_rect(info_card, 12.0, Theme::ink(0.05));
            r.stroke_rounded_rect(info_card, 12.0, Theme::separator(), 1.0);

            r.fill_circle(info_card.x + 18.0, info_card.y + 22.0, 4.5, Theme::signal_green());
            r.draw_text(
                &format!("房间号：{}", lt.room_id),
                RectF::new(info_card.x + 30.0, info_card.y + 12.0, inner_w - 150.0, 20.0),
                13.2,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let copy_btn = RectF::new(info_card.right() - 112.0, info_card.y + 10.0, 100.0, 28.0);
            self.draw_modal_rect_button(
                r,
                copy_btn,
                8.0,
                Some(accent),
                "复制邀请链接",
                11.8,
                600,
                Theme::on_accent(accent),
                None,
            );
            push_clipped_hit(&mut self.hit_regions, copy_btn, UiAction::LtCopyShareUrl);

            // Online participants avatars + names + VIP / 非VIP indicator
            let mut ux = info_card.x + 14.0;
            let uy = info_card.y + 48.0;
            if lt.users.is_empty() {
                r.draw_text(
                    "等待好友通过邀请链接或私信加入房间...",
                    RectF::new(ux, uy + 8.0, inner_w - 28.0, 22.0),
                    12.2,
                    400,
                    Theme::text_muted(),
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                for u in lt.users.iter().take(3) {
                    let chip_w = 160.0f32.min((inner_w - 44.0) / (lt.users.len().min(3) as f32));
                    let chip = RectF::new(ux, uy, chip_w, 40.0);
                    r.fill_rounded_rect(chip, 18.0, Theme::ink(0.06));
                    let av_r = RectF::new(chip.x + 5.0, chip.y + 6.0, 28.0, 28.0);
                    let mut drew_av = false;
                    if let Some(ref av) = u.avatar_url {
                        if !av.is_empty() {
                            self.request_artwork_sized(r, av, false, 160);
                            drew_av = r.draw_rounded_artwork(av, false, av_r, 14.0, 1.0);
                        }
                    }
                    if !drew_av {
                        r.fill_rounded_rect(av_r, 14.0, accent.with_alpha(0.42));
                    }
                    let nm = if u.is_host {
                        format!("{} (房主)", u.nickname)
                    } else {
                        u.nickname.clone()
                    };
                    r.draw_text(
                        &nm,
                        RectF::new(av_r.right() + 7.0, chip.y + 4.0, chip_w - 44.0, 17.0),
                        11.5,
                        600,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let u_vip = if u.is_vip { "黑胶 VIP" } else { "非 VIP" };
                    r.draw_text(
                        u_vip,
                        RectF::new(av_r.right() + 7.0, chip.y + 21.0, chip_w - 44.0, 14.0),
                        10.2,
                        500,
                        if u.is_vip {
                            vip_gold_fg
                        } else {
                            Theme::text_muted()
                        },
                        TextAlign::Left,
                        true,
                        false,
                    );
                    ux += chip_w + 8.0;
                }
            }
            y += 112.0;

            // Room Controls Row (with fixed `LtForceResync`!)
            let gap = 8.0f32;
            let bw = (inner_w - gap * 2.0) / 3.0;
            for (i, (lbl, danger, act)) in [
                ("同步房主歌单", false, UiAction::LtSyncRoomPlaylist),
                ("立即校准进度", false, UiAction::LtForceResync),
                ("退出 / 结束房间", true, UiAction::LtEndOrLeaveRoom),
            ]
            .into_iter()
            .enumerate()
            {
                let br = RectF::new(px + (bw + gap) * (i as f32), y, bw, 34.0);
                self.draw_modal_rect_button(
                    r,
                    br,
                    8.5,
                    danger.then_some(Theme::accent()),
                    lbl,
                    12.2,
                    if danger { 600 } else { 500 },
                    if danger {
                        Color::rgb(255, 255, 255)
                    } else {
                        Theme::text_primary()
                    },
                    None,
                );
                push_clipped_hit(&mut self.hit_regions, br, act);
            }
            y += 44.0;

            // Scrollable Room Shared Queue
            r.draw_text(
                &format!("房间共享队列 ({} 首)", lt.room_tracks.len()),
                RectF::new(px, y, inner_w, 20.0),
                12.8,
                600,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            y += 24.0;

            if lt.room_tracks.is_empty() {
                r.draw_text(
                    "在 AM Light 任意播放一首网易云歌曲，将自动同步到一起听房间队列。",
                    RectF::new(px, y + 4.0, inner_w, 32.0),
                    12.0,
                    400,
                    Theme::text_muted(),
                    TextAlign::Left,
                    false,
                    true,
                );
                y += 40.0;
            } else {
                for (ti, tr) in lt.room_tracks.iter().enumerate() {
                    let row = RectF::new(px, y, inner_w, 32.0);
                    if row.bottom() >= body_rect.y && row.y <= body_rect.bottom() {
                        let is_cur = self
                            .smtc
                            .adam_id
                            .as_deref()
                            .is_some_and(|a| netease_api::strip_ne_id(a) == netease_api::strip_ne_id(&tr.effective_adam_id()));
                        let rhov = body_rect.contains(self.mouse_pos.0, self.mouse_pos.1)
                            && row.contains(self.mouse_pos.0, self.mouse_pos.1);
                        if is_cur {
                            r.fill_rounded_rect(row, 8.0, accent.with_alpha(0.16));
                        } else if rhov {
                            r.fill_rounded_rect(row, 8.0, Theme::ink(0.075));
                        }
                        let vip_mark = if tr.audio_traits.iter().any(|t| t.eq_ignore_ascii_case("vip")) {
                            " [VIP]"
                        } else {
                            ""
                        };
                        r.draw_text(
                            &format!("{}.  {}{}", ti + 1, tr.name, vip_mark),
                            RectF::new(row.x + 8.0, row.y, inner_w * 0.64, 32.0),
                            12.4,
                            if is_cur { 600 } else { 500 },
                            if is_cur {
                                accent
                            } else {
                                Theme::text_primary()
                            },
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &tr.artist_name,
                            RectF::new(row.x + inner_w * 0.66, row.y, inner_w * 0.32, 32.0),
                            11.5,
                            400,
                            Theme::text_muted(),
                            TextAlign::Right,
                            true,
                            false,
                        );
                        push_clipped_hit(&mut self.hit_regions, row, UiAction::LtPlayRoomTrack(ti));
                    }
                    y += 34.0;
                }
            }

            // Invite Mutual Friends into Current Active Room!
            y += 10.0;
            r.draw_line(px, y, px + inner_w, y, Theme::separator(), 1.0);
            y += 12.0;
            r.draw_text(
                &format!("邀请互关好友加入当前房间 ({})", lt.mutual_friends.len()),
                RectF::new(px, y + 2.0, inner_w - 92.0, 22.0),
                12.8,
                600,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            let rf_btn = RectF::new(px + inner_w - 84.0, y, 84.0, 24.0);
            self.draw_modal_rect_button(
                r,
                rf_btn,
                7.0,
                None,
                "刷新互关",
                11.2,
                500,
                Theme::text_primary(),
                None,
            );
            push_clipped_hit(&mut self.hit_regions, rf_btn, UiAction::LtFetchMutualFriends);
            y += 32.0;

            for fr in &lt.mutual_friends {
                let row = RectF::new(px, y, inner_w, 44.0);
                if row.bottom() >= body_rect.y && row.y <= body_rect.bottom() {
                    r.fill_rounded_rect(row, 9.0, Theme::ink(0.045));
                    let av_r = RectF::new(row.x + 8.0, row.y + 7.0, 30.0, 30.0);
                    let mut drew_av = false;
                    if let Some(ref av) = fr.avatar_url {
                        if !av.is_empty() {
                            self.request_artwork_sized(r, av, false, 160);
                            drew_av = r.draw_rounded_artwork(av, false, av_r, 15.0, 1.0);
                        }
                    }
                    if !drew_av {
                        r.fill_rounded_rect(av_r, 15.0, accent.with_alpha(0.35));
                    }
                    r.draw_text(
                        &fr.nickname,
                        RectF::new(av_r.right() + 10.0, row.y + 5.0, inner_w - 146.0, 18.0),
                        12.5,
                        600,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_text(
                        if fr.is_vip { "互关 · VIP" } else { "互关好友" },
                        RectF::new(av_r.right() + 10.0, row.y + 23.0, inner_w - 146.0, 14.0),
                        10.6,
                        400,
                        if fr.is_vip {
                            vip_gold_fg
                        } else {
                            Theme::text_muted()
                        },
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let invited = lt.invited_friend_ids.contains(&fr.user_id);
                    let inv_btn = RectF::new(row.right() - 78.0, row.y + 9.0, 68.0, 26.0);
                    self.draw_modal_rect_button(
                        r,
                        inv_btn,
                        7.5,
                        (!invited).then_some(accent),
                        if invited { "已邀请" } else { "邀请" },
                        11.5,
                        600,
                        if invited {
                            Theme::signal_green()
                        } else {
                            Theme::on_accent(accent)
                        },
                        None,
                    );
                    push_clipped_hit(
                        &mut self.hit_regions,
                        inv_btn,
                        UiAction::LtInviteFriend {
                            friend_uid: fr.user_id,
                            friend_name: fr.nickname.clone(),
                        },
                    );
                }
                y += 50.0;
            }
        }
        r.pop_clip();

        let total_content_h = (y - content_start_y).max(0.0);
        lt.modal_max_scroll_y = (total_content_h - body_rect.h).max(0.0);
        lt.modal_scroll_target_y = lt.modal_scroll_target_y.clamp(0.0, lt.modal_max_scroll_y);
        lt.modal_scroll_y = lt.modal_scroll_y.clamp(0.0, lt.modal_max_scroll_y);

        // Draw subtle right-edge scrollbar when modal body scrolls
        if lt.modal_max_scroll_y > 1.0 {
            let track_h = (body_rect.h - 6.0).max(20.0);
            let thumb_h =
                ((body_rect.h / total_content_h.max(1.0)) * track_h).clamp(24.0, track_h);
            let frac = (lt.modal_scroll_y / lt.modal_max_scroll_y).clamp(0.0, 1.0);
            let thumb_y = body_rect.y + 3.0 + frac * (track_h - thumb_h);
            r.fill_rounded_rect(
                RectF::new(modal.right() - 14.0, body_rect.y + 3.0, 3.5, track_h),
                2.0,
                Theme::ink(0.08),
            );
            r.fill_rounded_rect(
                RectF::new(modal.right() - 14.0, thumb_y, 3.5, thumb_h),
                2.0,
                Theme::ink(0.32),
            );
        }
        self.listen_together = lt;
        Self::finish_settings_style_modal_shell(r, modal, ease, pushed_fade, pushed_clip, 16.0);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    pub(in crate::app_ui) fn draw_banner_toast(&mut self, r: &mut D2DRenderer, area: RectF, msg: &str, is_err: bool) {
        let is_closing = self.banner_text.is_none();
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.banner_toast_spring.value
        };
        if open_t <= 0.012 {
            self.banner_toast_rect = RectF::default();
            self.banner_hovered = false;
            self.banner_can_expand = false;
            return;
        }
        let u = open_t.max(0.0);
        let tc = open_t.clamp(0.0, 1.0);
        let translated = i18n::translate_ui_text(msg);
        let tr = translated.as_ref();
        let single_w = r.measure_single_line_text_width(tr, 12.8, 500).ceil();
        let icon = Self::banner_icon(msg, is_err);
        let icon_w = if icon.is_some() { 23.0 } else { 0.0 };
        let compact_cap = if area.w < 360.0 {
            (area.w - 24.0).max(120.0)
        } else {
            (area.w - 60.0).min(560.0).max(220.0)
        };
        let base_w = banner_toast_width_for_area(area.w, single_w + icon_w).min(compact_cap);
        let exp_max_w = (area.w - if area.w < 360.0 { 16.0 } else { 40.0 }).max(base_w);
        let exp_w = (single_w + icon_w + 36.0).clamp(base_w, exp_max_w);
        let wrap_w = (exp_w - 32.0 - icon_w).max(40.0);
        let wrapped_h = r
            .measure_wrapped_text_height_raw(tr, wrap_w, 12.8, 500)
            .ceil();
        let exp_h = (wrapped_h + 18.0).clamp(36.0, 220.0);
        let can_expand =
            !is_closing && (single_w > (base_w - 32.0 - icon_w) + 1.0 || exp_h > 38.0);
        self.banner_can_expand = can_expand;

        let expand_t = if self.settings.reduce_motion {
            if can_expand && self.banner_hovered { 1.0 } else { 0.0 }
        } else {
            self.banner_expand_spring.value.clamp(0.0, 1.0)
        };
        // A new message in an open toast: the capsule glides to its width, the text fades in.
        let swap = smoothstep(0.0, 1.0, self.banner_swap_t);
        let bw = base_w + (exp_w - base_w) * expand_t;
        let bw = if swap < 1.0 { self.banner_swap_from_w + (bw - self.banner_swap_from_w) * swap } else { bw };
        if swap >= 1.0 {
            self.banner_swap_from_w = bw;
        }
        let bh = 36.0 + (exp_h - 36.0) * expand_t;
        let cur_w = (bw * (0.78 + 0.22 * u)).max(84.0);
        let cur_h = (bh * (0.82 + 0.18 * u)).max(24.0);
        let cur_y = -24.0 + (16.0 - (-24.0)) * u;
        let toast = RectF::new(area.center_x() - cur_w * 0.5, cur_y, cur_w, cur_h);
        let rad = (cur_h * 0.5).min(18.0 - 4.0 * ((cur_h - 36.0) / 24.0).clamp(0.0, 1.0));
        self.banner_toast_rect = if is_closing { RectF::default() } else { toast };

        let glass_alpha = smoothstep(0.0, 0.22, open_t);
        let content_alpha = if is_closing {
            smoothstep(0.45, 0.90, open_t)
        } else {
            smoothstep(0.18, 0.65, open_t) * swap
        };
        let blur_boost = (1.0 - tc).powf(1.4) * 5.0;
        let tint = if is_err {
            Color::rgba(195, 36, 54, 0.86)
        } else {
            Theme::glass_regular_fill()
        };
        r.draw_liquid_glass_ex(
            toast,
            rad,
            16.0,
            tint,
            Theme::glass_rim_light(),
            glass_alpha,
            0.75 * glass_alpha,
            blur_boost,
            self.glass_off(),
        );
        if content_alpha > 0.015 {
            let toast_fg = if is_err {
                Color::rgba(255, 255, 255, content_alpha)
            } else {
                Theme::text_primary().with_alpha(content_alpha)
            };
            if expand_t > 0.08 && exp_h > 38.0 {
                // Keep final wrapped line breaks centered and clipped so lines do not reflow mid-spring.
                let clip_r = toast.inset(12.0, 4.0);
                let text_x = toast.center_x() - (wrap_w + icon_w) * 0.5 + icon_w;
                if let Some(icon) = icon {
                    let at = (text_x - icon_w * 0.5 - 4.0, toast.y + 18.0);
                    Self::draw_banner_icon(r, icon, at, content_alpha);
                }
                let text_r = RectF::new(
                    text_x,
                    toast.y + ((toast.h - wrapped_h) * 0.5).max(8.0),
                    wrap_w,
                    (wrapped_h + 4.0).max(16.0),
                );
                r.push_clip(clip_r);
                let align = if icon.is_some() { TextAlign::Left } else { TextAlign::Center };
                r.draw_text_raw(tr, text_r, 12.8, 500, toast_fg, align, false, true);
                r.pop_clip();
            } else {
                let room = (toast.w - 32.0 - icon_w).max(20.0);
                let text_w = (single_w + 1.0).min(room);
                let text_x = toast.center_x() - (text_w + icon_w) * 0.5 + icon_w;
                if let Some(icon) = icon {
                    let at = (text_x - icon_w * 0.5 - 4.0, toast.center_y());
                    Self::draw_banner_icon(r, icon, at, content_alpha);
                }
                r.draw_text_raw(
                    tr,
                    RectF::new(text_x, toast.y, text_w, toast.h),
                    12.8,
                    500,
                    toast_fg,
                    TextAlign::Left,
                    true,
                    false,
                );
            }
        }
        if !is_closing {
            self.hit_regions.push(HitRegion {
                rect: toast,
                action: UiAction::DismissBanner,
            });
        }
    }

    /// An alert for errors, a tick once something is done, nothing for plain notes.
    fn banner_icon(msg: &str, is_err: bool) -> Option<BannerIcon> {
        if is_err {
            Some(BannerIcon::Alert)
        } else if msg.starts_with('已') {
            Some(BannerIcon::Done)
        } else {
            None
        }
    }

    fn draw_banner_icon(
        r: &mut D2DRenderer,
        icon: BannerIcon,
        (cx, cy): (f32, f32),
        alpha: f32,
    ) {
        let white = Color::rgba(255, 255, 255, alpha);
        match icon {
            BannerIcon::Alert => {
                let ring = RectF::new(cx - 7.5, cy - 7.5, 15.0, 15.0);
                r.stroke_rounded_rect_inset(ring, 7.5, white, 1.4);
                r.draw_line(cx, cy - 3.8, cx, cy + 0.9, white, 1.6);
                r.fill_circle(cx, cy + 3.5, 1.0, white);
            }
            BannerIcon::Done => {
                r.fill_circle(cx, cy, 7.5, Theme::signal_green().with_alpha(alpha));
                let mark = RectF::new(cx - 4.5, cy - 4.5, 9.0, 9.0);
                r.draw_icon(SfIcon::Check, mark, white);
            }
        }
    }

    /// Centered frosted `选择本地文件夹` directory checklist modal matching the Local Music redesign.
    pub(in crate::app_ui) fn draw_local_folder_picker_modal(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
    ) {
        let is_closing = self.local_folder_modal.is_none();
        let taken = if is_closing {
            self.closing_local_folder_modal.take()
        } else {
            self.local_folder_modal.take()
        };
        let Some(mut modal_state) = taken else {
            return;
        };
        let hit_mark = self.hit_regions.len();
        let mw = 460.0f32.min((win_rect.w - 40.0).max(280.0));
        let rows = modal_state.entries.len().max(3) as f32;
        let mh = (166.0 + rows * 40.0).min(446.0).min((win_rect.h - 60.0).max(280.0));
        let base_panel = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.local_folder_open_spring.value
        };
        let Some((modal, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_panel,
            open_t,
            is_closing,
            UiAction::CloseLocalFolderPickerModal,
            true,
            18.0,
        ) else {
            if is_closing {
                self.closing_local_folder_modal = Some(modal_state);
            } else {
                self.local_folder_modal = Some(modal_state);
            }
            return;
        };

        r.draw_text(
            "选择文件夹",
            RectF::new(modal.x + 24.0, modal.y + 20.0, modal.w - 92.0, 28.0),
            19.5,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let close_r = RectF::new(modal.right() - 20.0 - 32.0, modal.y + 18.0, 32.0, 32.0);
        self.draw_modal_close_capsule(r, close_r, UiAction::CloseLocalFolderPickerModal);

        // Subtitle
        r.draw_text(
            "将扫描所选文件夹。",
            RectF::new(modal.x + 24.0, modal.y + 52.0, modal.w - 48.0, 22.0),
            12.6,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );

        // Scrollable checklist area
        let list_top = modal.y + 84.0;
        let footer_h = 74.0f32;
        let list_h = (modal.bottom() - footer_h - list_top).max(80.0);
        let list_rect = RectF::new(modal.x + 18.0, list_top, modal.w - 36.0, list_h);
        modal_state.list_rect = list_rect;

        let row_h = 38.0f32;
        let row_stride = 40.0f32;
        let total_list_h = (modal_state.entries.len() as f32) * row_stride + 8.0;
        modal_state.max_scroll_y = (total_list_h - list_rect.h).max(0.0);
        modal_state.scroll_y = modal_state.scroll_y.clamp(0.0, modal_state.max_scroll_y);

        r.push_clip(list_rect);
        if modal_state.entries.is_empty() {
            r.draw_text(
                "没有文件夹，请先添加。",
                RectF::new(list_rect.x + 8.0, list_rect.y + 16.0, list_rect.w - 16.0, 40.0),
                12.8,
                400,
                Theme::text_muted(),
                TextAlign::Center,
                false,
                true,
            );
        } else {
            let in_list = list_rect.contains(self.mouse_pos.0, self.mouse_pos.1);
            let white_fg = Color::rgb(255, 255, 255);
            for (idx, ent) in modal_state.entries.iter().enumerate() {
                let ry = list_rect.y + 2.0 + (idx as f32) * row_stride - modal_state.scroll_y;
                if ry + row_h < list_rect.y || ry > list_rect.bottom() {
                    continue;
                }
                let row_r = RectF::new(list_rect.x, ry, list_rect.w - 8.0, row_h);
                let row_hov = in_list && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                if row_hov {
                    r.fill_rounded_rect(row_r, 8.0, Theme::row_hover());
                }

                // Rounded checkbox
                let cb_sz = 18.0f32;
                let cb_r = RectF::new(
                    row_r.x + 8.0,
                    row_r.center_y() - cb_sz * 0.5,
                    cb_sz,
                    cb_sz,
                );
                if ent.checked {
                    r.fill_rounded_rect(cb_r, 5.0, Theme::accent());
                    r.draw_icon(SfIcon::Check, cb_r.inset(3.2, 3.2), white_fg);
                } else {
                    r.fill_rounded_rect(cb_r, 5.0, Theme::bg_primary().with_alpha(0.30));
                    r.stroke_rounded_rect_inset(
                        cb_r,
                        5.0,
                        if row_hov {
                            Theme::text_secondary()
                        } else {
                            Theme::text_muted()
                        },
                        1.3,
                    );
                }

                // Folder label / path
                r.draw_text(
                    &ent.label,
                    RectF::new(
                        cb_r.right() + 12.0,
                        row_r.y,
                        (row_r.right() - (cb_r.right() + 12.0) - 8.0).max(40.0),
                        row_r.h,
                    ),
                    13.2,
                    if ent.checked { 500 } else { 400 },
                    if ent.checked {
                        Theme::text_primary()
                    } else {
                        Theme::text_secondary()
                    },
                    TextAlign::Left,
                    true,
                    false,
                );

                let hit_y1 = row_r.y.max(list_rect.y);
                let hit_y2 = row_r.bottom().min(list_rect.bottom());
                if hit_y2 > hit_y1 + 1.0 {
                    self.hit_regions.push(HitRegion {
                        rect: RectF::new(row_r.x, hit_y1, row_r.w, hit_y2 - hit_y1),
                        action: UiAction::ToggleLocalFolderModalEntry(idx),
                    });
                }
            }
        }
        if modal_state.max_scroll_y > 0.5 {
            let track_h = (list_rect.h - 8.0).max(20.0);
            let ratio = (list_rect.h / total_list_h.max(1.0)).clamp(0.12, 0.92);
            let thumb_h = (track_h * ratio).max(22.0);
            let frac = (modal_state.scroll_y / modal_state.max_scroll_y).clamp(0.0, 1.0);
            let thumb_y = list_rect.y + 4.0 + (track_h - thumb_h) * frac;
            r.fill_rounded_rect(
                RectF::new(list_rect.right() - 4.0, thumb_y, 3.0, thumb_h),
                1.5,
                Theme::text_muted().with_alpha(0.45),
            );
        }
        r.pop_clip();

        // Bottom hairline + action buttons: secondary `添加文件夹` + primary accent `确认`
        r.draw_line(
            modal.x + 20.0,
            modal.bottom() - footer_h + 4.0,
            modal.right() - 20.0,
            modal.bottom() - footer_h + 4.0,
            Theme::separator(),
            1.0,
        );
        let widths = [
            dialog_button_width(r, "添加文件夹", 13.0, 500, 120.0),
            dialog_button_width(r, "好", 13.0, 600, 104.0),
        ];
        let (x, w) = (modal.x + 24.0, modal.w - 48.0);
        let rects = layout_dialog_buttons(&widths, x, w, modal.bottom() - 18.0, 36.0, true);
        self.draw_modal_capsule_button(
            r,
            rects[0],
            GlassBtnVariant::Regular,
            "添加文件夹",
            13.0,
            500,
            Theme::text_primary(),
            Some(UiAction::AddFolderInLocalFolderModal),
        );
        self.draw_modal_capsule_button(
            r,
            rects[1],
            GlassBtnVariant::Tinted(Theme::accent()),
            &i18n::ui_label("好"),
            13.0,
            600,
            Self::modal_tinted_fg(Theme::accent()),
            Some(UiAction::ConfirmLocalFolderPickerModal),
        );

        Self::finish_settings_style_modal_shell(r, modal, ease, pushed_fade, pushed_clip, 18.0);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_local_folder_modal = Some(modal_state);
        } else {
            self.local_folder_modal = Some(modal_state);
        }
    }
}
