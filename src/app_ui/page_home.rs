use super::*;

impl AppUi {
    /// Renders a circular Liquid Glass card hover action button (`Play` or `•••`) driven
    /// continuously by `hov_t` (`opacity = hov_t`, `scale = 0.88 + 0.12 * ease_out(hov_t)`).
    /// Renders whenever `hov_t > 0.005` (never boolean-gated on `is_hovered`) so the instant
    /// the pointer leaves a card, opacity and scale begin gliding smoothly to `0.0`.
    pub(in crate::app_ui) fn draw_card_hover_action_circle(
        &self,
        r: &mut D2DRenderer,
        base_rect: RectF,
        icon: SfIcon,
        icon_inset: f32,
        hov_t: f32,
    ) {
        let alpha = hov_t.clamp(0.0, 1.0);
        if alpha <= 0.005 {
            return;
        }
        let ease_out = 1.0 - (1.0 - alpha).powi(3);
        let scale = if self.settings.reduce_motion {
            1.0
        } else {
            0.88 + 0.12 * ease_out
        };
        let w = base_rect.w * scale;
        let h = base_rect.h * scale;
        let rect = RectF::new(
            base_rect.center_x() - w * 0.5,
            base_rect.center_y() - h * 0.5,
            w,
            h,
        );
        let pc_hov = alpha > 0.35 && base_rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button_alpha(
            rect,
            w.min(h) * 0.5,
            GlassBtnVariant::Regular,
            pc_hov,
            self.mouse_down && pc_hov,
            self.mouse_pos,
            self.glass_off(),
            alpha,
        );
        let scaled_inset = icon_inset * scale;
        r.draw_icon(
            icon,
            rect.inset(scaled_inset, scaled_inset),
            Theme::text_primary().with_alpha(alpha),
        );
    }

    pub(in crate::app_ui) fn draw_home_sections_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        sections: &[HomeSection],
        allow_motion: bool,
        from_browse: bool,
    ) -> f32 {
        let win_h = r.logical_height();
        let dpi_scale = r.dpi_scale.max(1.0);
        let pre_top = -0.75 * win_h;
        let pre_bot = win_h + 1.5 * win_h;
        let vp_center_y = win_h * 0.5;
        let mut visible_motion_candidates: Vec<(String, u32, f32)> = Vec::new();
        let mut prefetch_motion_candidates: Vec<(String, u32, f32)> = Vec::new();

        if allow_motion {
            self.visible_home_motion_urls.clear();
            self.visible_home_motion_targets.clear();
            self.prefetch_home_motion_targets.clear();
            self.rendered_home_motion_urls.clear();
            self.rendered_home_motion_cards.clear();
            self.drawn_home_motion_seqs.clear();
            self.visited_motion_fade_urls.clear();
        }

        r.draw_text(
            heading,
            RectF::new(x0, y, w, 40.0),
            30.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y += 52.0;

        // Non-blocking Guest Browsing CTA banner for unauthenticated Spotify users
        let sp_guest_cta = self.settings.playback_backend == PlaybackBackend::Spotify
            && matches!(self.route, PageRoute::Home | PageRoute::Browse)
            && !self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
            && !self.spotify_status.logged_in
            && self.settings.spotify_token.trim().is_empty()
            && !spotify_api::has_saved_session();
        if sp_guest_cta {
            let cta_h = 52.0;
            let cta_r = RectF::new(x0, y, w, cta_h);
            let sp_acc = PlaybackBackend::Spotify.accent_color();
            if cta_r.bottom() > 0.0 && cta_r.y < win_h {
                r.fill_rounded_rect(cta_r, 12.0, Theme::bg_elevated());
                r.stroke_rounded_rect(cta_r, 12.0, sp_acc.with_alpha(0.32), 1.0);
                let btn2_w = 122.0;
                let btn1_w = 148.0;
                let btns_total = btn1_w + btn2_w + 26.0;
                let txt_w = (w - btns_total - 20.0).max(120.0);
                r.draw_text(
                    "登录后可同步歌单和推荐，并播放完整歌曲",
                    RectF::new(cta_r.x + 16.0, cta_r.y, txt_w, cta_h),
                    12.6,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                if w >= 520.0 {
                    let b2_r = RectF::new(cta_r.right() - 12.0 - btn2_w, cta_r.y + 11.0, btn2_w, 30.0);
                    let b1_r = RectF::new(b2_r.x - 8.0 - btn1_w, cta_r.y + 11.0, btn1_w, 30.0);
                    self.draw_ipad_pill_btn(
                        r,
                        b1_r,
                        "登录 Spotify",
                        Some(sp_acc),
                        false,
                        Some(UiAction::StartSpotifyLogin),
                    );
                    self.draw_ipad_pill_btn(
                        r,
                        b2_r,
                        "粘贴 sp_dc 或令牌",
                        None,
                        false,
                        Some(UiAction::PasteSpotifyToken),
                    );
                }
            }
            y += cta_h + 18.0;
        }

        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let motion_enabled = allow_motion && self.effective_home_motion_enabled();
        let accent = self.settings.playback_backend.accent_color();

        for (s_idx, sec) in sections.iter().enumerate() {
            if sec.items.is_empty() && sec.tracks.is_empty() {
                continue;
            }
            let sec_key = if !sec.id.is_empty() {
                sec.id.as_str()
            } else {
                sec.title.as_str()
            };
            let is_expanded = self.expanded_shelf_ids.contains(sec_key);
            let total_count = if !sec.tracks.is_empty()
                && matches!(
                    sec.layout,
                    HomeSectionLayout::TrackGrid | HomeSectionLayout::RankedTracks
                )
            {
                sec.tracks.len()
            } else {
                sec.items.len()
            };

            if !sec.title.is_empty() {
                let hdr_visible = y + 28.0 >= 0.0 && y <= win_h;
                if hdr_visible {
                    let has_more_action = !matches!(sec.more, ShelfMoreTarget::None);
                    let title_str = if has_more_action
                        || matches!(
                            sec.layout,
                            HomeSectionLayout::SquareShelf
                                | HomeSectionLayout::TrackGrid
                                | HomeSectionLayout::CircularArtists
                                | HomeSectionLayout::RankedTracks
                        )
                    {
                        format!("{} ›", sec.title)
                    } else {
                        sec.title.clone()
                    };
                    let right_ctrl_w = if matches!(sec.more, ShelfMoreTarget::ExpandInline) {
                        124.0f32
                    } else if has_more_action {
                        92.0f32
                    } else {
                        0.0f32
                    };
                    let hdr_rect = RectF::new(x0, y, (w - right_ctrl_w - 8.0).max(160.0), 28.0);
                    let hdr_hov = has_more_action
                        && allow_hov
                        && hdr_rect.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.draw_text(
                        &title_str,
                        hdr_rect,
                        20.0,
                        700,
                        if hdr_hov { accent } else { Theme::text_primary() },
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if has_more_action {
                        let act = match &sec.more {
                            ShelfMoreTarget::ExpandInline => {
                                UiAction::ToggleHomeShelfExpand(sec_key.to_string())
                            }
                            other => UiAction::OpenShelfMore(other.clone()),
                        };
                        self.hit_regions.push(HitRegion {
                            rect: hdr_rect,
                            action: act.clone(),
                        });
                        if right_ctrl_w > 0.0 {
                            let more_lbl = match &sec.more {
                                ShelfMoreTarget::ExpandInline => {
                                    if is_expanded {
                                        "收起 ▴".to_string()
                                    } else {
                                        format!("查看全部 ({total_count}) ›")
                                    }
                                }
                                _ => "查看全部 ›".to_string(),
                            };
                            let more_r = RectF::new(x0 + w - right_ctrl_w, y + 3.0, right_ctrl_w, 22.0);
                            let m_hov = allow_hov && more_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                            r.draw_text(
                                &more_lbl,
                                more_r,
                                12.4,
                                500,
                                if m_hov { Theme::text_primary() } else { accent },
                                TextAlign::Right,
                                true,
                                false,
                            );
                            self.hit_regions.push(HitRegion {
                                rect: more_r,
                                action: act,
                            });
                        }
                    }
                }
                y += 28.0;
                if !sec.subtitle.is_empty() && !self.settings.playback_backend.is_apple_music() {
                    if y + 18.0 >= 0.0 && y <= win_h {
                        r.draw_text(
                            &sec.subtitle,
                            RectF::new(x0, y, w, 18.0),
                            12.2,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    y += 22.0;
                } else {
                    y += 6.0;
                }
            }

            if self.is_bili_video_mode() {
                if !sec.tracks.is_empty() {
                    let lim = if is_expanded {
                        sec.tracks.len()
                    } else {
                        sec.tracks.len().min(12)
                    };
                    y = self.draw_bili_video_track_grid(r, x0, y, w, &sec.tracks[..lim], "bsec")
                        + 12.0;
                } else if !sec.items.is_empty() {
                    let lim = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(12)
                    };
                    let slice = &sec.items[..lim];
                    if slice.iter().all(|it| it.track_input.is_some()) {
                        let grid_h = page_bili_home::bili_video_grid_height(w, slice.len(), 68.0);
                        if y + grid_h < -80.0 || y > win_h + 120.0 {
                            y += grid_h + 12.0;
                        } else {
                            let tracks: Vec<AgentTrackInput> =
                                slice.iter().filter_map(|it| it.track_input.clone()).collect();
                            y = self.draw_bili_video_track_grid(r, x0, y, w, &tracks, "bsec") + 12.0;
                        }
                    } else {
                        let grid_h = page_bili_home::bili_video_grid_height(w, slice.len(), 54.0);
                        if y + grid_h < -80.0 || y > win_h + 120.0 {
                            y += grid_h + 12.0;
                        } else {
                            let cards: Vec<MediaCardItem> = slice
                                .iter()
                                .cloned()
                                .map(platform_card_to_media_card)
                                .collect();
                            y = self.draw_bili_media_card_grid_16x9(r, x0, y, w, &cards) + 12.0;
                        }
                    }
                }
                continue;
            }

            match sec.layout {
                HomeSectionLayout::HomeTopPicks => {
                    let gap = 18.0;
                    let cols = if w >= 1220.0 {
                        4usize
                    } else if w >= 720.0 {
                        3usize
                    } else {
                        2usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = (card_w * 1.28).clamp(245.0, 415.0);
                    let target_px =
                        (card_w.max(card_h) * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(cols)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 16.0);
                    if y + shelf_h < pre_top.min(-420.0) || y > pre_bot.max(win_h + 720.0) {
                        y += shelf_h + 12.0;
                        continue;
                    }
                    let row_in_prefetch = y + card_h >= pre_top && y <= pre_bot;
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 16.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        let pick_vid_url = it
                            .motion_tall_video_url
                            .as_deref()
                            .or(it.motion_video_url.as_deref());
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, true);
                        }
                        if motion_enabled {
                            if let Some(u) = pick_vid_url {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_h)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let card_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && card_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_pick", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let pick_mf = if motion_enabled {
                            pick_vid_url.and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (pick_vid_url, &pick_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (pick_vid_url, pick_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, card_r, 16.0);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(card_r, 16.0, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !art_u.is_empty() {
                                drew = r.draw_rounded_artwork(art_u, true, card_r, 16.0, 1.0);
                            }
                            if let Some(ref mf) = pick_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, card_r, 16.0, fade_a) {
                                        drew = true;
                                    } else if !drew && !art_u.is_empty() {
                                        drew = r.draw_rounded_artwork(art_u, true, card_r, 16.0, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(card_r, 16.0, Theme::bg_elevated());
                        }
                        let scrim_y = cy + card_h * 0.48;
                        r.fill_linear_gradient_rect(
                            RectF::new(cx, scrim_y, card_w, card_h * 0.52),
                            16.0,
                            cx,
                            scrim_y,
                            cx,
                            cy + card_h,
                            Color::rgba(8, 8, 12, 0.0),
                            Color::rgba(6, 6, 10, 0.86),
                        );
                        let text_w = (card_w - 32.0).max(60.0);
                        let mut ty = cy + card_h - 24.0;
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx + 16.0, ty, text_w, 18.0),
                                12.6,
                                400,
                                Color::rgba(255, 255, 255, 0.80),
                                TextAlign::Left,
                                true,
                                false,
                            );
                            ty -= 23.0;
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(cx + 16.0, ty, text_w, 22.0),
                            16.2,
                            700,
                            Color::rgb(255, 255, 255),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if let Some(ref badge) = it.badge {
                            if !badge.is_empty() {
                                r.draw_text(
                                    &crate::i18n::ui_label(badge),
                                    RectF::new(cx + 16.0, ty - 18.0, text_w, 16.0),
                                    11.0,
                                    600,
                                    Color::rgba(255, 255, 255, 0.72),
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                            }
                        }
                        r.stroke_rounded_rect_inset(
                            card_r,
                            16.0,
                            Theme::ink(0.10 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle =
                                RectF::new(card_r.right() - 48.0, card_r.y + 14.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if let Some(ref tr) = it.track_input {
                                UiAction::PlaySingleTrack(tr.clone())
                            } else if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: it.artwork_url.clone(),
                                    motion_video_url: it
                                        .motion_video_url
                                        .clone()
                                        .or_else(|| it.motion_tall_video_url.clone()),
                                    card_rect: card_r,
                                    card_radius: 16.0,
                                }
                            };
                            self.hit_regions.push(HitRegion {
                                rect: card_r,
                                action: act,
                            });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    if motion_enabled && row_in_prefetch {
                        let base_dist = ((y + card_h * 0.5) - vp_center_y).abs();
                        for (extra_i, it) in sec.items.iter().skip(show_n).take(6).enumerate() {
                            if let Some(u) = it
                                .motion_tall_video_url
                                .as_deref()
                                .or(it.motion_video_url.as_deref())
                            {
                                prefetch_motion_candidates.push((
                                    u.to_string(),
                                    target_px,
                                    base_dist + ((extra_i + 1) as f32) * 140.0,
                                ));
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 16.0) + 12.0;
                }
                HomeSectionLayout::NewFeatureHero => {
                    let gap = 20.0;
                    let cols = if w >= 1480.0 {
                        3usize
                    } else if w >= 660.0 {
                        2usize
                    } else {
                        1usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let header_h = 62.0;
                    let art_h = (card_w * 0.56).clamp(165.0, 290.0);
                    let card_h = header_h + art_h;
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(cols * 2)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 18.0);
                    if y + shelf_h < -420.0 || y > win_h + 720.0 {
                        y += shelf_h + 14.0;
                        continue;
                    }
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 18.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, true);
                        }
                        if cy + card_h < 0.0 || cy > win_h {
                            continue;
                        }
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let art_r = RectF::new(cx, cy + header_h, card_w, art_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_nh", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let eyebrow = it
                            .badge
                            .as_deref()
                            .filter(|b| !b.is_empty())
                            .unwrap_or(if it.kind.contains("playlist") {
                                "更新歌单"
                            } else {
                                "新发行"
                            });
                        r.draw_text(
                            &crate::i18n::ui_label(eyebrow),
                            RectF::new(cx, cy, card_w, 15.0),
                            10.8,
                            700,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, cy + 16.0, card_w, 22.0),
                            17.0,
                            700,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx, cy + 39.0, card_w, 18.0),
                                14.0,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, 12.0);
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, 12.0, Theme::bg_elevated().with_alpha(0.28));
                        } else {
                            let drew = !art_u.is_empty()
                                && r.draw_rounded_artwork(art_u, true, art_r, 12.0, 1.0);
                            if !drew {
                                r.fill_rounded_rect(art_r, 12.0, Theme::bg_elevated());
                            }
                        }
                        r.stroke_rounded_rect_inset(
                            art_r,
                            12.0,
                            Theme::ink(0.09 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle =
                                RectF::new(art_r.right() - 46.0, art_r.bottom() - 46.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if let Some(ref tr) = it.track_input {
                                UiAction::PlaySingleTrack(tr.clone())
                            } else if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: it.artwork_url.clone(),
                                    motion_video_url: it.motion_video_url.clone(),
                                    card_rect: art_r,
                                    card_radius: 12.0,
                                }
                            };
                            self.hit_regions.push(HitRegion {
                                rect: full_r,
                                action: act,
                            });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 18.0) + 14.0;
                }
                HomeSectionLayout::HeroFlowcase => {
                    let gap = 18.0;
                    let cols = if w >= 1180.0 {
                        3usize
                    } else if w >= 680.0 {
                        2usize
                    } else {
                        1usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = (card_w * 0.62).clamp(180.0, 290.0);
                    let target_px =
                        (card_w.max(card_h) * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(6)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 16.0);
                    if y + shelf_h < pre_top.min(-420.0) || y > pre_bot.max(win_h + 720.0) {
                        y += shelf_h + 12.0;
                        continue;
                    }
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 16.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, true);
                        }
                        if motion_enabled {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_h)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let card_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && card_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_hero", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let hero_mf = if motion_enabled {
                            it.motion_video_url
                                .as_deref()
                                .and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (it.motion_video_url.as_deref(), &hero_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (it.motion_video_url.as_deref(), hero_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, card_r, 14.0);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(card_r, 14.0, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !art_u.is_empty() {
                                drew = r.draw_rounded_artwork(art_u, true, card_r, 14.0, 1.0);
                            }
                            if let Some(ref mf) = hero_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, card_r, 14.0, fade_a) {
                                        drew = true;
                                    } else if !drew && !art_u.is_empty() {
                                        drew = r.draw_rounded_artwork(art_u, true, card_r, 14.0, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(card_r, 14.0, Theme::bg_elevated());
                        }
                        let scrim_y = cy + card_h * 0.44;
                        r.fill_linear_gradient_rect(
                            RectF::new(cx, scrim_y, card_w, card_h * 0.56),
                            14.0,
                            cx,
                            scrim_y,
                            cx,
                            cy + card_h,
                            Color::rgba(8, 8, 12, 0.0),
                            Color::rgba(6, 6, 10, 0.84),
                        );
                        if let Some(ref badge) = it.badge {
                            if !badge.is_empty() {
                                r.draw_text(
                                    &crate::i18n::ui_label(badge),
                                    RectF::new(cx + 16.0, cy + card_h - 68.0, card_w - 32.0, 16.0),
                                    10.8,
                                    700,
                                    Color::rgba(255, 255, 255, 0.82),
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                            }
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(cx + 16.0, cy + card_h - 49.0, card_w - 72.0, 24.0),
                            17.0,
                            700,
                            Color::rgb(255, 255, 255),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx + 16.0, cy + card_h - 24.0, card_w - 72.0, 18.0),
                                12.6,
                                400,
                                Color::rgba(255, 255, 255, 0.80),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(
                            card_r,
                            14.0,
                            Theme::ink(0.10 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle = RectF::new(
                                card_r.right() - 48.0,
                                card_r.bottom() - 48.0,
                                34.0,
                                34.0,
                            );
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if let Some(ref tr) = it.track_input {
                                UiAction::PlaySingleTrack(tr.clone())
                            } else if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: it.artwork_url.clone(),
                                    motion_video_url: it
                                        .motion_video_url
                                        .clone()
                                        .or_else(|| it.motion_tall_video_url.clone()),
                                    card_rect: card_r,
                                    card_radius: 14.0,
                                }
                            };
                            self.hit_regions.push(HitRegion {
                                rect: card_r,
                                action: act,
                            });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 16.0) + 12.0;
                }
                HomeSectionLayout::TrackGrid => {
                    let gap = 14.0;
                    let cols = ((w + gap) / 320.0).floor().clamp(1.0, 3.0) as usize;
                    let col_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let row_h = 58.0;
                    let has_explicit_tracks = !sec.tracks.is_empty();
                    let total_n = if has_explicit_tracks {
                        sec.tracks.len()
                    } else {
                        sec.items.len()
                    };
                    let show_n = if is_expanded {
                        total_n
                    } else {
                        total_n.min(cols * 4)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (row_h + 4.0);
                    if y + shelf_h < -320.0 || y > win_h + 520.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    let mut track_ord = 0usize;
                    for idx in 0..show_n {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (col_w + gap);
                        let cy = y + (row as f32) * (row_h + 4.0);
                        let (item_id, title_s, sub_s, art_u, play_track_idx) = if has_explicit_tracks {
                            let tr = &sec.tracks[idx];
                            (
                                tr.id.as_str(),
                                tr.name.as_str(),
                                tr.artist_name.as_str(),
                                tr.artwork_url.as_deref().unwrap_or(""),
                                Some(idx),
                            )
                        } else {
                            let it = &sec.items[idx];
                            let is_tr = it.track_input.is_some() || is_direct_song_kind(&it.kind);
                            let ord = if is_tr {
                                let o = track_ord;
                                track_ord += 1;
                                Some(o)
                            } else {
                                None
                            };
                            if let Some(ref tr) = it.track_input {
                                (
                                    tr.id.as_str(),
                                    tr.name.as_str(),
                                    tr.artist_name.as_str(),
                                    tr.artwork_url.as_deref().unwrap_or(""),
                                    ord,
                                )
                            } else {
                                (
                                    it.id.as_str(),
                                    it.title.as_str(),
                                    it.subtitle.as_str(),
                                    it.artwork_url.as_deref().unwrap_or(""),
                                    ord,
                                )
                            }
                        };
                        if cy + row_h >= -300.0 && cy <= win_h + 480.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, false);
                        }
                        if cy + row_h < 0.0 || cy > win_h {
                            continue;
                        }
                        let row_r = RectF::new(cx, cy, col_w, row_h);
                        let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_tr", item_id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                row_r,
                                9.0,
                                Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t),
                            );
                        }
                        let art_r = RectF::new(cx + 6.0, cy + 5.0, 48.0, 48.0);
                        let drew = !art_u.is_empty()
                            && r.draw_rounded_artwork(art_u, false, art_r, 6.0, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, 6.0, Theme::bg_elevated());
                            r.draw_icon(
                                SfIcon::MusicNote,
                                art_r.inset(14.0, 14.0),
                                Theme::text_muted(),
                            );
                        }
                        if hov_t > 0.005 {
                            r.fill_rounded_rect(art_r, 6.0, Color::rgba(0, 0, 0, 0.44 * hov_t));
                            r.draw_icon(
                                SfIcon::Play,
                                art_r.inset(13.0, 13.0),
                                Color::rgba(255, 255, 255, hov_t),
                            );
                        }
                        r.draw_text(
                            title_s,
                            RectF::new(art_r.right() + 12.0, cy + 9.0, (col_w - 74.0).max(40.0), 20.0),
                            13.8,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            sub_s,
                            RectF::new(art_r.right() + 12.0, cy + 31.0, (col_w - 74.0).max(40.0), 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_line(
                            art_r.right() + 12.0,
                            row_r.bottom(),
                            row_r.right() - 8.0,
                            row_r.bottom(),
                            Theme::separator(),
                            1.0,
                        );
                        if let Some(t_idx) = play_track_idx {
                            self.hit_regions.push(HitRegion {
                                rect: row_r,
                                action: UiAction::PlayShelfTrack {
                                    from_browse,
                                    section_index: s_idx,
                                    track_index: t_idx,
                                },
                            });
                        } else if !item_id.is_empty() {
                            let it = &sec.items[idx];
                            self.hit_regions.push(HitRegion {
                                rect: row_r,
                                action: UiAction::PlayContainer {
                                    kind: if it.kind.is_empty() {
                                        "songs".to_string()
                                    } else {
                                        it.kind.clone()
                                    },
                                    id: it.id.clone(),
                                    shuffle: false,
                                },
                            });
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (row_h + 4.0) + 22.0;
                }
                HomeSectionLayout::RankedTracks => {
                    let row_h = 54.0f32;
                    let has_explicit_tracks = !sec.tracks.is_empty();
                    let total_n = if has_explicit_tracks {
                        sec.tracks.len()
                    } else {
                        sec.items
                            .iter()
                            .filter(|c| c.track_input.is_some() || is_direct_song_kind(&c.kind))
                            .count()
                    };
                    let show_n = if is_expanded {
                        total_n
                    } else {
                        total_n.min(10)
                    };
                    let shelf_h = (show_n as f32) * row_h;
                    if y + shelf_h < -320.0 || y > win_h + 520.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    let mut item_iter = if has_explicit_tracks {
                        None
                    } else {
                        Some(
                            sec.items
                                .iter()
                                .filter(|c| c.track_input.is_some() || is_direct_song_kind(&c.kind)),
                        )
                    };
                    for idx in 0..show_n {
                        let ry = y + (idx as f32) * row_h;
                        let (tr_id, tr_name, tr_artist, tr_album, art_u, dur_sec, badge_txt) =
                            if has_explicit_tracks {
                                let tr = &sec.tracks[idx];
                                let b = sec
                                    .items
                                    .get(idx)
                                    .and_then(|c| c.badge.as_deref())
                                    .unwrap_or("");
                                (
                                    tr.id.as_str(),
                                    tr.name.as_str(),
                                    tr.artist_name.as_str(),
                                    tr.album_name.as_str(),
                                    tr.artwork_url.as_deref().unwrap_or(""),
                                    tr.duration_sec,
                                    b,
                                )
                            } else {
                                let Some(it) = item_iter.as_mut().and_then(|it| it.next()) else {
                                    break;
                                };
                                let b = it.badge.as_deref().unwrap_or("");
                                if let Some(ref tr) = it.track_input {
                                    (
                                        tr.id.as_str(),
                                        tr.name.as_str(),
                                        tr.artist_name.as_str(),
                                        tr.album_name.as_str(),
                                        tr.artwork_url.as_deref().unwrap_or(""),
                                        tr.duration_sec,
                                        b,
                                    )
                                } else {
                                    (
                                        it.id.as_str(),
                                        it.title.as_str(),
                                        it.subtitle.as_str(),
                                        "",
                                        it.artwork_url.as_deref().unwrap_or(""),
                                        0.0,
                                        b,
                                    )
                                }
                            };
                        if ry + row_h >= -280.0 && ry <= win_h + 420.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, false);
                        }
                        if ry + row_h < 0.0 || ry > win_h {
                            continue;
                        }
                        let row_r = RectF::new(x0, ry, w, row_h);
                        let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_rk", tr_id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                row_r,
                                9.0,
                                Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t),
                            );
                        }
                        let rank_col = if idx < 3 {
                            accent
                        } else {
                            Theme::text_muted()
                        };
                        r.draw_text(
                            &format!("{}", idx + 1),
                            RectF::new(x0 + 4.0, ry, 28.0, row_h),
                            14.0,
                            if idx < 3 { 700 } else { 500 },
                            rank_col,
                            TextAlign::Center,
                            true,
                            false,
                        );
                        let art_r = RectF::new(x0 + 38.0, ry + 6.0, 42.0, 42.0);
                        let drew = !art_u.is_empty()
                            && r.draw_rounded_artwork(art_u, false, art_r, 6.0, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, 6.0, Theme::bg_elevated());
                            r.draw_icon(
                                SfIcon::MusicNote,
                                art_r.inset(12.0, 12.0),
                                Theme::text_muted(),
                            );
                        }
                        let right_w = if !badge_txt.is_empty() { 130.0 } else { 56.0 };
                        let mid_x = art_r.right() + 12.0;
                        let mid_w = (x0 + w - right_w - mid_x - 8.0).max(80.0);
                        r.draw_text(
                            tr_name,
                            RectF::new(mid_x, ry + 7.0, mid_w, 20.0),
                            13.8,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        let sub_owned;
                        let sub_ref: &str = if !tr_album.is_empty() {
                            sub_owned = format!("{tr_artist} · {tr_album}");
                            sub_owned.as_str()
                        } else {
                            tr_artist
                        };
                        r.draw_text(
                            sub_ref,
                            RectF::new(mid_x, ry + 29.0, mid_w, 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !badge_txt.is_empty() {
                            r.draw_text(
                                &crate::i18n::ui_label(badge_txt),
                                RectF::new(x0 + w - right_w, ry, right_w - 10.0, row_h),
                                12.0,
                                500,
                                Theme::text_secondary(),
                                TextAlign::Right,
                                true,
                                false,
                            );
                        } else if dur_sec > 0.5 {
                            let ds = dur_sec.round() as u64;
                            r.draw_text(
                                &format!("{}:{:02}", ds / 60, ds % 60),
                                RectF::new(x0 + w - 56.0, ry, 46.0, row_h),
                                12.0,
                                400,
                                Theme::text_muted(),
                                TextAlign::Right,
                                true,
                                false,
                            );
                        }
                        r.draw_line(
                            mid_x,
                            row_r.bottom(),
                            row_r.right() - 8.0,
                            row_r.bottom(),
                            Theme::separator(),
                            1.0,
                        );
                        self.hit_regions.push(HitRegion {
                            rect: row_r,
                            action: UiAction::PlayShelfTrack {
                                from_browse,
                                section_index: s_idx,
                                track_index: idx,
                            },
                        });
                    }
                    y += (show_n as f32) * row_h + 22.0;
                }
                HomeSectionLayout::QuickActionGrid => {
                    let gap = 14.0;
                    let cols = if w >= 1180.0 {
                        4usize
                    } else if w >= 720.0 {
                        3usize
                    } else {
                        2usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = 66.0f32;
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(cols * 2)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 12.0);
                    if y + shelf_h < -280.0 || y > win_h + 420.0 {
                        y += shelf_h + 18.0;
                        continue;
                    }
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 12.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        if cy + card_h >= -280.0 && cy <= win_h + 420.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, false);
                        }
                        if cy + card_h < 0.0 || cy > win_h {
                            continue;
                        }
                        let card_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && card_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_qa", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        r.fill_rounded_rect(
                            card_r,
                            12.0,
                            Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t),
                        );
                        r.stroke_rounded_rect_inset(
                            card_r,
                            12.0,
                            Theme::ink(0.08 + 0.10 * hov_t),
                            1.0,
                        );
                        let art_r = RectF::new(cx + 9.0, cy + 9.0, 48.0, 48.0);
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, 8.0);
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, 8.0, Theme::bg_elevated().with_alpha(0.28));
                        } else {
                            let drew = !art_u.is_empty()
                                && r.draw_rounded_artwork(art_u, false, art_r, 8.0, 1.0);
                            if !drew {
                                r.fill_rounded_rect(art_r, 8.0, accent.with_alpha(0.22));
                                r.draw_icon(SfIcon::Sparkles, art_r.inset(12.0, 12.0), accent);
                            }
                        }
                        let tx = art_r.right() + 12.0;
                        let tw = (card_r.right() - tx - 12.0).max(50.0);
                        r.draw_text(
                            &it.title,
                            RectF::new(tx, cy + 13.0, tw, 20.0),
                            14.0,
                            600,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(tx, cy + 35.0, tw, 17.0),
                                11.8,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        if !it.id.is_empty() {
                            let is_direct = matches!(
                                it.kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if let Some(ref tr) = it.track_input {
                                UiAction::PlaySingleTrack(tr.clone())
                            } else if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: it.artwork_url.clone(),
                                    motion_video_url: it.motion_video_url.clone(),
                                    card_rect: art_r,
                                    card_radius: 8.0,
                                }
                            };
                            self.hit_regions.push(HitRegion {
                                rect: card_r,
                                action: act,
                            });
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 12.0) + 18.0;
                }
                HomeSectionLayout::CircularArtists => {
                    let gap = 18.0;
                    let cols = ((w + gap) / 168.0).floor().clamp(3.0, 7.0) as usize;
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = card_w + 48.0;
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(cols)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    if y + shelf_h < -320.0 || y > win_h + 520.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 14.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        if cy + card_h >= -320.0 && cy <= win_h + 520.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, false);
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let art_r = RectF::new(cx, cy, card_w, card_w);
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_art", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                full_r.inset(-6.0, -6.0),
                                14.0,
                                Theme::ink(0.05 * hov_t),
                            );
                        }
                        let rad = card_w * 0.5;
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, rad);
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, rad, Theme::bg_elevated().with_alpha(0.28));
                        } else {
                            let drew = !art_u.is_empty()
                                && r.draw_rounded_artwork(art_u, false, art_r, rad, 1.0);
                            if !drew {
                                r.fill_rounded_rect(art_r, rad, Theme::bg_elevated());
                                r.draw_icon(
                                    SfIcon::PersonSquare,
                                    art_r.inset(card_w * 0.30, card_w * 0.30),
                                    Theme::text_muted(),
                                );
                            }
                        }
                        r.stroke_rounded_rect_inset(
                            art_r,
                            rad,
                            Theme::ink(0.10 + 0.16 * hov_t),
                            1.0,
                        );
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, art_r.bottom() + 8.0, card_w, 19.0),
                            13.5,
                            600,
                            Theme::text_primary(),
                            TextAlign::Center,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx, art_r.bottom() + 27.0, card_w, 17.0),
                                11.8,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Center,
                                true,
                                false,
                            );
                        }
                        if !it.id.is_empty() {
                            self.hit_regions.push(HitRegion {
                                rect: full_r,
                                action: UiAction::OpenContainerFromCard {
                                    kind: it.kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: it.artwork_url.clone(),
                                    motion_video_url: None,
                                    card_rect: art_r,
                                    card_radius: rad,
                                },
                            });
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 14.0) + 22.0;
                }
                HomeSectionLayout::SquareShelf | HomeSectionLayout::RadioStationRow => {
                    let gap = 18.0;
                    let cols = ((w + gap) / 188.0).floor().clamp(2.0, 6.0) as usize;
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = card_w + 48.0;
                    let target_px = (card_w * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    let max_rows = if sections.len() >= 4 { 1 } else { 2 };
                    let show_n = if is_expanded {
                        sec.items.len()
                    } else {
                        sec.items.len().min(cols * max_rows)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    if y + shelf_h < pre_top.min(-360.0) || y > pre_bot.max(win_h + 560.0) {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    for (idx, it) in sec.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 14.0);
                        let art_u = it.artwork_url.as_deref().unwrap_or("");
                        if cy + card_h >= -360.0 && cy <= win_h + 560.0 && !art_u.is_empty() {
                            self.request_artwork(r, art_u, false);
                        }
                        if motion_enabled {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_w)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let art_r = RectF::new(cx, cy, card_w, card_w);
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("hs_sq", &it.id)
                                ^ ((s_idx as u64) << 16)
                                ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                full_r.inset(-6.0, -6.0),
                                14.0,
                                Theme::ink(0.052 * hov_t),
                            );
                        }
                        let is_artist_card = is_artist_media_kind(&it.kind);
                        let card_rad = if is_artist_card { card_w * 0.5 } else { 12.0 };
                        let sq_mf = if motion_enabled && !is_artist_card {
                            it.motion_video_url
                                .as_deref()
                                .and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (it.motion_video_url.as_deref(), &sq_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (it.motion_video_url.as_deref(), sq_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, card_rad);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, card_rad, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !art_u.is_empty() {
                                drew = r.draw_rounded_artwork(art_u, false, art_r, card_rad, 1.0);
                            }
                            if let Some(ref mf) = sq_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, art_r, card_rad, fade_a) {
                                        drew = true;
                                    } else if !drew && !art_u.is_empty() {
                                        drew =
                                            r.draw_rounded_artwork(art_u, false, art_r, card_rad, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(art_r, card_rad, Theme::bg_elevated());
                            r.draw_icon(
                                if is_artist_card {
                                    SfIcon::PersonSquare
                                } else if it.kind == "station" || it.kind == "bili-channel" {
                                    SfIcon::Radio
                                } else {
                                    SfIcon::Albums
                                },
                                art_r.inset(card_w * 0.34, card_w * 0.34),
                                Theme::text_muted(),
                            );
                        }
                        if let Some(ref b) = it.badge {
                            if b == "LIVE" {
                                let badge_r = RectF::new(cx + 8.0, cy + 8.0, 44.0, 19.0);
                                r.fill_rounded_rect(badge_r, 9.5, Theme::accent());
                                r.draw_text(
                                    "LIVE",
                                    badge_r,
                                    9.5,
                                    700,
                                    Color::rgb(255, 255, 255),
                                    TextAlign::Center,
                                    true,
                                    false,
                                );
                            }
                        }
                        r.stroke_rounded_rect_inset(
                            art_r,
                            card_rad,
                            Theme::ink(0.08 + 0.16 * hov_t),
                            1.0,
                        );
                        let play_circle =
                            RectF::new(art_r.right() - 40.0, art_r.bottom() - 40.0, 32.0, 32.0);
                        if !is_artist_card {
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                8.0,
                                hov_t,
                            );
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, art_r.bottom() + 8.0, card_w, 19.0),
                            13.5,
                            500,
                            Theme::text_primary(),
                            if is_artist_card {
                                TextAlign::Center
                            } else {
                                TextAlign::Left
                            },
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.subtitle,
                            RectF::new(cx, art_r.bottom() + 27.0, card_w, 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            if is_artist_card {
                                TextAlign::Center
                            } else {
                                TextAlign::Left
                            },
                            true,
                            false,
                        );
                        if !it.id.is_empty() {
                            let is_direct = matches!(
                                it.kind.as_str(),
                                "stations"
                                    | "songs"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            if is_direct {
                                let act = if let Some(ref tr) = it.track_input {
                                    UiAction::PlaySingleTrack(tr.clone())
                                } else {
                                    UiAction::PlayContainer {
                                        kind: it.kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    }
                                };
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: act,
                                });
                            } else {
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: UiAction::OpenContainerFromCard {
                                        kind: it.kind.clone(),
                                        id: it.id.clone(),
                                        title_hint: it.title.clone(),
                                        artwork_url: it.artwork_url.clone(),
                                        motion_video_url: it.motion_video_url.clone(),
                                        card_rect: art_r,
                                        card_radius: card_rad,
                                    },
                                });
                                if !is_artist_card {
                                    self.hit_regions.push(HitRegion {
                                        rect: play_circle,
                                        action: UiAction::PlayContainer {
                                            kind: it.kind.clone(),
                                            id: it.id.clone(),
                                            shuffle: false,
                                        },
                                    });
                                }
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    if motion_enabled && y + shelf_h >= pre_top && y <= pre_bot {
                        let base_dist = ((y + shelf_h * 0.5) - vp_center_y).abs();
                        for (extra_i, it) in sec.items.iter().skip(show_n).take(6).enumerate() {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                prefetch_motion_candidates.push((
                                    u.to_string(),
                                    target_px,
                                    base_dist + ((extra_i + 1) as f32) * 140.0,
                                ));
                            }
                        }
                    }
                    y += shelf_h + 22.0;
                }
            }
        }

        if allow_motion {
            let home_slot_cap = self.effective_home_motion_slot_cap();
            visible_motion_candidates.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (u, target_px, dist) in visible_motion_candidates {
                if let Some(existing) = self
                    .visible_home_motion_targets
                    .iter_mut()
                    .find(|(eu, _)| eu == &u)
                {
                    existing.1 = existing.1.max(target_px);
                    continue;
                }
                if self.visible_home_motion_targets.len() < home_slot_cap {
                    self.visible_home_motion_urls.push(u.clone());
                    self.visible_home_motion_targets.push((u, target_px));
                } else {
                    prefetch_motion_candidates.push((u, target_px, dist));
                }
            }

            prefetch_motion_candidates.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (u, target_px, _) in prefetch_motion_candidates {
                if self.visible_home_motion_urls.iter().any(|vu| vu == &u) {
                    continue;
                }
                if let Some(existing) = self
                    .prefetch_home_motion_targets
                    .iter_mut()
                    .find(|(eu, _)| eu == &u)
                {
                    existing.1 = existing.1.max(target_px);
                    continue;
                }
                if self.prefetch_home_motion_targets.len() >= 32 {
                    break;
                }
                self.prefetch_home_motion_targets.push((u, target_px));
            }

            let visited = &self.visited_motion_fade_urls;
            self.motion_fade_alphas.retain(|k, _| visited.contains(k));
        }
        y
    }


    pub(in crate::app_ui) fn draw_recent_history_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let be = self.settings.playback_backend;
        let caps = be.capabilities();
        let accent = be.accent_color();
        let heading = if be.is_apple_music() {
            "最近添加与播放"
        } else if be == PlaybackBackend::Bilibili {
            "历史记录"
        } else {
            "听歌记录"
        };
        let has_local = !self.play_history_store.entries_for(be).is_empty();
        let head_w = if has_local {
            (w - 134.0).max(140.0)
        } else {
            w
        };
        r.draw_text(
            heading,
            RectF::new(x0, y, head_w, 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if has_local {
            let clr_r = RectF::new(x0 + w - 122.0, y + 4.0, 122.0, 30.0);
            self.draw_ipad_pill_btn(
                r,
                clr_r,
                "清空记录",
                None,
                true,
                Some(UiAction::ClearLocalPlayHistory),
            );
        }
        y += 46.0;

        let has_containers = !self.recent_history_bundle.recent_containers.is_empty()
            || self
                .lib_cards
                .get("recent")
                .is_some_and(|v| !v.is_empty())
            || be.is_apple_music();
        let show_rank_tabs = caps.has_top_rank
            || !self.recent_history_bundle.top_week.is_empty()
            || !self.recent_history_bundle.top_all_time.is_empty();

        let mut tabs: Vec<(PlayHistoryTab, &str)> = Vec::with_capacity(4);
        if be.is_apple_music() && has_containers {
            tabs.push((PlayHistoryTab::RecentContainers, "最近添加"));
            tabs.push((PlayHistoryTab::RecentTracks, "最近播放"));
        } else {
            tabs.push((PlayHistoryTab::RecentTracks, "最近播放"));
            if show_rank_tabs {
                tabs.push((PlayHistoryTab::TopWeek, "听歌排行 · 周榜"));
                tabs.push((PlayHistoryTab::TopAllTime, "听歌排行 · 总榜"));
            }
            if has_containers {
                tabs.push((PlayHistoryTab::RecentContainers, "最近歌单与专辑"));
            }
        }
        if !tabs.iter().any(|(t, _)| *t == self.active_history_tab) {
            self.active_history_tab = tabs[0].0;
        }

        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let mut tx = x0;
        for (tab, lbl) in &tabs {
            let sel = self.active_history_tab == *tab;
            let tr_lbl = i18n::translate_ui_text(lbl);
            let mw = r.measure_single_line_text_width(tr_lbl.as_ref(), 12.8, if sel { 600 } else { 500 });
            let pw = if mw > 1.0 {
                (mw + 28.0).clamp(80.0, 200.0)
            } else {
                (tr_lbl.chars().count() as f32 * 9.5 + 30.0).clamp(80.0, 200.0)
            };
            if tx + pw > x0 + w && tx > x0 {
                tx = x0;
                y += 38.0;
            }
            let pill = RectF::new(tx, y, pw, 30.0);
            let hov = allow_hov && pill.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("hist_tab", lbl),
                hov,
            );
            r.fill_rounded_rect(
                pill,
                15.0,
                if sel {
                    accent
                } else {
                    Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t)
                },
            );
            if !sel && !Theme::is_light() {
                r.stroke_rounded_rect_inset(
                    pill,
                    15.0,
                    Theme::ink(0.08 + 0.08 * hov_t),
                    0.9,
                );
            }
            r.draw_text(
                lbl,
                pill,
                12.8,
                if sel { 600 } else { 500 },
                if sel {
                    Theme::on_accent(accent)
                } else {
                    Theme::text_primary()
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: pill,
                action: UiAction::SetPlayHistoryTab(*tab),
            });
            tx += pw + 8.0;
        }
        y += 42.0;

        if let Some(ref note) = self.recent_history_bundle.note {
            if !note.trim().is_empty() {
                r.draw_text(
                    note,
                    RectF::new(x0, y, w, 20.0),
                    12.2,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                y += 26.0;
            }
        }

        let active_tab = self.active_history_tab;
        if active_tab == PlayHistoryTab::RecentContainers {
            let cache_key = Some((self.recent_history_rev, be));
            let use_bundle = !self.recent_history_bundle.recent_containers.is_empty();
            if use_bundle {
                if self.cached_recent_containers_key != cache_key {
                    self.cached_recent_containers = self
                        .recent_history_bundle
                        .recent_containers
                        .iter()
                        .cloned()
                        .map(platform_card_to_media_card)
                        .collect();
                    self.cached_recent_containers_key = cache_key;
                }
                let cards = std::mem::take(&mut self.cached_recent_containers);
                let out = self.draw_media_card_grid(r, x0, y, w, &cards);
                self.cached_recent_containers = cards;
                return out;
            }
            let has_lib_recent = self.lib_cards.get("recent").is_some_and(|v| !v.is_empty());
            if has_lib_recent {
                let cards = self.lib_cards.remove("recent").unwrap_or_default();
                let out = self.draw_media_card_grid(r, x0, y, w, &cards);
                self.lib_cards.insert("recent".to_string(), cards);
                return out;
            }
            if be.is_apple_music() && self.settings.user_token.is_empty() {
                return self.draw_connect_account_prompt(r, x0, y, w);
            }
            if self.is_showing_loading_skeleton() {
                return self.draw_skeleton_card_grid(r, x0, y, w, 2);
            }
            r.draw_text(
                "暂无记录",
                RectF::new(x0, y + 16.0, w, 26.0),
                14.2,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            return y + 72.0;
        }

        let cache_key = Some((self.recent_history_rev, be));
        if active_tab == PlayHistoryTab::RecentTracks && self.cached_merged_recent_key != cache_key {
            self.cached_merged_recent_tracks = self.merged_recent_history_tracks();
            self.cached_merged_recent_key = cache_key;
        }
        let entries: Vec<PlayHistoryEntry> = match active_tab {
            PlayHistoryTab::RecentTracks => std::mem::take(&mut self.cached_merged_recent_tracks),
            PlayHistoryTab::TopWeek => std::mem::take(&mut self.recent_history_bundle.top_week),
            PlayHistoryTab::TopAllTime => {
                std::mem::take(&mut self.recent_history_bundle.top_all_time)
            }
            PlayHistoryTab::RecentContainers => Vec::new(),
        };

        if entries.is_empty() {
            if self.is_showing_loading_skeleton() {
                return self.draw_skeleton_track_rows(r, x0, y, w, 8);
            }
            let empty_msg = match active_tab {
                PlayHistoryTab::TopWeek | PlayHistoryTab::TopAllTime => {
                    "暂无听歌排行"
                }
                _ => "暂无听歌记录",
            };
            r.draw_text(
                empty_msg,
                RectF::new(x0, y + 16.0, w, 26.0),
                14.2,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            return y + 72.0;
        }

        let win_h = r.logical_height();
        let row_h = 56.0f32;
        let is_rank_tab = matches!(
            active_tab,
            PlayHistoryTab::TopWeek | PlayHistoryTab::TopAllTime
        );
        let now_unix = current_unix_sec();
        let cur_title = self.smtc.title.clone();
        let cur_aid = self.smtc.adam_id.clone();

        if self.is_bili_video_mode() {
            thread_local! {
                static HIST_QUEUE_CACHE: std::cell::RefCell<Option<(u64, usize, std::sync::Arc<Vec<AgentTrackInput>>)>> =
                    const { std::cell::RefCell::new(None) };
            }
            let mut sig: u64 = 0xcbf2_9ce4_8422_2325 ^ (entries.len() as u64);
            for e in &entries {
                for &b in e.track.id.as_bytes() {
                    sig ^= b as u64;
                    sig = sig.wrapping_mul(0x0100_0000_01b3);
                }
                sig ^= e.played_at_unix.unwrap_or(0);
                sig = sig.wrapping_mul(0x0100_0000_01b3);
            }
            let queue = HIST_QUEUE_CACHE.with(|cell| {
                let mut slot = cell.borrow_mut();
                if let Some((csig, clen, ref arc)) = *slot {
                    if csig == sig
                        && clen == entries.len()
                        && arc.iter().zip(entries.iter()).all(|(a, b)| a.id == b.track.id)
                    {
                        return std::sync::Arc::clone(arc);
                    }
                }
                let built = std::sync::Arc::new(
                    entries.iter().map(|e| e.track.clone()).collect::<Vec<_>>(),
                );
                *slot = Some((sig, entries.len(), std::sync::Arc::clone(&built)));
                built
            });
            let out_y = self.draw_bili_video_track_grid_arc(r, x0, y + 4.0, w, &queue, "bhist");
            match active_tab {
                PlayHistoryTab::RecentTracks => self.cached_merged_recent_tracks = entries,
                PlayHistoryTab::TopWeek => self.recent_history_bundle.top_week = entries,
                PlayHistoryTab::TopAllTime => self.recent_history_bundle.top_all_time = entries,
                PlayHistoryTab::RecentContainers => {}
            }
            return out_y + 20.0;
        }

        let total = entries.len();
        let first_vis = (((-y - 120.0) / row_h).floor().max(0.0) as usize).min(total);
        let last_vis =
            ((((win_h - y + 120.0) / row_h).ceil().max(0.0) as usize) + 1).min(total);

        for idx in first_vis..last_vis {
            let entry = &entries[idx];
            let tr = &entry.track;
            let ry = y + (idx as f32) * row_h;
            let row_r = RectF::new(x0, ry, w, row_h);
            let art_u = tr.artwork_url.as_deref().unwrap_or("");
            if !art_u.is_empty() {
                self.request_artwork(r, art_u, false);
            }
            let is_playing_row = (!cur_title.is_empty() && tr.name == cur_title)
                || cur_aid
                    .as_deref()
                    .is_some_and(|a| !a.is_empty() && tr.effective_adam_id_str() == a);
            let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("hist_row", &tr.id) ^ ((idx as u64) << 24),
                is_hov,
            );

            if is_rank_tab {
                if let Some(sc) = entry.score {
                    let ratio = (sc / 100.0).clamp(0.0, 1.0);
                    if ratio > 0.01 {
                        r.fill_rounded_rect(
                            RectF::new(x0, ry + 3.0, w * ratio, row_h - 6.0),
                            8.0,
                            accent.with_alpha(0.065),
                        );
                    }
                }
            }
            if is_playing_row || hov_t > 0.008 {
                let bg = if is_playing_row {
                    accent.with_alpha(0.11 + 0.05 * hov_t)
                } else {
                    Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t)
                };
                r.fill_rounded_rect(row_r, 9.0, bg);
            }

            let rank_col = if is_playing_row || (is_rank_tab && idx < 3) {
                accent
            } else {
                Theme::text_muted()
            };
            r.draw_text(
                &format!("{}", idx + 1),
                RectF::new(x0 + 4.0, ry, 30.0, row_h),
                13.5,
                if is_rank_tab && idx < 3 { 700 } else { 500 },
                rank_col,
                TextAlign::Center,
                true,
                false,
            );

            let art_r = RectF::new(x0 + 38.0, ry + 6.0, 44.0, 44.0);
            let drew = !art_u.is_empty() && r.draw_rounded_artwork(art_u, false, art_r, 6.0, 1.0);
            if !drew {
                r.fill_rounded_rect(art_r, 6.0, Theme::bg_elevated());
                r.draw_icon(
                    SfIcon::MusicNote,
                    art_r.inset(13.0, 13.0),
                    Theme::text_muted(),
                );
            }
            if hov_t > 0.005 {
                r.fill_rounded_rect(art_r, 6.0, Color::rgba(0, 0, 0, 0.44 * hov_t));
                r.draw_icon(
                    SfIcon::Play,
                    art_r.inset(12.0, 12.0),
                    Color::rgba(255, 255, 255, hov_t),
                );
            }

            let badge_s = if let Some(ref b) = entry.subtitle_badge {
                b.clone()
            } else if is_rank_tab {
                if let Some(cnt) = entry.play_count {
                    format!("播放 {cnt} 次")
                } else if let Some(sc) = entry.score {
                    format!("{:.0}%", sc.clamp(0.0, 100.0))
                } else {
                    String::new()
                }
            } else if let Some(prog) = entry.progress_sec.filter(|&p| p >= 5.0) {
                Self::format_history_progress_mmss(prog)
            } else if let Some(cnt) = entry.play_count.filter(|&c| c > 1) {
                let ts = entry.effective_played_at_ms() / 1000;
                if ts > 0 {
                    format!(
                        "{} · {} 次",
                        Self::format_history_relative_time(now_unix, ts as u64),
                        cnt
                    )
                } else {
                    format!("播放 {cnt} 次")
                }
            } else {
                let ts = entry.effective_played_at_ms() / 1000;
                if ts > 0 {
                    Self::format_history_relative_time(now_unix, ts as u64)
                } else {
                    String::new()
                }
            };

            let right_w = if !badge_s.is_empty() { 156.0 } else { 58.0 };
            let mid_x = art_r.right() + 12.0;
            let mid_w = (x0 + w - right_w - mid_x - 8.0).max(90.0);

            r.draw_text(
                &tr.name,
                RectF::new(mid_x, ry + 8.0, mid_w, 20.0),
                14.0,
                if is_playing_row { 600 } else { 500 },
                if is_playing_row {
                    accent
                } else {
                    Theme::text_primary()
                },
                TextAlign::Left,
                true,
                false,
            );
            let mut sub_parts: Vec<&str> = Vec::with_capacity(3);
            if !tr.artist_name.is_empty() {
                sub_parts.push(tr.artist_name.as_str());
            }
            if !tr.album_name.is_empty() {
                sub_parts.push(tr.album_name.as_str());
            }
            if let Some(ref rsn) = entry.reason {
                if !rsn.trim().is_empty() {
                    sub_parts.push(rsn.trim());
                }
            }
            let sub_line = sub_parts.join(" · ");
            r.draw_text(
                &sub_line,
                RectF::new(mid_x, ry + 30.0, mid_w, 17.0),
                12.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );

            if !badge_s.is_empty() {
                r.draw_text(
                    &crate::i18n::ui_label(&badge_s),
                    RectF::new(x0 + w - right_w, ry, right_w - 10.0, row_h),
                    12.0,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Right,
                    true,
                    false,
                );
            } else if tr.duration_sec > 0.5 {
                let ds = tr.duration_sec.round() as u64;
                r.draw_text(
                    &format!("{}:{:02}", ds / 60, ds % 60),
                    RectF::new(x0 + w - 58.0, ry, 48.0, row_h),
                    12.0,
                    400,
                    Theme::text_muted(),
                    TextAlign::Right,
                    true,
                    false,
                );
            }

            r.draw_line(
                mid_x,
                row_r.bottom(),
                row_r.right() - 8.0,
                row_r.bottom(),
                Theme::separator(),
                1.0,
            );
            self.hit_regions.push(HitRegion {
                rect: row_r,
                action: UiAction::PlayHistoryTrackList {
                    tab: active_tab,
                    index: idx,
                },
            });
        }

        match active_tab {
            PlayHistoryTab::RecentTracks => self.cached_merged_recent_tracks = entries,
            PlayHistoryTab::TopWeek => self.recent_history_bundle.top_week = entries,
            PlayHistoryTab::TopAllTime => self.recent_history_bundle.top_all_time = entries,
            PlayHistoryTab::RecentContainers => {}
        }

        y + (total as f32) * row_h + 20.0
    }

    pub(in crate::app_ui) fn draw_editorial_shelves_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        shelves: &[EditorialShelf],
        allow_motion: bool,
    ) -> f32 {
        let win_h = r.logical_height();
        let dpi_scale = r.dpi_scale.max(1.0);
        let pre_top = -0.75 * win_h;
        let pre_bot = win_h + 1.5 * win_h;
        let vp_center_y = win_h * 0.5;
        let mut visible_motion_candidates: Vec<(String, u32, f32)> = Vec::new();
        let mut prefetch_motion_candidates: Vec<(String, u32, f32)> = Vec::new();

        if allow_motion {
            self.visible_home_motion_urls.clear();
            self.visible_home_motion_targets.clear();
            self.prefetch_home_motion_targets.clear();
            self.rendered_home_motion_urls.clear();
            self.rendered_home_motion_cards.clear();
            self.drawn_home_motion_seqs.clear();
            self.visited_motion_fade_urls.clear();
        }
        r.draw_text(
            heading,
            RectF::new(x0, y, w, 40.0),
            30.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y += 52.0;

        // Non-blocking Guest Browsing CTA banner for unauthenticated Spotify users
        let sp_guest_cta = self.settings.playback_backend == PlaybackBackend::Spotify
            && matches!(self.route, PageRoute::Home | PageRoute::Browse)
            && !self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
            && !self.spotify_status.logged_in
            && self.settings.spotify_token.trim().is_empty()
            && !spotify_api::has_saved_session();
        if sp_guest_cta {
            let cta_h = 52.0;
            let cta_r = RectF::new(x0, y, w, cta_h);
            let sp_acc = PlaybackBackend::Spotify.accent_color();
            if cta_r.bottom() > 0.0 && cta_r.y < win_h {
                r.fill_rounded_rect(cta_r, 12.0, Theme::bg_elevated());
                r.stroke_rounded_rect(cta_r, 12.0, sp_acc.with_alpha(0.32), 1.0);
                let btn2_w = 122.0;
                let btn1_w = 148.0;
                let btns_total = btn1_w + btn2_w + 26.0;
                let txt_w = (w - btns_total - 20.0).max(120.0);
                r.draw_text(
                    "登录后可同步歌单和推荐，并播放完整歌曲",
                    RectF::new(cta_r.x + 16.0, cta_r.y, txt_w, cta_h),
                    12.6,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                if w >= 520.0 {
                    let b2_r = RectF::new(cta_r.right() - 12.0 - btn2_w, cta_r.y + 11.0, btn2_w, 30.0);
                    let b1_r = RectF::new(b2_r.x - 8.0 - btn1_w, cta_r.y + 11.0, btn1_w, 30.0);
                    self.draw_ipad_pill_btn(
                        r,
                        b1_r,
                        "登录 Spotify",
                        Some(sp_acc),
                        false,
                        Some(UiAction::StartSpotifyLogin),
                    );
                    self.draw_ipad_pill_btn(
                        r,
                        b2_r,
                        "粘贴 sp_dc 或令牌",
                        None,
                        false,
                        Some(UiAction::PasteSpotifyToken),
                    );
                }
            }
            y += cta_h + 18.0;
        }

        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let motion_enabled = allow_motion && self.effective_home_motion_enabled();

        for (s_idx, shelf) in shelves.iter().enumerate() {
            if shelf.items.is_empty() {
                continue;
            }
            if !shelf.title.is_empty() {
                if y + 28.0 >= 0.0 && y <= win_h {
                    let heading_txt = if matches!(
                        shelf.kind,
                        EditorialShelfKind::SquareShelf | EditorialShelfKind::TrackGrid
                    ) {
                        format!("{} ›", shelf.title)
                    } else {
                        shelf.title.clone()
                    };
                    r.draw_text(
                        &heading_txt,
                        RectF::new(x0, y, w, 28.0),
                        20.0,
                        700,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                y += 34.0;
            }

            if self.is_bili_video_mode() {
                let lim = shelf.items.len().min(12);
                let grid_h = page_bili_home::bili_video_grid_height(w, lim, 54.0);
                if y + grid_h < -80.0 || y > win_h + 120.0 {
                    y += grid_h + 12.0;
                    continue;
                }
                let cards: Vec<MediaCardItem> = shelf
                    .items
                    .iter()
                    .take(lim)
                    .map(|it| MediaCardItem {
                        id: it.id.clone(),
                        kind: it.kind.clone(),
                        title: it.title.clone(),
                        subtitle: it.subtitle.clone(),
                        description: String::new(),
                        artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                        badge: (!it.badge.is_empty()).then(|| it.badge.clone()),
                        track_input: None,
                    })
                    .collect();
                y = self.draw_bili_media_card_grid_16x9(r, x0, y, w, &cards) + 12.0;
                continue;
            }

            match shelf.kind {
                EditorialShelfKind::HomeTopPicks => {
                    // Official Apple Music Home Top Picks (`为你精选`): tall 3:4 portrait showcase strip!
                    let gap = 18.0;
                    let cols = if w >= 1220.0 {
                        4usize
                    } else if w >= 720.0 {
                        3usize
                    } else {
                        2usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = (card_w * 1.28).clamp(245.0, 415.0);
                    let target_px = (card_w.max(card_h) * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    let show_n = shelf.items.len().min(cols);
                    if y + card_h < pre_top.min(-420.0) || y > pre_bot.max(win_h + 720.0) {
                        y += card_h + 26.0;
                        continue;
                    }
                    let row_in_prefetch = y + card_h >= pre_top && y <= pre_bot;
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let cx = x0 + (idx as f32) * (card_w + gap);
                        let cy = y;
                        let pick_vid_url = it
                            .motion_tall_video_url
                            .as_deref()
                            .or(it.motion_video_url.as_deref());
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !it.artwork_url.is_empty() {
                            self.request_artwork(r, &it.artwork_url, true);
                        }
                        if motion_enabled {
                            if let Some(u) = pick_vid_url {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_h)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let card_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && card_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("ed_pick", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let pick_mf = if motion_enabled {
                            pick_vid_url.and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (pick_vid_url, &pick_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (pick_vid_url, pick_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, card_r, 16.0);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(card_r, 16.0, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !it.artwork_url.is_empty() {
                                drew = r.draw_rounded_artwork(&it.artwork_url, true, card_r, 16.0, 1.0);
                            }
                            if let Some(ref mf) = pick_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, card_r, 16.0, fade_a) {
                                        drew = true;
                                    } else if !drew && !it.artwork_url.is_empty() {
                                        drew = r.draw_rounded_artwork(&it.artwork_url, true, card_r, 16.0, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(card_r, 16.0, Theme::bg_elevated());
                        }
                        // Smooth optical bottom scrim gradient (zero harsh box edge!)
                        let scrim_y = cy + card_h * 0.48;
                        r.fill_linear_gradient_rect(
                            RectF::new(cx, scrim_y, card_w, card_h * 0.52),
                            16.0,
                            cx,
                            scrim_y,
                            cx,
                            cy + card_h,
                            Color::rgba(8, 8, 12, 0.0),
                            Color::rgba(6, 6, 10, 0.86),
                        );
                        let text_w = (card_w - 32.0).max(60.0);
                        let mut ty = cy + card_h - 24.0;
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx + 16.0, ty, text_w, 18.0),
                                12.6,
                                400,
                                Color::rgba(255, 255, 255, 0.80),
                                TextAlign::Left,
                                true,
                                false,
                            );
                            ty -= 23.0;
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(cx + 16.0, ty, text_w, 22.0),
                            16.2,
                            700,
                            Color::rgb(255, 255, 255),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.badge.is_empty() {
                            r.draw_text(
                                &crate::i18n::ui_label(&it.badge),
                                RectF::new(cx + 16.0, ty - 18.0, text_w, 16.0),
                                11.0,
                                600,
                                Color::rgba(255, 255, 255, 0.72),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(
                            card_r,
                            16.0,
                            Theme::ink(0.10 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle = RectF::new(card_r.right() - 48.0, card_r.y + 14.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.play_kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                    motion_video_url: it
                                        .motion_video_url
                                        .clone()
                                        .or_else(|| it.motion_tall_video_url.clone()),
                                    card_rect: card_r,
                                    card_radius: 16.0,
                                }
                            };
                            self.hit_regions.push(HitRegion { rect: card_r, action: act });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    // Horizontal lookahead prefetch for additional Top Picks items in the shelf
                    if motion_enabled && row_in_prefetch {
                        let base_dist = ((y + card_h * 0.5) - vp_center_y).abs();
                        for (extra_i, it) in shelf.items.iter().skip(show_n).take(6).enumerate() {
                            if let Some(u) = it
                                .motion_tall_video_url
                                .as_deref()
                                .or(it.motion_video_url.as_deref())
                            {
                                prefetch_motion_candidates.push((
                                    u.to_string(),
                                    target_px,
                                    base_dist + ((extra_i + 1) as f32) * 140.0,
                                ));
                            }
                        }
                    }
                    y += card_h + 26.0;
                }
                EditorialShelfKind::NewFeatureHero => {
                    // Official Apple Music Browse/New (`新发现`) top featured strip:
                    // Eyebrow + Bold Title + Artist ABOVE wide 16:10 rounded artwork, strictly static!
                    let gap = 20.0;
                    let cols = if w >= 1480.0 {
                        3usize
                    } else if w >= 660.0 {
                        2usize
                    } else {
                        1usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let header_h = 62.0;
                    let art_h = (card_w * 0.56).clamp(165.0, 290.0);
                    let card_h = header_h + art_h;
                    let show_n = shelf.items.len().min(cols * 2);
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 18.0);
                    if y + shelf_h < -420.0 || y > win_h + 720.0 {
                        y += shelf_h + 14.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 18.0);
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !it.artwork_url.is_empty() {
                            self.request_artwork(r, &it.artwork_url, true);
                        }
                        if cy + card_h < 0.0 || cy > win_h {
                            continue;
                        }
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let art_r = RectF::new(cx, cy + header_h, card_w, art_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("ed_newhero", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        // Header metadata ABOVE artwork (matching official Screenshot 4)
                        let eyebrow = if !it.badge.is_empty() {
                            it.badge.as_str()
                        } else if it.kind == "playlist" {
                            "更新歌单"
                        } else {
                            "新发行"
                        };
                        r.draw_text(
                            &crate::i18n::ui_label(eyebrow),
                            RectF::new(cx, cy, card_w, 15.0),
                            10.8,
                            700,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, cy + 16.0, card_w, 22.0),
                            17.0,
                            700,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx, cy + 39.0, card_w, 18.0),
                                14.0,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, 12.0);
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, 12.0, Theme::bg_elevated().with_alpha(0.28));
                        } else {
                            let drew = !it.artwork_url.is_empty()
                                && r.draw_rounded_artwork(&it.artwork_url, true, art_r, 12.0, 1.0);
                            if !drew {
                                r.fill_rounded_rect(art_r, 12.0, Theme::bg_elevated());
                            }
                        }
                        r.stroke_rounded_rect_inset(
                            art_r,
                            12.0,
                            Theme::ink(0.09 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle = RectF::new(art_r.right() - 46.0, art_r.bottom() - 46.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.play_kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                    motion_video_url: it.motion_video_url.clone(),
                                    card_rect: art_r,
                                    card_radius: 12.0,
                                }
                            };
                            self.hit_regions.push(HitRegion { rect: full_r, action: act });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 18.0) + 14.0;
                }
                EditorialShelfKind::HeroFlowcase => {
                    let gap = 18.0;
                    let cols = if w >= 1180.0 {
                        3usize
                    } else if w >= 680.0 {
                        2usize
                    } else {
                        1usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = (card_w * 0.62).clamp(180.0, 290.0);
                    let target_px = (card_w.max(card_h) * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    let show_n = shelf.items.len().min(6);
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 16.0);
                    if y + shelf_h < pre_top.min(-420.0) || y > pre_bot.max(win_h + 720.0) {
                        y += shelf_h + 12.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 16.0);
                        if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !it.artwork_url.is_empty() {
                            self.request_artwork(r, &it.artwork_url, true);
                        }
                        if motion_enabled {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_h)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let card_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && card_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("ed_hero", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let hero_mf = if motion_enabled {
                            it.motion_video_url
                                .as_deref()
                                .and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (it.motion_video_url.as_deref(), &hero_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (it.motion_video_url.as_deref(), hero_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, card_r, 14.0);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(card_r, 14.0, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !it.artwork_url.is_empty() {
                                drew = r.draw_rounded_artwork(&it.artwork_url, true, card_r, 14.0, 1.0);
                            }
                            if let Some(ref mf) = hero_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, card_r, 14.0, fade_a) {
                                        drew = true;
                                    } else if !drew && !it.artwork_url.is_empty() {
                                        drew = r.draw_rounded_artwork(&it.artwork_url, true, card_r, 14.0, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(card_r, 14.0, Theme::bg_elevated());
                        }
                        let scrim_y = cy + card_h * 0.44;
                        r.fill_linear_gradient_rect(
                            RectF::new(cx, scrim_y, card_w, card_h * 0.56),
                            14.0,
                            cx,
                            scrim_y,
                            cx,
                            cy + card_h,
                            Color::rgba(8, 8, 12, 0.0),
                            Color::rgba(6, 6, 10, 0.84),
                        );
                        if !it.badge.is_empty() {
                            r.draw_text(
                                &crate::i18n::ui_label(&it.badge),
                                RectF::new(cx + 16.0, cy + card_h - 68.0, card_w - 32.0, 16.0),
                                10.8,
                                700,
                                Color::rgba(255, 255, 255, 0.82),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(cx + 16.0, cy + card_h - 49.0, card_w - 72.0, 24.0),
                            17.0,
                            700,
                            Color::rgb(255, 255, 255),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx + 16.0, cy + card_h - 24.0, card_w - 72.0, 18.0),
                                12.6,
                                400,
                                Color::rgba(255, 255, 255, 0.80),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(
                            card_r,
                            14.0,
                            Theme::ink(0.10 + 0.16 * hov_t),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let play_circle = RectF::new(card_r.right() - 48.0, card_r.bottom() - 48.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(
                                r,
                                play_circle,
                                SfIcon::Play,
                                9.0,
                                hov_t,
                            );
                            let is_direct = matches!(
                                it.play_kind.as_str(),
                                "songs"
                                    | "stations"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            let act = if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                    motion_video_url: it
                                        .motion_video_url
                                        .clone()
                                        .or_else(|| it.motion_tall_video_url.clone()),
                                    card_rect: card_r,
                                    card_radius: 14.0,
                                }
                            };
                            self.hit_regions.push(HitRegion { rect: card_r, action: act });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 16.0);
                    if motion_enabled && y + shelf_h >= pre_top && y <= pre_bot {
                        let base_dist = ((y + shelf_h * 0.5) - vp_center_y).abs();
                        for (extra_i, it) in shelf.items.iter().skip(show_n).take(6).enumerate() {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                prefetch_motion_candidates.push((
                                    u.to_string(),
                                    target_px,
                                    base_dist + ((extra_i + 1) as f32) * 140.0,
                                ));
                            }
                        }
                    }
                    y += shelf_h + 12.0;
                }
                EditorialShelfKind::TrackGrid => {
                    let gap = 14.0;
                    let cols = ((w + gap) / 320.0).floor().clamp(1.0, 3.0) as usize;
                    let col_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let row_h = 58.0;
                    let show_n = shelf.items.len().min(cols * 4);
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (row_h + 4.0);
                    if y + shelf_h < -300.0 || y > win_h + 480.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (col_w + gap);
                        let cy = y + (row as f32) * (row_h + 4.0);
                        if cy + row_h >= -300.0 && cy <= win_h + 480.0 && !it.artwork_url.is_empty() {
                            self.request_artwork(r, &it.artwork_url, false);
                        }
                        if cy + row_h < 0.0 || cy > win_h {
                            continue;
                        }
                        let row_r = RectF::new(cx, cy, col_w, row_h);
                        let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("ed_tr", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                row_r,
                                9.0,
                                Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t),
                            );
                        }
                        let art_r = RectF::new(cx + 6.0, cy + 5.0, 48.0, 48.0);
                        let drew = !it.artwork_url.is_empty()
                            && r.draw_rounded_artwork(&it.artwork_url, false, art_r, 6.0, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, 6.0, Theme::bg_elevated());
                            r.draw_icon(SfIcon::MusicNote, art_r.inset(14.0, 14.0), Theme::text_muted());
                        }
                        if hov_t > 0.005 {
                            r.fill_rounded_rect(art_r, 6.0, Color::rgba(0, 0, 0, 0.44 * hov_t));
                            r.draw_icon(
                                SfIcon::Play,
                                art_r.inset(13.0, 13.0),
                                Color::rgba(255, 255, 255, hov_t),
                            );
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(art_r.right() + 12.0, cy + 9.0, (col_w - 74.0).max(40.0), 20.0),
                            13.8,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.subtitle,
                            RectF::new(art_r.right() + 12.0, cy + 31.0, (col_w - 74.0).max(40.0), 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_line(
                            art_r.right() + 12.0,
                            row_r.bottom(),
                            row_r.right() - 8.0,
                            row_r.bottom(),
                            Theme::separator(),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            let tr_action = if matches!(
                                it.play_kind.as_str(),
                                "ne-song" | "qq-song" | "kg-song" | "local-song" | "bili-song" | "sp-song" | "sp-track"
                            ) {
                                UiAction::PlaySingleTrack(AgentTrackInput {
                                    id: it.id.clone(),
                                    catalog_id: None,
                                    kind: Some(it.play_kind.clone()),
                                    name: it.title.clone(),
                                    artist_name: it.subtitle.clone(),
                                    album_name: String::new(),
                                    duration_sec: 0.0,
                                    artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                    audio_traits: Vec::new(),
                                })
                            } else {
                                UiAction::PlayContainer {
                                    kind: if it.play_kind.is_empty() {
                                        "songs".to_string()
                                    } else {
                                        it.play_kind.clone()
                                    },
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            };
                            self.hit_regions.push(HitRegion {
                                rect: row_r,
                                action: tr_action,
                            });
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (row_h + 4.0) + 22.0;
                }
                EditorialShelfKind::SquareShelf | EditorialShelfKind::RadioStationRow => {
                    let gap = 18.0;
                    let cols = ((w + gap) / 188.0).floor().clamp(2.0, 6.0) as usize;
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = card_w + 48.0;
                    let target_px = (card_w * dpi_scale).round().clamp(128.0, 1024.0) as u32;
                    // On rich multi-shelf pages (Home/New), display crisp 1-row editorial strips matching official Apple Music!
                    let max_rows = if shelves.len() >= 4 { 1 } else { 2 };
                    let show_n = shelf.items.len().min(cols * max_rows);
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    if y + shelf_h < pre_top.min(-360.0) || y > pre_bot.max(win_h + 560.0) {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 14.0);
                        if cy + card_h >= -360.0 && cy <= win_h + 560.0 && !it.artwork_url.is_empty() {
                            self.request_artwork(r, &it.artwork_url, false);
                        }
                        if motion_enabled {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                let dist = ((cy + card_h * 0.5) - vp_center_y).abs();
                                if cy + card_h > 0.0 && cy < win_h {
                                    visible_motion_candidates.push((u.to_string(), target_px, dist));
                                    if !self.rendered_home_motion_urls.iter().any(|x| x == u) {
                                        self.rendered_home_motion_urls.push(u.to_string());
                                    }
                                    self.rendered_home_motion_cards
                                        .push((u.to_string(), RectF::new(cx, cy, card_w, card_w)));
                                } else if cy + card_h >= pre_top && cy <= pre_bot {
                                    prefetch_motion_candidates.push((u.to_string(), target_px, dist));
                                }
                            }
                        }
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        let art_r = RectF::new(cx, cy, card_w, card_w);
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("ed_sq", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                full_r.inset(-6.0, -6.0),
                                14.0,
                                Theme::ink(0.052 * hov_t),
                            );
                        }
                        let is_artist =
                            is_artist_media_kind(&it.play_kind) || is_artist_media_kind(&it.kind);
                        let art_rad = if is_artist { card_w * 0.5 } else { 12.0 };
                        let sq_mf = if motion_enabled {
                            it.motion_video_url
                                .as_deref()
                                .and_then(|u| self.motion_art.latest_frame_for_url(u))
                        } else {
                            None
                        };
                        if let (Some(u), Some(ref mf)) = (it.motion_video_url.as_deref(), &sq_mf) {
                            self.drawn_home_motion_seqs.insert(u.to_string(), mf.frame_seq);
                        }
                        let fade_a = match (it.motion_video_url.as_deref(), sq_mf.as_ref()) {
                            (Some(u), Some(_)) => self.advance_motion_crossfade(u),
                            _ => 0.0,
                        };
                        let hide_for_return =
                            self.track_cover_return_card_slot(&it.id, art_r, art_rad);
                        let mut drew = false;
                        if hide_for_return {
                            r.fill_rounded_rect(art_r, art_rad, Theme::bg_elevated().with_alpha(0.28));
                            drew = true;
                        } else {
                            if fade_a < 0.995 && !it.artwork_url.is_empty() {
                                drew = r.draw_rounded_artwork(&it.artwork_url, false, art_r, art_rad, 1.0);
                            }
                            if let Some(ref mf) = sq_mf {
                                if fade_a > 0.005 {
                                    if r.draw_motion_artwork(mf, art_r, art_rad, fade_a) {
                                        drew = true;
                                    } else if !drew && !it.artwork_url.is_empty() {
                                        drew = r.draw_rounded_artwork(&it.artwork_url, false, art_r, art_rad, 1.0);
                                    }
                                }
                            }
                        }
                        if !drew {
                            r.fill_rounded_rect(art_r, art_rad, Theme::bg_elevated());
                            r.draw_icon(
                                if is_artist {
                                    SfIcon::PersonSquare
                                } else if it.kind == "station" || it.kind == "bili-channel" {
                                    SfIcon::Radio
                                } else {
                                    SfIcon::Albums
                                },
                                art_r.inset(card_w * 0.34, card_w * 0.34),
                                Theme::text_muted(),
                            );
                        }
                        if it.badge == "LIVE" {
                            let badge_r = RectF::new(cx + 8.0, cy + 8.0, 44.0, 19.0);
                            r.fill_rounded_rect(badge_r, 9.5, Theme::accent());
                            r.draw_text(
                                "LIVE",
                                badge_r,
                                9.5,
                                700,
                                Color::rgb(255, 255, 255),
                                TextAlign::Center,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(
                            art_r,
                            art_rad,
                            Theme::ink(0.08 + 0.16 * hov_t),
                            1.0,
                        );
                        let play_circle = RectF::new(art_r.right() - 40.0, art_r.bottom() - 40.0, 32.0, 32.0);
                        self.draw_card_hover_action_circle(
                            r,
                            play_circle,
                            SfIcon::Play,
                            8.0,
                            hov_t,
                        );
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, art_r.bottom() + 8.0, card_w, 19.0),
                            13.5,
                            500,
                            Theme::text_primary(),
                            if is_artist {
                                TextAlign::Center
                            } else {
                                TextAlign::Left
                            },
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.subtitle,
                            RectF::new(cx, art_r.bottom() + 27.0, card_w, 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            if is_artist {
                                TextAlign::Center
                            } else {
                                TextAlign::Left
                            },
                            true,
                            false,
                        );
                        if !it.id.is_empty() {
                            let is_direct = matches!(
                                it.play_kind.as_str(),
                                "stations"
                                    | "songs"
                                    | "ne-song"
                                    | "ne-station"
                                    | "qq-song"
                                    | "qq-radio"
                                    | "kg-song"
                                    | "kg-fm"
                                    | "local-song"
                                    | "bili-song"
                                    | "bili-radio"
                                    | "sp-song"
                                    | "sp-track"
                                    | "sp-radio"
                            );
                            if is_direct {
                                let act = if matches!(
                                    it.play_kind.as_str(),
                                    "ne-song" | "qq-song" | "kg-song" | "local-song" | "bili-song" | "sp-song" | "sp-track"
                                ) {
                                    UiAction::PlaySingleTrack(AgentTrackInput {
                                        id: it.id.clone(),
                                        catalog_id: None,
                                        kind: Some(it.play_kind.clone()),
                                        name: it.title.clone(),
                                        artist_name: it.subtitle.clone(),
                                        album_name: String::new(),
                                        duration_sec: 0.0,
                                        artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                        audio_traits: Vec::new(),
                                    })
                                } else {
                                    UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    }
                                };
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: act,
                                });
                            } else {
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: UiAction::OpenContainerFromCard {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        title_hint: it.title.clone(),
                                        artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                        motion_video_url: it.motion_video_url.clone(),
                                        card_rect: art_r,
                                        card_radius: art_rad,
                                    },
                                });
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    // Horizontal lookahead prefetch for additional items along the shelf
                    if motion_enabled && y + shelf_h >= pre_top && y <= pre_bot {
                        let base_dist = ((y + shelf_h * 0.5) - vp_center_y).abs();
                        for (extra_i, it) in shelf.items.iter().skip(show_n).take(6).enumerate() {
                            if let Some(u) = it.motion_video_url.as_deref() {
                                prefetch_motion_candidates.push((
                                    u.to_string(),
                                    target_px,
                                    base_dist + ((extra_i + 1) as f32) * 140.0,
                                ));
                            }
                        }
                    }
                    y += shelf_h + 22.0;
                }
            }
        }

        if allow_motion {
            // Prioritize viewport-centered motion cards up to effective Home motion slot cap
            // (MAX_VIEWPORT_SLOTS = 20 normally, or dynamically capped by Adaptive Performance Policy);
            // overflow visible cards and offscreen [-0.75*win_h, +1.5*win_h] / horizontal-ahead
            // cards feed the scroll-active prefetch window cleanly!
            let home_slot_cap = self.effective_home_motion_slot_cap();
            visible_motion_candidates.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (u, target_px, dist) in visible_motion_candidates {
                if let Some(existing) = self
                    .visible_home_motion_targets
                    .iter_mut()
                    .find(|(eu, _)| eu == &u)
                {
                    existing.1 = existing.1.max(target_px);
                    continue;
                }
                if self.visible_home_motion_targets.len() < home_slot_cap {
                    self.visible_home_motion_urls.push(u.clone());
                    self.visible_home_motion_targets.push((u, target_px));
                } else {
                    prefetch_motion_candidates.push((u, target_px, dist));
                }
            }

            prefetch_motion_candidates.sort_by(|a, b| a.2.total_cmp(&b.2));
            for (u, target_px, _) in prefetch_motion_candidates {
                if self.visible_home_motion_urls.iter().any(|vu| vu == &u) {
                    continue;
                }
                if let Some(existing) = self
                    .prefetch_home_motion_targets
                    .iter_mut()
                    .find(|(eu, _)| eu == &u)
                {
                    existing.1 = existing.1.max(target_px);
                    continue;
                }
                if self.prefetch_home_motion_targets.len() >= 32 {
                    break;
                }
                self.prefetch_home_motion_targets.push((u, target_px));
            }

            let visited = &self.visited_motion_fade_urls;
            self.motion_fade_alphas.retain(|k, _| visited.contains(k));
        }
        y
    }

    /// Classifies an Apple Music Discover shelf into a category filter slot:
    /// `1` = Year-End / Replay (`2026 年终`),
    /// `2` = Christmas / Holiday / New Year (`圣诞特辑`),
    /// `3` = Charts / Top 100 (`热门榜单`),
    /// `4` = New Releases / Editorial / Radio (`最新发行`).
    pub(in crate::app_ui) fn classify_am_discover_shelf(shelf: &EditorialShelf) -> u8 {
        let t = shelf.title.as_str();
        let low = t.to_ascii_lowercase();
        if t.contains("圣诞")
            || t.contains("节日")
            || t.contains("新年")
            || t.contains("假日")
            || low.contains("christmas")
            || low.contains("holiday")
            || low.contains("nye")
        {
            return 2;
        }
        if t.contains("2026")
            || t.contains("年度")
            || t.contains("Replay")
            || t.contains("回忆")
            || low.contains("replay")
            || low.contains("best of")
            || low.contains("top songs of")
        {
            return 1;
        }
        if t.contains("热门 100")
            || t.contains("排行榜")
            || t.contains("城市排行")
            || t.contains("正在流行")
            || low.contains("top 100")
            || low.contains("chart")
        {
            return 3;
        }
        4
    }

    pub(in crate::app_ui) fn draw_am_discover_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        shelves: &[EditorialShelf],
    ) -> f32 {
        let win_h = r.logical_height();
        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let is_light = Theme::is_light();

        // Determine which seasonal categories actually have items so we never show dead tabs.
        let has_year_end = shelves
            .iter()
            .any(|s| Self::classify_am_discover_shelf(s) == 1 && !s.items.is_empty());
        let has_holiday = shelves
            .iter()
            .any(|s| Self::classify_am_discover_shelf(s) == 2 && !s.items.is_empty());
        let has_charts = shelves
            .iter()
            .any(|s| Self::classify_am_discover_shelf(s) == 3 && !s.items.is_empty());
        let active_filter = self.browse_category_filter.min(4);
        let effective_filter = match active_filter {
            1 if !has_year_end => 0,
            2 if !has_holiday => 0,
            3 if !has_charts => 0,
            other => other,
        };

        // 1. Header + seasonal eyebrow badge
        let hdr_w = r.measure_single_line_text_width(heading, 30.0, 700);
        r.draw_text(
            heading,
            RectF::new(x0, y, w, 40.0),
            30.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if has_year_end || has_holiday {
            let badge_txt = "2026 年终企划";
            let bw = r.measure_single_line_text_width(badge_txt, 11.2, 600) + 18.0;
            let bx = x0 + hdr_w + 14.0;
            if bx + bw <= x0 + w {
                let badge_r = RectF::new(bx, y + 9.0, bw, 22.0);
                r.fill_rounded_rect(badge_r, 11.0, Theme::accent().with_alpha(if is_light { 0.12 } else { 0.20 }));
                r.stroke_rounded_rect_inset(badge_r, 11.0, Theme::accent().with_alpha(0.32), 0.8);
                r.draw_text(
                    badge_txt,
                    badge_r,
                    11.2,
                    600,
                    Theme::accent(),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
        }
        y += 48.0;

        // 2. Category filter pill strip
        let mut tabs: Vec<(u8, &str)> = vec![(0, "全部精选")];
        if has_year_end {
            tabs.push((1, "2026 年终"));
        }
        if has_holiday {
            tabs.push((2, "圣诞特辑"));
        }
        if has_charts {
            tabs.push((3, "热门榜单"));
        }
        tabs.push((4, "最新发行"));
        let mut px = x0;
        let pill_h = 30.0f32;
        for (fid, label) in tabs {
            let pw = (r.measure_single_line_text_width(label, 12.6, 600) + 28.0).max(68.0);
            if px + pw > x0 + w && px > x0 {
                break;
            }
            let pr = RectF::new(px, y, pw, pill_h);
            let is_active = effective_filter == fid;
            let is_hov = allow_hov && !is_active && pr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("disc_tab", label), is_hov);
            if pr.bottom() > 0.0 && pr.y < win_h {
                let bg = if is_active {
                    Theme::accent()
                } else {
                    Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t)
                };
                let fg = if is_active {
                    Color::rgb(255, 255, 255)
                } else {
                    Theme::text_primary().with_alpha(if is_hov { 0.96 } else { 0.84 })
                };
                r.fill_rounded_rect(pr, 15.0, bg);
                if !is_active {
                    r.stroke_rounded_rect_inset(
                        pr,
                        15.0,
                        Theme::ink(if is_light { 0.07 + 0.06 * hov_t } else { 0.09 + 0.07 * hov_t }),
                        0.75,
                    );
                }
                r.draw_text(
                    label,
                    pr,
                    12.6,
                    if is_active { 600 } else { 500 },
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: pr,
                    action: UiAction::SetBrowseCategoryFilter(fid),
                });
            }
            px += pw + 8.0;
        }
        y += pill_h + 22.0;

        // 3. Seasonal Spotlight Deck (Replay 2026 / Best of 2026 / Christmas Special)
        let replay_item = shelves
            .iter()
            .find(|s| s.title.contains("Replay") || s.title.contains("年度音乐回忆"))
            .and_then(|s| s.items.first());
        let year_end_item = shelves
            .iter()
            .find(|s| Self::classify_am_discover_shelf(s) == 1 && !s.title.contains("Replay"))
            .and_then(|s| s.items.first());
        let holiday_item = shelves
            .iter()
            .find(|s| Self::classify_am_discover_shelf(s) == 2)
            .and_then(|s| s.items.first());

        struct SpotlightCard {
            eyebrow: &'static str,
            title: String,
            subtitle: String,
            artwork_url: String,
            tint: Color,
            action: UiAction,
            hover_seed: u64,
        }

        let sf = if self.settings.storefront.trim().is_empty() {
            "cn".to_string()
        } else {
            self.settings.storefront.trim().to_ascii_lowercase()
        };
        let mut spotlights: Vec<SpotlightCard> = Vec::new();
        if effective_filter == 0 || effective_filter == 1 {
            let replay_art = replay_item
                .map(|i| i.artwork_url.clone())
                .or_else(|| year_end_item.map(|i| i.artwork_url.clone()))
                .unwrap_or_default();
            let replay_action = if let Some(ri) = replay_item {
                UiAction::OpenContainerFromCard {
                    kind: ri.play_kind.clone(),
                    id: ri.id.clone(),
                    title_hint: ri.title.clone(),
                    artwork_url: (!ri.artwork_url.is_empty()).then(|| ri.artwork_url.clone()),
                    motion_video_url: None,
                    card_rect: RectF::default(),
                    card_radius: 16.0,
                }
            } else {
                UiAction::OpenUrl(format!("https://replay.music.apple.com/{sf}"))
            };
            spotlights.push(SpotlightCard {
                eyebrow: "REPLAY 2026",
                title: "年度音乐回忆".to_string(),
                subtitle: if replay_item.is_some() {
                    "打开 Replay 2026 歌单".to_string()
                } else {
                    "前往官网查看听歌报告".to_string()
                },
                artwork_url: replay_art,
                tint: Color::rgb(214, 42, 68),
                action: replay_action,
                hover_seed: fnv1a_hover_key("disc_spot", "replay"),
            });
        }
        if (effective_filter == 0 || effective_filter == 1) && year_end_item.is_some() {
            let yi = year_end_item.unwrap();
            spotlights.push(SpotlightCard {
                eyebrow: "2026 年度精选",
                title: "年度最热与推荐".to_string(),
                subtitle: if !yi.title.is_empty() {
                    yi.title.clone()
                } else {
                    "浏览 2026 年度榜单".to_string()
                },
                artwork_url: yi.artwork_url.clone(),
                tint: Color::rgb(132, 60, 212),
                action: if effective_filter == 0 {
                    UiAction::SetBrowseCategoryFilter(1)
                } else {
                    UiAction::OpenContainerFromCard {
                        kind: yi.play_kind.clone(),
                        id: yi.id.clone(),
                        title_hint: yi.title.clone(),
                        artwork_url: (!yi.artwork_url.is_empty()).then(|| yi.artwork_url.clone()),
                        motion_video_url: None,
                        card_rect: RectF::default(),
                        card_radius: 16.0,
                    }
                },
                hover_seed: fnv1a_hover_key("disc_spot", "yearend"),
            });
        }
        if (effective_filter == 0 || effective_filter == 2) && holiday_item.is_some() {
            let hi = holiday_item.unwrap();
            spotlights.push(SpotlightCard {
                eyebrow: "圣诞与新年特辑",
                title: "圣诞与新年精选".to_string(),
                subtitle: if !hi.title.is_empty() {
                    hi.title.clone()
                } else {
                    "圣诞必备与新年混音".to_string()
                },
                artwork_url: hi.artwork_url.clone(),
                tint: Color::rgb(26, 128, 92),
                action: if effective_filter == 0 {
                    UiAction::SetBrowseCategoryFilter(2)
                } else {
                    UiAction::OpenContainerFromCard {
                        kind: hi.play_kind.clone(),
                        id: hi.id.clone(),
                        title_hint: hi.title.clone(),
                        artwork_url: (!hi.artwork_url.is_empty()).then(|| hi.artwork_url.clone()),
                        motion_video_url: None,
                        card_rect: RectF::default(),
                        card_radius: 16.0,
                    }
                },
                hover_seed: fnv1a_hover_key("disc_spot", "holiday"),
            });
        }

        if !spotlights.is_empty() {
            let gap = 16.0;
            let cols = if spotlights.len() == 1 {
                1usize
            } else if w >= 920.0 {
                spotlights.len().min(3)
            } else if w >= 560.0 {
                2usize
            } else {
                1usize
            };
            let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
            let card_h = if cols == 1 { 154.0 } else { 148.0 };
            let art_frac = if cols >= 3 { 0.76 } else { 0.86 };
            let title_sz = if cols >= 3 { 17.5 } else { 20.0 };
            for (i, sp) in spotlights.into_iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let cx = x0 + (col as f32) * (card_w + gap);
                let cy = y + (row as f32) * (card_h + 14.0);
                let cr = RectF::new(cx, cy, card_w, card_h);
                if cr.bottom() >= -280.0 && cr.y <= win_h + 420.0 && !sp.artwork_url.is_empty() {
                    let is_vis = cr.bottom() >= 0.0 && cr.y <= win_h;
                    self.request_artwork_sized_ex(r, &sp.artwork_url, true, 720, is_vis);
                }
                if cr.bottom() >= 0.0 && cr.y <= win_h {
                    let is_hov = allow_hov && cr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let hov_t = self.eval_hover_alpha(sp.hover_seed, is_hov);
                    r.fill_linear_gradient_rect(
                        cr,
                        16.0,
                        cr.x,
                        cr.y,
                        cr.right(),
                        cr.bottom(),
                        sp.tint.lerp(Color::rgb(18, 18, 24), 0.35),
                        sp.tint.lerp(Color::rgb(10, 10, 16), 0.62),
                    );
                    let art_dim = (card_h * art_frac).clamp(80.0, 132.0);
                    if !sp.artwork_url.is_empty() {
                        let art_r = RectF::new(
                            cr.right() - art_dim - 14.0,
                            cr.center_y() - art_dim * 0.5,
                            art_dim,
                            art_dim,
                        );
                        let drew = r.draw_rounded_artwork(&sp.artwork_url, true, art_r, 12.0, 1.0)
                            || r.draw_rounded_artwork(&sp.artwork_url, false, art_r, 12.0, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, 12.0, Color::rgba(255, 255, 255, 0.14));
                        }
                        r.stroke_rounded_rect_inset(art_r, 12.0, Color::rgba(255, 255, 255, 0.24), 0.8);
                    }
                    let txt_w = (card_w - art_dim - 44.0).max(96.0);
                    r.draw_text(
                        sp.eyebrow,
                        RectF::new(cr.x + 18.0, cr.y + 24.0, txt_w, 16.0),
                        10.8,
                        700,
                        Color::rgba(255, 255, 255, 0.82),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_text(
                        &sp.title,
                        RectF::new(cr.x + 18.0, cr.y + 48.0, txt_w, 28.0),
                        title_sz,
                        700,
                        Color::rgb(255, 255, 255),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_text(
                        &sp.subtitle,
                        RectF::new(cr.x + 18.0, cr.y + 82.0, txt_w, 38.0),
                        12.4,
                        400,
                        Color::rgba(255, 255, 255, 0.82),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.stroke_rounded_rect_inset(
                        cr,
                        16.0,
                        Color::rgba(255, 255, 255, 0.16 + 0.18 * hov_t),
                        1.0,
                    );
                    let act = match sp.action {
                        UiAction::OpenContainerFromCard {
                            kind,
                            id,
                            title_hint,
                            artwork_url,
                            motion_video_url,
                            ..
                        } => UiAction::OpenContainerFromCard {
                            kind,
                            id,
                            title_hint,
                            artwork_url,
                            motion_video_url,
                            card_rect: cr,
                            card_radius: 16.0,
                        },
                        other => other,
                    };
                    self.hit_regions.push(HitRegion {
                        rect: cr,
                        action: act,
                    });
                }
            }
            let total_spot_rows = match effective_filter {
                0 => (1 + usize::from(year_end_item.is_some()) + usize::from(holiday_item.is_some()) + cols - 1) / cols,
                1 => (1 + usize::from(year_end_item.is_some()) + cols - 1) / cols,
                _ => 1,
            };
            y += (total_spot_rows as f32) * (card_h + 14.0) + 14.0;
        }

        // 4. High-res filtered shelves
        for (s_idx, shelf) in shelves.iter().enumerate() {
            if shelf.items.is_empty() {
                continue;
            }
            if effective_filter != 0 && Self::classify_am_discover_shelf(shelf) != effective_filter {
                continue;
            }
            let shelf_key = format!("disc_shelf:{}:{}", s_idx, shelf.title);
            let is_expanded = self.expanded_shelf_ids.contains(&shelf_key);

            if !shelf.title.is_empty() {
                if y + 28.0 >= 0.0 && y <= win_h {
                    let heading_txt = if matches!(
                        shelf.kind,
                        EditorialShelfKind::SquareShelf | EditorialShelfKind::TrackGrid
                    ) {
                        format!("{} ›", shelf.title)
                    } else {
                        shelf.title.clone()
                    };
                    r.draw_text(
                        &heading_txt,
                        RectF::new(x0, y, (w - 92.0).max(120.0), 28.0),
                        20.0,
                        700,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    if matches!(
                        shelf.kind,
                        EditorialShelfKind::SquareShelf
                            | EditorialShelfKind::RadioStationRow
                            | EditorialShelfKind::TrackGrid
                    ) && shelf.items.len() > 6
                    {
                        let exp_lbl = if is_expanded { "收起" } else { "展开全部 ›" };
                        let ew = r.measure_single_line_text_width(exp_lbl, 12.2, 600) + 16.0;
                        let er = RectF::new(x0 + w - ew, y + 3.0, ew, 22.0);
                        let ehov = allow_hov && er.contains(self.mouse_pos.0, self.mouse_pos.1);
                        r.draw_text(
                            exp_lbl,
                            er,
                            12.2,
                            600,
                            if ehov {
                                Theme::accent()
                            } else {
                                Theme::text_secondary()
                            },
                            TextAlign::Right,
                            true,
                            false,
                        );
                        self.hit_regions.push(HitRegion {
                            rect: er,
                            action: UiAction::ToggleHomeShelfExpand(shelf_key.clone()),
                        });
                    }
                }
                y += 34.0;
            }

            match shelf.kind {
                EditorialShelfKind::NewFeatureHero | EditorialShelfKind::HeroFlowcase => {
                    let gap = 20.0;
                    let cols = if w >= 1480.0 {
                        3usize
                    } else if w >= 660.0 {
                        2usize
                    } else {
                        1usize
                    };
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let header_h = 60.0;
                    let art_h = (card_w * 0.5625).clamp(165.0, 300.0);
                    let card_h = header_h + art_h;
                    let show_n = shelf.items.len().min(cols * 2);
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 18.0);
                    if y + shelf_h < -420.0 || y > win_h + 720.0 {
                        y += shelf_h + 18.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 18.0);
                        if cy + card_h < 0.0 || cy > win_h {
                            if cy + card_h >= -420.0 && cy <= win_h + 720.0 && !it.artwork_url.is_empty() {
                                self.request_artwork_sized_ex(r, &it.artwork_url, false, 384, false);
                            }
                            continue;
                        }
                        if !it.artwork_url.is_empty() {
                            self.request_artwork_sized_ex(r, &it.artwork_url, true, 720, true);
                        }
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let art_r = RectF::new(cx, cy + header_h, card_w, art_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("disc_hero", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        let eyebrow = if !it.badge.is_empty() {
                            it.badge.as_str()
                        } else if it.kind == "playlist" {
                            "更新歌单"
                        } else {
                            "新发行"
                        };
                        r.draw_text(
                            eyebrow,
                            RectF::new(cx, cy, card_w, 15.0),
                            10.8,
                            700,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, cy + 16.0, card_w, 22.0),
                            17.0,
                            700,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !it.subtitle.is_empty() {
                            r.draw_text(
                                &it.subtitle,
                                RectF::new(cx, cy + 38.0, card_w, 18.0),
                                13.0,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        let drew = !it.artwork_url.is_empty()
                            && (r.draw_rounded_artwork(&it.artwork_url, true, art_r, 14.0, 1.0)
                                || r.draw_rounded_artwork(&it.artwork_url, false, art_r, 14.0, 1.0));
                        if !drew {
                            r.fill_rounded_rect(art_r, 14.0, Theme::bg_elevated());
                        }
                        r.stroke_rounded_rect_inset(art_r, 14.0, Theme::ink(0.08 + 0.16 * hov_t), 1.0);
                        if !it.id.is_empty() {
                            let play_circle = RectF::new(art_r.right() - 46.0, art_r.bottom() - 46.0, 34.0, 34.0);
                            self.draw_card_hover_action_circle(r, play_circle, SfIcon::Play, 9.0, hov_t);
                            let is_direct = matches!(it.play_kind.as_str(), "songs" | "stations");
                            let act = if is_direct {
                                UiAction::PlayContainer {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    shuffle: false,
                                }
                            } else {
                                UiAction::OpenContainerFromCard {
                                    kind: it.play_kind.clone(),
                                    id: it.id.clone(),
                                    title_hint: it.title.clone(),
                                    artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                    motion_video_url: None,
                                    card_rect: art_r,
                                    card_radius: 14.0,
                                }
                            };
                            self.hit_regions.push(HitRegion { rect: full_r, action: act });
                            if !is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 18.0) + 18.0;
                }
                EditorialShelfKind::TrackGrid => {
                    let gap = 14.0;
                    let cols = ((w + gap) / 320.0).floor().clamp(1.0, 3.0) as usize;
                    let col_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let row_h = 60.0;
                    let show_n = if is_expanded {
                        shelf.items.len()
                    } else {
                        shelf.items.len().min(cols * 4)
                    };
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (row_h + 4.0);
                    if y + shelf_h < -300.0 || y > win_h + 480.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (col_w + gap);
                        let cy = y + (row as f32) * (row_h + 4.0);
                        if cy + row_h < 0.0 || cy > win_h {
                            continue;
                        }
                        if !it.artwork_url.is_empty() {
                            self.request_artwork_sized_ex(r, &it.artwork_url, false, 256, true);
                        }
                        let row_r = RectF::new(cx, cy, col_w, row_h);
                        let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("disc_tr", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                row_r,
                                9.0,
                                Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t),
                            );
                        }
                        let art_r = RectF::new(cx + 6.0, cy + 6.0, 48.0, 48.0);
                        let drew = !it.artwork_url.is_empty()
                            && r.draw_rounded_artwork(&it.artwork_url, false, art_r, 6.0, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, 6.0, Theme::bg_elevated());
                            r.draw_icon(SfIcon::MusicNote, art_r.inset(14.0, 14.0), Theme::text_muted());
                        }
                        if hov_t > 0.005 {
                            r.fill_rounded_rect(art_r, 6.0, Color::rgba(0, 0, 0, 0.44 * hov_t));
                            r.draw_icon(
                                SfIcon::Play,
                                art_r.inset(13.0, 13.0),
                                Color::rgba(255, 255, 255, hov_t),
                            );
                        }
                        r.draw_text(
                            &it.title,
                            RectF::new(art_r.right() + 12.0, cy + 10.0, (col_w - 74.0).max(40.0), 20.0),
                            13.8,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.subtitle,
                            RectF::new(art_r.right() + 12.0, cy + 32.0, (col_w - 74.0).max(40.0), 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_line(
                            art_r.right() + 12.0,
                            row_r.bottom(),
                            row_r.right() - 8.0,
                            row_r.bottom(),
                            Theme::separator(),
                            1.0,
                        );
                        if !it.id.is_empty() {
                            self.hit_regions.push(HitRegion {
                                rect: row_r,
                                action: UiAction::PlayContainer {
                                    kind: if it.play_kind.is_empty() {
                                        "songs".to_string()
                                    } else {
                                        it.play_kind.clone()
                                    },
                                    id: it.id.clone(),
                                    shuffle: false,
                                },
                            });
                        }
                    }
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let row = idx / cols;
                        let cy = y + (row as f32) * (row_h + 4.0);
                        if cy + row_h >= 0.0 && cy <= win_h {
                            continue;
                        }
                        if cy + row_h >= -300.0 && cy <= win_h + 480.0 && !it.artwork_url.is_empty() {
                            self.request_artwork_sized_ex(r, &it.artwork_url, false, 256, false);
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (row_h + 4.0) + 22.0;
                }
                _ => {
                    // Square / Top 100 / Year-End / Christmas / Radio shelves (`hero = false` via
                    // thumb_cache so 24-slot `hero_cache` never thrashes or starves Now Playing/Lyrics!)
                    let gap = 18.0;
                    let cols = ((w + gap) / 188.0).floor().clamp(2.0, 6.0) as usize;
                    let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
                    let card_h = card_w + 48.0;
                    let max_rows = if is_expanded {
                        usize::MAX
                    } else if effective_filter != 0 {
                        2
                    } else {
                        1
                    };
                    let show_n = shelf.items.len().min(cols.saturating_mul(max_rows));
                    let rows = (show_n + cols - 1) / cols;
                    let shelf_h = (rows as f32) * (card_h + 14.0);
                    if y + shelf_h < -360.0 || y > win_h + 560.0 {
                        y += shelf_h + 22.0;
                        continue;
                    }
                    // Pass 1 (Visible-First Scheduling): render & enqueue visible square cards FIRST.
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let col = idx % cols;
                        let row = idx / cols;
                        let cx = x0 + (col as f32) * (card_w + gap);
                        let cy = y + (row as f32) * (card_h + 14.0);
                        if cy + card_h <= 0.0 || cy >= win_h {
                            continue;
                        }
                        if !it.artwork_url.is_empty() {
                            self.request_artwork_with_priority(r, &it.artwork_url, false, true);
                        }
                        let art_r = RectF::new(cx, cy, card_w, card_w);
                        let full_r = RectF::new(cx, cy, card_w, card_h);
                        let is_hov = allow_hov && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        let hov_t = self.eval_hover_alpha(
                            fnv1a_hover_key("disc_sq", &it.id) ^ ((s_idx as u64) << 16) ^ ((idx as u64) << 32),
                            is_hov,
                        );
                        if hov_t > 0.008 {
                            r.fill_rounded_rect(
                                full_r.inset(-6.0, -6.0),
                                14.0,
                                Theme::ink(0.052 * hov_t),
                            );
                        }
                        let is_artist =
                            is_artist_media_kind(&it.play_kind) || is_artist_media_kind(&it.kind);
                        let art_rad = if is_artist { card_w * 0.5 } else { 12.0 };
                        let drew = !it.artwork_url.is_empty()
                            && r.draw_rounded_artwork(&it.artwork_url, false, art_r, art_rad, 1.0);
                        if !drew {
                            r.fill_rounded_rect(art_r, art_rad, Theme::bg_elevated());
                            r.draw_icon(
                                if is_artist {
                                    SfIcon::PersonSquare
                                } else if it.kind == "station" {
                                    SfIcon::Radio
                                } else {
                                    SfIcon::Albums
                                },
                                art_r.inset(card_w * 0.34, card_w * 0.34),
                                Theme::text_muted(),
                            );
                        }
                        if it.badge == "LIVE" {
                            let badge_r = RectF::new(cx + 8.0, cy + 8.0, 44.0, 19.0);
                            r.fill_rounded_rect(badge_r, 9.5, Theme::accent());
                            r.draw_text(
                                "LIVE",
                                badge_r,
                                9.5,
                                700,
                                Color::rgb(255, 255, 255),
                                TextAlign::Center,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(art_r, art_rad, Theme::ink(0.08 + 0.16 * hov_t), 1.0);
                        let play_circle = RectF::new(art_r.right() - 40.0, art_r.bottom() - 40.0, 32.0, 32.0);
                        self.draw_card_hover_action_circle(r, play_circle, SfIcon::Play, 8.0, hov_t);
                        r.draw_text(
                            &it.title,
                            RectF::new(cx, art_r.bottom() + 8.0, card_w, 19.0),
                            13.5,
                            500,
                            Theme::text_primary(),
                            if is_artist { TextAlign::Center } else { TextAlign::Left },
                            true,
                            false,
                        );
                        r.draw_text(
                            &it.subtitle,
                            RectF::new(cx, art_r.bottom() + 27.0, card_w, 17.0),
                            12.0,
                            400,
                            Theme::text_secondary(),
                            if is_artist { TextAlign::Center } else { TextAlign::Left },
                            true,
                            false,
                        );
                        if !it.id.is_empty() {
                            let is_direct = matches!(it.play_kind.as_str(), "stations" | "songs");
                            if is_direct {
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            } else {
                                self.hit_regions.push(HitRegion {
                                    rect: full_r,
                                    action: UiAction::OpenContainerFromCard {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        title_hint: it.title.clone(),
                                        artwork_url: (!it.artwork_url.is_empty()).then(|| it.artwork_url.clone()),
                                        motion_video_url: None,
                                        card_rect: art_r,
                                        card_radius: art_rad,
                                    },
                                });
                                self.hit_regions.push(HitRegion {
                                    rect: play_circle,
                                    action: UiAction::PlayContainer {
                                        kind: it.play_kind.clone(),
                                        id: it.id.clone(),
                                        shuffle: false,
                                    },
                                });
                            }
                        }
                    }
                    // Pass 2 (Directional Offscreen Lookahead): schedule offscreen square cards AFTER visible cards.
                    for (idx, it) in shelf.items.iter().take(show_n).enumerate() {
                        let row = idx / cols;
                        let cy = y + (row as f32) * (card_h + 14.0);
                        if cy + card_h > 0.0 && cy < win_h {
                            continue;
                        }
                        if cy + card_h >= -360.0 && cy <= win_h + 560.0 && !it.artwork_url.is_empty() {
                            self.request_artwork_with_priority(r, &it.artwork_url, false, false);
                        }
                    }
                    let rows = (show_n + cols - 1) / cols;
                    y += (rows as f32) * (card_h + 14.0) + 22.0;
                }
            }
        }
        y
    }

    pub(in crate::app_ui) fn draw_playlists_refresh_header_pill(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        btn_w: f32,
    ) {
        let btn = RectF::new(x0 + w - btn_w, y, btn_w, 34.0);
        let hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
            && btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            btn,
            17.0,
            GlassBtnVariant::Regular,
            hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        self.draw_refresh_icon_animated(
            r,
            &self.sidebar_refresh_anim,
            RectF::new(btn.x + 12.5, btn.y + 9.5, 15.0, 15.0),
            Theme::text_primary(),
            self.sidebar_playlists_refreshing,
        );
        r.draw_text(
            "刷新歌单",
            RectF::new(btn.x + 32.0, btn.y, btn.w - 42.0, btn.h),
            13.0,
            if hov { 600 } else { 500 },
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: btn,
            action: UiAction::RefreshPlaylistsManual,
        });
    }

    pub(in crate::app_ui) fn draw_home_or_browse(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
    ) -> f32 {
        r.draw_text(
            heading,
            RectF::new(x0, y, w, 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y += 48.0;

        if self.home_albums.is_empty() && self.home_playlists.is_empty() {
            if self.is_showing_loading_skeleton() || self.local_scanning {
                let a = self.skeleton_pulse_alpha(0.0);
                r.fill_rounded_rect(
                    RectF::new(x0, y + 4.0, 148.0, 20.0),
                    7.0,
                    Theme::ink(a * 1.35),
                );
                return self.draw_skeleton_card_grid(r, x0, y + 36.0, w, 2);
            }
            if self.settings.playback_backend == PlaybackBackend::Local {
                return self.draw_local_nas_empty_prompt(r, x0, y, w);
            }
            if self.settings.playback_backend == PlaybackBackend::Spotify {
                return self.draw_spotify_empty_prompt(r, x0, y, w);
            }
            r.draw_text(
                "暂无内容",
                RectF::new(x0, y + 20.0, w, 28.0),
                14.5,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            return y + 80.0;
        }

        if !self.home_playlists.is_empty() {
            r.draw_text(
                "精选歌单",
                RectF::new(x0, y, w, 28.0),
                19.5,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            y += 34.0;
            let pls = std::mem::take(&mut self.home_playlists);
            y = self.draw_media_card_grid(r, x0, y, w, &pls[..pls.len().min(10)]);
            self.home_playlists = pls;
            y += 22.0;
        }

        if !self.home_albums.is_empty() {
            r.draw_text(
                "热门专辑",
                RectF::new(x0, y, w, 28.0),
                19.5,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            y += 34.0;
            let albs = std::mem::take(&mut self.home_albums);
            y = self.draw_media_card_grid(r, x0, y, w, &albs[..albs.len().min(10)]);
            self.home_albums = albs;
            y += 26.0;
        }

        if !self.home_songs.is_empty() {
            r.draw_text(
                "热门单曲",
                RectF::new(x0, y, w, 28.0),
                19.5,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            y += 34.0;
            let songs = std::mem::take(&mut self.home_songs);
            y = if self.is_bili_video_mode() {
                self.draw_bili_video_track_grid(r, x0, y, w, &songs, "bhome")
            } else {
                self.draw_tracklist_rows(r, x0, y, w, &songs, TrackListSource::HomeSongs)
            };
            self.home_songs = songs;
        }

        y
    }

    pub(in crate::app_ui) fn draw_media_card_grid(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        items: &[MediaCardItem],
    ) -> f32 {
        if self.is_bili_video_mode() {
            return self.draw_bili_media_card_grid_16x9(r, x0, y, w, items);
        }
        let gap = 18.0;
        let cols = ((w + gap) / 184.0).floor().clamp(2.0, 7.0) as usize;
        let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
        let card_h = card_w + 48.0;
        let win_h = r.logical_height();
        let pre_top = if self.scroll_vel_y < -40.0 {
            -(560.0 + self.scroll_vel_y.abs() * 0.65).min(2200.0)
        } else {
            -360.0
        };
        let pre_bot = if self.scroll_vel_y > 40.0 {
            win_h + (560.0 + self.scroll_vel_y * 0.65).min(2200.0)
        } else {
            win_h + 560.0
        };

        let row_pitch = card_h + 14.0;
        let total_rows = (items.len() + cols - 1) / cols;
        let start_row = if total_rows == 0 {
            0
        } else {
            (((pre_top - y) / row_pitch).floor() as isize).clamp(0, total_rows as isize) as usize
        };
        let end_row = if total_rows == 0 {
            0
        } else {
            ((((pre_bot - y) / row_pitch).ceil() as isize) + 1)
                .clamp(start_row as isize, total_rows as isize) as usize
        };
        let start_i = (start_row * cols).min(items.len());
        let end_i = (end_row * cols).min(items.len());

        // Pass 1 (Visible-First Scheduling): enqueue and render ALL visible viewport cards FIRST
        // so offscreen lookahead cards NEVER starve visible covers in WIC decode or GPU upload queues!
        for i in start_i..end_i {
            let item = &items[i];
            let col = i % cols;
            let row_idx = i / cols;
            let cx = x0 + (col as f32) * (card_w + gap);
            let cy = y + (row_idx as f32) * row_pitch;

            if cy + card_h < 0.0 || cy > win_h {
                continue;
            }
            if let Some(ref u) = item.artwork_url {
                self.request_artwork_with_priority(r, u, false, true);
            } else {
                self.enqueue_viewport_coverless_local_card(item);
            }

            let art_r = RectF::new(cx, cy, card_w, card_w);
            let full_r = RectF::new(cx, cy, card_w, card_h);
            let is_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
                && full_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let is_artist = is_artist_media_kind(&item.kind);
            if is_hov {
                self.hover_card_seen_this_frame = true;
                if self.settings.page_cache_enabled
                    && !is_artist
                    && !matches!(item.kind.as_str(), "stations" | "station" | "songs" | "ne-station" | "kg-fm" | "am-virtual-playlist")
                    && !am_import::is_virtual_playlist_id(&item.id)
                {
                    let same = self
                        .hover_prefetch_candidate
                        .as_ref()
                        .is_some_and(|(ck, cid, _, _)| ck == &item.kind && cid == &item.id);
                    if !same {
                        self.hover_prefetch_candidate = Some((
                            item.kind.clone(),
                            item.id.clone(),
                            item.title.clone(),
                            Instant::now(),
                        ));
                    }
                }
            }
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("card", &item.id) ^ ((i as u64) << 32),
                is_hov,
            );

            if hov_t > 0.008 {
                r.fill_rounded_rect(
                    full_r.inset(-6.0, -6.0),
                    14.0,
                    Theme::ink(0.052 * hov_t),
                );
            }

            let art_rad = if is_artist { card_w * 0.5 } else { 11.0 };
            let hide_for_return = self.track_cover_return_card_slot(&item.id, art_r, art_rad);

            if hide_for_return {
                r.fill_rounded_rect(art_r, art_rad, Theme::bg_elevated().with_alpha(0.28));
            } else {
                let mut drew = false;
                if let Some(ref u) = item.artwork_url {
                    drew = r.draw_rounded_artwork(u, false, art_r, art_rad, 1.0);
                }
                if !drew {
                    r.fill_rounded_rect(art_r, art_rad, Theme::bg_elevated());
                    r.draw_icon(
                        if is_artist {
                            SfIcon::PersonSquare
                        } else {
                            SfIcon::Albums
                        },
                        art_r.inset(card_w * 0.34, card_w * 0.34),
                        Theme::text_muted(),
                    );
                }
            }
            r.stroke_rounded_rect_inset(
                art_r,
                art_rad,
                Theme::ink(0.08 + 0.16 * hov_t),
                1.0,
            );

            // Liquid Glass Play & Playlist-More overlays driven continuously by `hov_t`
            // (smooth opacity + subtle scale enter/exit with zero per-card PushLayer!)
            let play_circle = RectF::new(art_r.right() - 40.0, art_r.bottom() - 40.0, 32.0, 32.0);
            let exportable_pl_card = is_exportable_playlist_kind(&item.kind);
            let card_dots_circle = RectF::new(art_r.right() - 36.0, art_r.y + 8.0, 28.0, 28.0);
            if exportable_pl_card {
                self.maybe_record_live_playlist_ctx_anchor(&item.id, card_dots_circle);
            }
            self.draw_card_hover_action_circle(r, play_circle, SfIcon::Play, 8.0, hov_t);
            if exportable_pl_card {
                self.draw_card_hover_action_circle(r, card_dots_circle, SfIcon::MoreDots, 6.0, hov_t);
            }

            r.draw_text(
                &item.title,
                RectF::new(cx, art_r.bottom() + 7.0, card_w, 19.0),
                13.5,
                600,
                Theme::text_primary(),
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
                RectF::new(cx, art_r.bottom() + 26.0, card_w, 17.0),
                12.2,
                400,
                Theme::text_secondary(),
                if is_artist {
                    TextAlign::Center
                } else {
                    TextAlign::Left
                },
                true,
                false,
            );

            self.hit_regions.push(HitRegion {
                rect: full_r,
                action: UiAction::OpenContainerFromCard {
                    kind: item.kind.clone(),
                    id: item.id.clone(),
                    title_hint: item.title.clone(),
                    artwork_url: item.artwork_url.clone(),
                    motion_video_url: None,
                    card_rect: art_r,
                    card_radius: art_rad,
                },
            });
            self.hit_regions.push(HitRegion {
                rect: play_circle,
                action: UiAction::PlayContainer {
                    kind: item.kind.clone(),
                    id: item.id.clone(),
                    shuffle: false,
                },
            });
            if exportable_pl_card && hov_t > 0.08 {
                self.hit_regions.push(HitRegion {
                    rect: card_dots_circle,
                    action: UiAction::OpenPlaylistCardContextMenu {
                        card: item.clone(),
                        anchor: card_dots_circle,
                    },
                });
            }
        }

        // Pass 2 (Directional Offscreen Lookahead): schedule offscreen cards AFTER all visible
        // viewport cards have been enqueued, with lower (`visible_priority = false`) upload priority.
        for i in start_i..end_i {
            let row_idx = i / cols;
            let cy = y + (row_idx as f32) * row_pitch;
            if cy + card_h >= 0.0 && cy <= win_h {
                continue;
            }
            if cy + card_h >= pre_top && cy <= pre_bot {
                if let Some(ref u) = items[i].artwork_url {
                    self.request_artwork_with_priority(r, u, false, false);
                }
            }
        }

        let rows = (items.len() + cols - 1) / cols;
        y += (rows as f32) * (card_h + 14.0);
        y
    }

    pub(in crate::app_ui) fn skeleton_pulse_alpha(&self, phase_offset: f32) -> f32 {
        if self.settings.reduce_motion {
            return 0.068;
        }
        let wave = ((self.spinner_phase * 2.15 - phase_offset).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
        0.044 + 0.048 * wave
    }

    pub(in crate::app_ui) fn draw_skeleton_card_grid(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        rows_n: usize,
    ) -> f32 {
        let gap = 18.0;
        let cols = ((w + gap) / 184.0).floor().clamp(2.0, 7.0) as usize;
        let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
        let card_h = card_w + 48.0;
        let win_h = r.logical_height();

        for row_idx in 0..rows_n {
            for col in 0..cols {
                let cx = x0 + (col as f32) * (card_w + gap);
                let cy = y + (row_idx as f32) * (card_h + 14.0);
                if cy + card_h < 0.0 || cy > win_h {
                    continue;
                }
                let phase = (row_idx as f32) * 0.48 + (col as f32) * 0.24;
                let a = self.skeleton_pulse_alpha(phase);
                let art_r = RectF::new(cx, cy, card_w, card_w);
                r.fill_rounded_rect(art_r, 11.0, Theme::ink(a));
                r.stroke_rounded_rect(
                    art_r,
                    11.0,
                    Theme::ink(0.05 + a * 0.65),
                    1.0,
                );
                let title_w = (card_w * (0.64 + ((row_idx * 5 + col * 3) % 4) as f32 * 0.06))
                    .min(card_w - 6.0);
                let sub_w = (card_w * (0.38 + ((row_idx * 3 + col * 7) % 3) as f32 * 0.07))
                    .min(card_w - 16.0);
                r.fill_rounded_rect(
                    RectF::new(cx, art_r.bottom() + 10.0, title_w, 12.0),
                    5.5,
                    Theme::ink(a * 1.25),
                );
                r.fill_rounded_rect(
                    RectF::new(cx, art_r.bottom() + 28.0, sub_w, 10.0),
                    4.5,
                    Theme::ink(a * 0.85),
                );
            }
        }
        y + (rows_n as f32) * (card_h + 14.0)
    }

    pub(in crate::app_ui) fn draw_skeleton_track_rows(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        count: usize,
    ) -> f32 {
        let row_h = Theme::TRACK_ROW_HEIGHT;
        let win_h = r.logical_height();
        for i in 0..count {
            if y + row_h >= 0.0 && y <= win_h {
                let a = self.skeleton_pulse_alpha((i as f32) * 0.30);
                let rr = RectF::new(x0 - 8.0, y, w + 16.0, row_h);
                r.fill_rounded_rect(rr, 9.0, Theme::ink(a * 0.42));
                // Track index dot + 40x40 rounded cover placeholder
                r.fill_rounded_rect(
                    RectF::new(x0 + 6.0, y + row_h * 0.5 - 5.0, 14.0, 10.0),
                    4.0,
                    Theme::ink(a * 0.85),
                );
                let thumb = RectF::new(x0 + 34.0, y + (row_h - 40.0) * 0.5, 40.0, 40.0);
                r.fill_rounded_rect(thumb, 7.0, Theme::ink(a * 1.25));
                r.stroke_rounded_rect(
                    thumb,
                    7.0,
                    Theme::ink(0.05 + a * 0.5),
                    0.9,
                );
                let tx = thumb.right() + 14.0;
                let max_tw = (w - (tx - x0) - 86.0).max(90.0);
                let tw = (max_tw * (0.34 + ((i * 7) % 5) as f32 * 0.075)).min(max_tw);
                let sw = (max_tw * (0.20 + ((i * 5) % 4) as f32 * 0.05)).min(max_tw * 0.65);
                r.fill_rounded_rect(
                    RectF::new(tx, y + row_h * 0.5 - 14.0, tw, 12.0),
                    5.5,
                    Theme::ink(a * 1.35),
                );
                r.fill_rounded_rect(
                    RectF::new(tx, y + row_h * 0.5 + 4.0, sw, 10.0),
                    4.5,
                    Theme::ink(a * 0.85),
                );
                // Duration placeholder on right
                r.fill_rounded_rect(
                    RectF::new(x0 + w - 48.0, y + row_h * 0.5 - 5.5, 36.0, 11.0),
                    5.0,
                    Theme::ink(a * 0.95),
                );
                r.draw_line(
                    tx,
                    y + row_h - 0.5,
                    x0 + w - 8.0,
                    y + row_h - 0.5,
                    Theme::separator(),
                    1.0,
                );
            }
            y += row_h;
        }
        y + 12.0
    }

    pub(in crate::app_ui) fn draw_cards_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        cards: &[MediaCardItem],
        requires_token: bool,
    ) -> f32 {
        let show_pl_refresh = self.route == PageRoute::LibPlaylists
            && self.has_sidebar_playlist_credentials(self.settings.playback_backend);
        let pl_refresh_w = if show_pl_refresh {
            let tr = i18n::translate_ui_text("刷新歌单");
            let tw = r.measure_single_line_text_width(&tr, 13.0, 600).ceil();
            (tw + 48.0).clamp(108.0, (w * 0.42).max(116.0))
        } else {
            0.0
        };
        let head_w = if show_pl_refresh {
            (w - pl_refresh_w - 16.0).max(120.0)
        } else {
            w
        };
        r.draw_text(
            heading,
            RectF::new(x0, y, head_w, 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if show_pl_refresh {
            self.draw_playlists_refresh_header_pill(r, x0, y + 2.0, w, pl_refresh_w);
        }
        y += 48.0;

        if requires_token
            && self.settings.playback_backend.is_apple_music()
            && self.settings.user_token.is_empty()
        {
            return self.draw_connect_account_prompt(r, x0, y, w);
        }

        if cards.is_empty() {
            if self.is_showing_loading_skeleton() || self.local_scanning {
                return self.draw_skeleton_card_grid(r, x0, y, w, 2);
            }
            if self.settings.playback_backend == PlaybackBackend::Local
                && self.settings.local_sources.is_empty()
            {
                return self.draw_local_nas_empty_prompt(r, x0, y, w);
            }
            if self.settings.playback_backend == PlaybackBackend::Spotify
                && self.settings.spotify_token.trim().is_empty()
                && !spotify_api::has_saved_session()
            {
                return self.draw_spotify_empty_prompt(r, x0, y, w);
            }
            if requires_token
                && matches!(
                    self.settings.playback_backend,
                    PlaybackBackend::NetEase
                        | PlaybackBackend::QQMusic
                        | PlaybackBackend::KuGou
                        | PlaybackBackend::Bilibili
                )
            {
                let logged_in = match self.settings.playback_backend {
                    PlaybackBackend::NetEase => self.netease_account.logged_in,
                    PlaybackBackend::QQMusic => self.qq_account.logged_in,
                    PlaybackBackend::KuGou => self.kugou_account.logged_in,
                    PlaybackBackend::Bilibili => self.bili_account.logged_in,
                    _ => true,
                };
                if !logged_in {
                    return self.draw_backend_login_empty_prompt(r, x0, y, w);
                }
            }
            r.draw_text(
                "暂无内容",
                RectF::new(x0, y + 20.0, w, 28.0),
                14.5,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            return y + 80.0;
        }

        self.draw_media_card_grid(r, x0, y, w, cards)
    }
}
