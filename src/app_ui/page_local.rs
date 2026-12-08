use super::*;

thread_local! {
    /// `(track_slice_o1_sig(local_songs, local_lib_rev), any_missing_artwork)` so the Local Music
    /// header does not scan every track per frame. Every local library / cover mutation bumps
    /// `local_lib_rev` (and replacement changes the slice pointer/len), invalidating the entry.
    static LOCAL_MISSING_ART_CACHE: std::cell::Cell<Option<((u64, usize, usize, u64, u64), bool)>> =
        const { std::cell::Cell::new(None) };
}

impl AppUi {
    /// O(1) amortized: whether any local track still lacks artwork (drives the `匹配封面` button).
    pub(in crate::app_ui) fn local_has_missing_artwork(&self) -> bool {
        let sig = track_slice_o1_sig(&self.local_songs, self.local_lib_rev);
        LOCAL_MISSING_ART_CACHE.with(|cache| {
            if let Some((cached_sig, v)) = cache.get() {
                if cached_sig == sig {
                    return v;
                }
            }
            let v = self.local_songs.iter().any(|t| t.artwork_url.is_none());
            cache.set(Some((sig, v)));
            v
        })
    }
}

impl AppUi {
    pub(in crate::app_ui) fn draw_library_songs_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let songs_hdr = match self.settings.playback_backend {
            PlaybackBackend::NetEase => {
                if self.netease_account.logged_in {
                    "网易云 · 我喜欢的音乐"
                } else {
                    "网易云 · 热门单曲"
                }
            }
            PlaybackBackend::QQMusic => {
                if self.qq_account.logged_in {
                    "QQ 音乐 · 我喜欢的音乐"
                } else {
                    "QQ 音乐 · 巅峰热歌"
                }
            }
            PlaybackBackend::Local => "本地与 NAS 歌曲",
            PlaybackBackend::Bilibili => "B 站音频列表",
            PlaybackBackend::Spotify => "Spotify · 已点赞的歌曲",
            _ => "资料库歌曲",
        };
        let is_am_browse = self.settings.playback_backend.is_apple_music();
        let pending_sync_cnt = self.pending_am_sync_count();
        let reserved_right = if is_am_browse {
            if self.am_sync_running {
                412.0
            } else if pending_sync_cnt > 0 {
                328.0
            } else {
                172.0
            }
        } else {
            0.0
        };
        let hdr_w = (w - reserved_right).max(140.0);
        r.draw_text(
            songs_hdr,
            RectF::new(x0, y, hdr_w, 38.0),
            28.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        if is_am_browse {
            let up_btn = RectF::new(x0 + w - 160.0, y + 4.0, 160.0, 30.0);
            let up_hov = up_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                up_btn,
                15.0,
                if self.local_am_upload_running {
                    GlassBtnVariant::Tinted(Theme::SIGNAL_AMBER)
                } else {
                    GlassBtnVariant::Regular
                },
                up_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_icon(
                SfIcon::UploadCloud,
                RectF::new(up_btn.x + 11.0, up_btn.y + 7.5, 15.0, 15.0),
                Theme::TEXT_PRIMARY,
            );
            r.draw_text(
                if self.local_am_upload_running {
                    "上传转码中..."
                } else {
                    "上传本地音频 (实验性)"
                },
                RectF::new(up_btn.x + 28.0, up_btn.y, up_btn.w - 34.0, up_btn.h),
                12.0,
                500,
                Theme::TEXT_PRIMARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: up_btn,
                action: UiAction::UploadLocalFilesToAmLibrary,
            });

            let mut left_x = up_btn.x;
            if self.am_sync_running && w >= 480.0 {
                let cancel_w = 84.0;
                let cancel_btn = RectF::new(left_x - cancel_w - 8.0, y + 4.0, cancel_w, 30.0);
                let cancel_hov = cancel_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
                r.draw_liquid_glass_button(
                    cancel_btn,
                    15.0,
                    GlassBtnVariant::Tinted(Theme::ACCENT_RED),
                    cancel_hov,
                    self.mouse_down,
                    self.mouse_pos,
                    self.glass_off(),
                );
                r.draw_text(
                    "取消同步",
                    cancel_btn,
                    12.0,
                    600,
                    Theme::TEXT_PRIMARY,
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: cancel_btn,
                    action: UiAction::CancelAmLibrarySync,
                });
                left_x = cancel_btn.x;
            }

            if (pending_sync_cnt > 0 || self.am_sync_running) && left_x - x0 >= 280.0 {
                let sync_w = if self.am_sync_running { 132.0 } else { 148.0 };
                let sync_btn = RectF::new(left_x - sync_w - 8.0, y + 4.0, sync_w, 30.0);
                let sync_hov = sync_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
                r.draw_liquid_glass_button(
                    sync_btn,
                    15.0,
                    if self.am_sync_running {
                        GlassBtnVariant::Tinted(Theme::SIGNAL_AMBER)
                    } else {
                        GlassBtnVariant::Tinted(Theme::ACCENT_RED)
                    },
                    sync_hov,
                    self.mouse_down,
                    self.mouse_pos,
                    self.glass_off(),
                );
                let sync_lbl = if self.am_sync_running {
                    "同步验证中...".to_string()
                } else {
                    format!("同步资料库 ({pending_sync_cnt})")
                };
                r.draw_text(
                    &sync_lbl,
                    sync_btn,
                    12.2,
                    600,
                    Theme::TEXT_PRIMARY,
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: sync_btn,
                    action: UiAction::SyncAmLibraryAndVerify { playlist_id: None },
                });
            }
        }
        y += 48.0;

        let songs = self.lib_songs_with_hybrid_arc();
        if self.settings.playback_backend.is_apple_music()
            && self.settings.user_token.is_empty()
            && songs.is_empty()
        {
            return self.draw_connect_account_prompt(r, x0, y, w);
        }

        if songs.is_empty() {
            if self.is_showing_loading_skeleton() || self.local_scanning {
                return self.draw_skeleton_track_rows(r, x0, y, w, 10);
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
            r.draw_text(
                "暂无内容",
                RectF::new(x0, y + 20.0, w, 28.0),
                14.5,
                400,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            return y + 80.0;
        }

        self.draw_tracklist_rows(r, x0, y, w, &songs, TrackListSource::LibrarySongs)
    }

    pub(in crate::app_ui) fn draw_local_music_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let acc = PlaybackBackend::Local.accent_color();
        self.local_filter_rect = RectF::default();
        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let is_compact = w < 680.0;
        let has_library = !self.local_songs.is_empty()
            || !self.local_albums.is_empty()
            || !self.local_folders.is_empty()
            || !self.local_playlists.is_empty();

        // 1. Signature Hero Summary Strip: 2×2 Local Artwork Mosaic Medallion + Telemetry + Primary Play CTA
        let mosaic_sz = if is_compact { 64.0f32 } else { 84.0f32 };
        let mosaic_r = RectF::new(x0, y, mosaic_sz, mosaic_sz);
        let mosaic_rad = 14.0f32;
        let mut mosaic_urls: Vec<String> = Vec::with_capacity(4);
        for c in &self.local_albums {
            if let Some(ref u) = c.artwork_url {
                if !u.is_empty() && !mosaic_urls.iter().any(|x| x == u) {
                    mosaic_urls.push(u.clone());
                    if mosaic_urls.len() >= 4 {
                        break;
                    }
                }
            }
        }
        if mosaic_urls.len() < 4 {
            for tr in &self.local_songs {
                if let Some(ref u) = tr.artwork_url {
                    if !u.is_empty() && !mosaic_urls.iter().any(|x| x == u) {
                        mosaic_urls.push(u.clone());
                        if mosaic_urls.len() >= 4 {
                            break;
                        }
                    }
                }
            }
        }
        r.fill_rounded_rect(
            RectF::new(mosaic_r.x + 2.0, mosaic_r.y + 6.0, mosaic_r.w - 4.0, mosaic_r.h),
            mosaic_rad,
            Color::rgba(0, 0, 0, 0.42),
        );
        r.fill_rounded_rect(mosaic_r, mosaic_rad, Theme::BG_ELEVATED);
        if mosaic_urls.is_empty() {
            r.fill_rounded_rect(mosaic_r, mosaic_rad, acc.with_alpha(0.14));
            r.draw_icon(
                SfIcon::Folder,
                mosaic_r.inset(mosaic_sz * 0.28, mosaic_sz * 0.28),
                acc,
            );
        } else if mosaic_urls.len() == 1 {
            let u = &mosaic_urls[0];
            self.request_artwork_sized(r, u, false, 160);
            if !r.draw_rounded_artwork(u, false, mosaic_r, mosaic_rad, 1.0) {
                r.fill_rounded_rect(mosaic_r, mosaic_rad, acc.with_alpha(0.14));
                r.draw_icon(
                    SfIcon::Folder,
                    mosaic_r.inset(mosaic_sz * 0.28, mosaic_sz * 0.28),
                    acc,
                );
            }
        } else {
            let gutter = 2.0f32;
            let pad = 2.0f32;
            let tile_sz = ((mosaic_sz - pad * 2.0 - gutter) * 0.5).max(16.0);
            for qi in 0..4usize {
                let col = (qi % 2) as f32;
                let row = (qi / 2) as f32;
                let tile_r = RectF::new(
                    mosaic_r.x + pad + col * (tile_sz + gutter),
                    mosaic_r.y + pad + row * (tile_sz + gutter),
                    tile_sz,
                    tile_sz,
                );
                let u = &mosaic_urls[qi % mosaic_urls.len()];
                self.request_artwork_sized(r, u, false, 160);
                if !r.draw_rounded_artwork(u, false, tile_r, 5.0, 1.0) {
                    r.fill_rounded_rect(tile_r, 5.0, Theme::BG_TERTIARY);
                }
            }
        }
        r.stroke_rounded_rect(mosaic_r, mosaic_rad, acc.with_alpha(0.32), 1.0);

        let tx = mosaic_r.right() + if is_compact { 14.0 } else { 18.0 };
        let tw = (x0 + w - tx).max(160.0);

        // Right-aligned collapsible drawer toggle: `管理目录 (N) ▾` / `›`
        let src_count = self.settings.local_sources.len();
        let lyr_dir_count = self.settings.lyrics_library_dirs.len();
        let total_dirs = src_count + lyr_dir_count;
        let drawer_lbl = if total_dirs > 0 {
            if self.local_sources_panel_open {
                format!("管理目录 ({total_dirs}) ▾")
            } else {
                format!("管理目录 ({total_dirs}) ›")
            }
        } else if self.local_sources_panel_open {
            "管理目录 ▾".to_string()
        } else {
            "管理目录 ›".to_string()
        };
        let drawer_tr = i18n::translate_ui_text(&drawer_lbl);
        let drawer_w = (r
            .measure_single_line_text_width(drawer_tr.as_ref(), 12.2, 600)
            .ceil()
            + 28.0)
            .clamp(96.0, (tw * 0.44).clamp(132.0, 224.0));
        let drawer_r = RectF::new(x0 + w - drawer_w, y + 4.0, drawer_w, 30.0);
        self.draw_ipad_pill_btn(
            r,
            drawer_r,
            &drawer_lbl,
            None,
            false,
            Some(UiAction::ToggleLocalSourcesChips),
        );

        // Title + live watcher / scanning badge (measured in active locale for zero EN/JA/KO overlap)
        let title_tr = i18n::translate_ui_text("本地音乐");
        let measured_title_w = r
            .measure_single_line_text_width(title_tr.as_ref(), 28.0, 700)
            .ceil();
        let max_title_w = (drawer_r.x - tx - 12.0).max(96.0);
        let title_w = (measured_title_w + 4.0).min(max_title_w);
        r.draw_text(
            "本地音乐",
            RectF::new(tx, y, title_w, 36.0),
            28.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );

        let badge_x = tx + title_w + 10.0;
        let badge_y = y + 6.0;
        let scan_tr = i18n::translate_ui_text("扫描中...");
        let watch_tr = i18n::translate_ui_text("实时监听中");
        let scan_pill_w = (r
            .measure_single_line_text_width(scan_tr.as_ref(), 11.5, 600)
            .ceil()
            + 36.0)
            .clamp(88.0, 176.0);
        let watch_pill_w = (r
            .measure_single_line_text_width(watch_tr.as_ref(), 11.5, 600)
            .ceil()
            + 32.0)
            .clamp(92.0, 188.0);
        let mut drew_status_badge = false;
        if !is_compact {
            if self.local_scanning && badge_x + scan_pill_w <= drawer_r.x - 10.0 {
                let scan_pill = RectF::new(badge_x, badge_y, scan_pill_w, 24.0);
                r.fill_rounded_rect(scan_pill, 12.0, Theme::SIGNAL_AMBER.with_alpha(0.18));
                r.stroke_rounded_rect(scan_pill, 12.0, Theme::SIGNAL_AMBER.with_alpha(0.42), 1.0);
                r.draw_loading_spinner(
                    scan_pill.x + 14.0,
                    scan_pill.center_y(),
                    5.5,
                    self.spinner_phase,
                    Theme::SIGNAL_AMBER,
                );
                r.draw_text(
                    "扫描中...",
                    RectF::new(scan_pill.x + 24.0, scan_pill.y, scan_pill.w - 30.0, 24.0),
                    11.5,
                    600,
                    Theme::SIGNAL_AMBER,
                    TextAlign::Center,
                    true,
                    false,
                );
                drew_status_badge = true;
            } else if local_media::is_watcher_active() && badge_x + watch_pill_w <= drawer_r.x - 10.0
            {
                let watch_pill = RectF::new(badge_x, badge_y, watch_pill_w, 24.0);
                r.fill_rounded_rect(watch_pill, 12.0, Theme::SIGNAL_GREEN.with_alpha(0.16));
                r.stroke_rounded_rect(watch_pill, 12.0, Theme::SIGNAL_GREEN.with_alpha(0.40), 1.0);
                r.fill_rounded_rect(
                    RectF::new(watch_pill.x + 10.0, watch_pill.y + 9.0, 6.0, 6.0),
                    3.0,
                    Theme::SIGNAL_GREEN,
                );
                r.draw_text(
                    "实时监听中",
                    RectF::new(watch_pill.x + 20.0, watch_pill.y, watch_pill.w - 26.0, 24.0),
                    11.5,
                    600,
                    Theme::SIGNAL_GREEN,
                    TextAlign::Center,
                    true,
                    false,
                );
                drew_status_badge = true;
            }
        }

        // Row 2: Live telemetry line
        let telemetry_txt = if self.local_scanning && !drew_status_badge {
            format!(
                "{} 首歌曲 · {} 张专辑 · 歌词库 {} 份 · 扫描中...",
                self.local_songs.len(),
                self.local_albums.len(),
                self.local_lyrics_indexed_count
            )
        } else if local_media::is_watcher_active() && !drew_status_badge {
            format!(
                "{} 首歌曲 · {} 张专辑 · 歌词库 {} 份 · 实时监听中",
                self.local_songs.len(),
                self.local_albums.len(),
                self.local_lyrics_indexed_count
            )
        } else {
            format!(
                "{} 首歌曲 · {} 张专辑 · {} 位艺人 · 歌词库 {} 份",
                self.local_songs.len(),
                self.local_albums.len(),
                self.local_artists.len(),
                self.local_lyrics_indexed_count
            )
        };
        r.draw_text(
            &telemetry_txt,
            RectF::new(tx, y + 36.0, tw, 20.0),
            12.8,
            500,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );

        // Row 3: Primary Hero Play CTA (`#FFFFFF` / `#0A0A0D` = 19.77:1) + Shuffle + Folder + Rescan
        if !self.local_songs.is_empty() {
            let mut ax = if is_compact { x0 } else { tx };
            let mut ay = if is_compact { mosaic_r.bottom() + 12.0 } else { y + 60.0 };
            let row_limit = x0 + w;

            // Hero `▶ 播放` CTA (locale-measured width)
            let play_tr = i18n::translate_ui_text("播放");
            let play_w = (r
                .measure_single_line_text_width(play_tr.as_ref(), 12.8, 700)
                .ceil()
                + 52.0)
                .clamp(88.0, 156.0);
            let play_r = RectF::new(ax, ay, play_w, 32.0);
            let play_hov = allow_hov && play_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let play_bg = if play_hov && self.mouse_down {
                Color::rgba(255, 255, 255, 0.80)
            } else if play_hov {
                Color::rgba(255, 255, 255, 0.92)
            } else {
                Theme::HERO_PLAY_BG
            };
            r.fill_rounded_rect(play_r, 16.0, play_bg);
            r.draw_icon(
                SfIcon::Play,
                RectF::new(play_r.x + 17.0, play_r.y + 9.0, 14.0, 14.0),
                Theme::HERO_PLAY_FG,
            );
            r.draw_text(
                "播放",
                RectF::new(play_r.x + 35.0, play_r.y, play_r.w - 43.0, play_r.h),
                12.8,
                700,
                Theme::HERO_PLAY_FG,
                TextAlign::Left,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: play_r,
                action: UiAction::PlayTrackList {
                    source: TrackListSource::LocalMusicSongs,
                    index: 0,
                },
            });
            ax += play_w + 8.0;

            // Secondary `⇄ 随机播放` button (locale-measured width)
            let shuf_tr = i18n::translate_ui_text("随机播放");
            let shuf_w = (r
                .measure_single_line_text_width(shuf_tr.as_ref(), 12.6, 600)
                .ceil()
                + 48.0)
                .clamp(96.0, 176.0);
            if ax > x0 && ax + shuf_w > row_limit {
                ax = if is_compact { x0 } else { tx };
                ay += 38.0;
            }
            let shuf_r = RectF::new(ax, ay, shuf_w, 32.0);
            let shuf_hov = allow_hov && shuf_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.fill_rounded_rect(
                shuf_r,
                16.0,
                if shuf_hov { Color::rgb(48, 48, 56) } else { Theme::BG_TERTIARY },
            );
            r.stroke_rounded_rect(shuf_r, 16.0, Color::rgba(255, 255, 255, 0.10), 1.0);
            r.draw_icon(
                SfIcon::Shuffle,
                RectF::new(shuf_r.x + 13.0, shuf_r.y + 9.0, 14.0, 14.0),
                Theme::TEXT_PRIMARY,
            );
            r.draw_text(
                "随机播放",
                RectF::new(shuf_r.x + 32.0, shuf_r.y, shuf_r.w - 40.0, shuf_r.h),
                12.6,
                600,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: shuf_r,
                action: UiAction::PlayLocalMusicShuffled,
            });
            ax += shuf_w + 8.0;

            // Utility `+ 添加文件夹` (locale-measured width)
            let add_tr = i18n::translate_ui_text("+ 添加文件夹");
            let add_w = (r
                .measure_single_line_text_width(add_tr.as_ref(), 12.2, 600)
                .ceil()
                + 28.0)
                .clamp(104.0, 196.0);
            if ax > x0 && ax + add_w > row_limit {
                ax = if is_compact { x0 } else { tx };
                ay += 38.0;
            }
            self.draw_ipad_pill_btn(
                r,
                RectF::new(ax, ay, add_w, 32.0),
                "+ 添加文件夹",
                None,
                false,
                Some(UiAction::PickLocalFolder),
            );
            ax += add_w + 8.0;

            // Utility `重新扫描` (locale-measured width)
            let scan_lbl_tr = i18n::translate_ui_text("重新扫描");
            let scan_w = (r
                .measure_single_line_text_width(scan_lbl_tr.as_ref(), 12.4, 500)
                .ceil()
                + 44.0)
                .clamp(88.0, 168.0);
            if ax > x0 && ax + scan_w > row_limit {
                ax = if is_compact { x0 } else { tx };
                ay += 38.0;
            }
            let scan_r = RectF::new(ax, ay, scan_w, 32.0);
            let scan_hov = allow_hov && scan_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.fill_rounded_rect(
                scan_r,
                16.0,
                if scan_hov { Color::rgb(48, 48, 56) } else { Theme::BG_TERTIARY },
            );
            r.stroke_rounded_rect(scan_r, 16.0, Color::rgba(255, 255, 255, 0.10), 1.0);
            if self.local_scanning {
                r.draw_loading_spinner(
                    scan_r.x + 17.0,
                    scan_r.center_y(),
                    5.8,
                    self.spinner_phase,
                    Theme::SIGNAL_AMBER,
                );
            } else {
                r.draw_icon(
                    SfIcon::Refresh,
                    RectF::new(scan_r.x + 11.0, scan_r.y + 9.0, 14.0, 14.0),
                    Theme::TEXT_PRIMARY,
                );
            }
            r.draw_text(
                "重新扫描",
                RectF::new(scan_r.x + 29.0, scan_r.y, scan_r.w - 35.0, scan_r.h),
                12.4,
                500,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: scan_r,
                action: UiAction::RescanLocalLibrary,
            });
            ax += scan_w + 8.0;

            if self.local_has_missing_artwork() {
                let cov_lbl_tr = i18n::translate_ui_text("匹配封面");
                let cov_w = (r
                    .measure_single_line_text_width(cov_lbl_tr.as_ref(), 12.2, 600)
                    .ceil()
                    + 28.0)
                    .clamp(84.0, 168.0);
                if ax > x0 && ax + cov_w > row_limit {
                    ax = if is_compact { x0 } else { tx };
                    ay += 38.0;
                }
                self.draw_ipad_pill_btn(
                    r,
                    RectF::new(ax, ay, cov_w, 32.0),
                    "匹配封面",
                    None,
                    false,
                    Some(UiAction::RematchAllLocalCovers),
                );
            }
            y = (ay + 32.0).max(mosaic_r.bottom()) + 16.0;
        } else {
            y = mosaic_r.bottom() + 16.0;
        }

        // 2. Collapsible Opaque `#1A1A1F` Source & Lyrics Management Drawer (default closed!)
        if self.local_sources_panel_open {
            let sources_snap = self.settings.local_sources.clone();
            let lyr_dirs_snap = self.settings.lyrics_library_dirs.clone();
            let pad_x = 16.0f32;
            let pad_y = 14.0f32;
            let lbl_src_w = r
                .measure_single_line_text_width(i18n::translate_ui_text("音乐来源").as_ref(), 12.0, 600)
                .ceil();
            let lbl_lyr_w = r
                .measure_single_line_text_width(i18n::translate_ui_text("歌词库目录").as_ref(), 12.0, 600)
                .ceil();
            let lbl_w = (lbl_src_w.max(lbl_lyr_w) + 16.0).clamp(78.0, 132.0);
            let chip_area_x = x0 + pad_x + lbl_w;
            let chip_area_max_x = x0 + w - pad_x;
            let chip_h = 28.0f32;
            let chip_row_step = 34.0f32;

            // Pre-layout chips & footer so the opaque `#1A1A1F` drawer wraps cleanly with zero clipping
            let mut src_chips: Vec<(RectF, String, String)> = Vec::with_capacity(sources_snap.len());
            let mut cx_c = chip_area_x;
            let mut cy_c = y + pad_y;
            for src in &sources_snap {
                let chip_txt = format!("{} · {}", src.kind.label(), src.name);
                let chip_tr = i18n::translate_ui_text(&chip_txt);
                let chip_w = (r
                    .measure_single_line_text_width(chip_tr.as_ref(), 11.8, 500)
                    .ceil()
                    + 48.0)
                    .clamp(104.0, (chip_area_max_x - chip_area_x).max(120.0).min(310.0));
                if cx_c > chip_area_x && cx_c + chip_w > chip_area_max_x {
                    cx_c = chip_area_x;
                    cy_c += chip_row_step;
                }
                src_chips.push((RectF::new(cx_c, cy_c, chip_w, chip_h), chip_txt, src.id.clone()));
                cx_c += chip_w + 8.0;
            }
            let src_row_end = cy_c + chip_h;
            let div1_y = src_row_end + 10.0;

            let lyr_row_start = div1_y + 11.0;
            let mut lyr_chips: Vec<(RectF, String, String)> = Vec::with_capacity(lyr_dirs_snap.len());
            cx_c = chip_area_x;
            cy_c = lyr_row_start;
            for dir in &lyr_dirs_snap {
                let leaf = std::path::Path::new(dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(dir);
                let chip_txt = format!("歌词库 · {leaf}");
                let chip_tr = i18n::translate_ui_text(&chip_txt);
                let chip_w = (r
                    .measure_single_line_text_width(chip_tr.as_ref(), 11.8, 500)
                    .ceil()
                    + 48.0)
                    .clamp(108.0, (chip_area_max_x - chip_area_x).max(120.0).min(310.0));
                if cx_c > chip_area_x && cx_c + chip_w > chip_area_max_x {
                    cx_c = chip_area_x;
                    cy_c += chip_row_step;
                }
                lyr_chips.push((RectF::new(cx_c, cy_c, chip_w, chip_h), chip_txt, dir.clone()));
                cx_c += chip_w + 8.0;
            }
            let lyr_row_end = cy_c + chip_h;
            let div2_y = lyr_row_end + 10.0;

            let foot_start_y = div2_y + 11.0;
            let drawer_actions: [(&str, UiAction); 4] = [
                ("添加本地文件夹", UiAction::PickLocalFolder),
                ("添加歌词库目录", UiAction::PickLyricsLibraryDir),
                ("打开音频文件", UiAction::PickLocalAudioFiles),
                ("配置 NAS", UiAction::OpenSettingsForLocalNas),
            ];
            let mut foot_btns: Vec<(RectF, &str, UiAction)> = Vec::with_capacity(4);
            let mut fx = x0 + pad_x;
            let mut fy = foot_start_y;
            for (lbl, act) in drawer_actions {
                let lbl_tr = i18n::translate_ui_text(lbl);
                let bw = (r
                    .measure_single_line_text_width(lbl_tr.as_ref(), 12.2, 600)
                    .ceil()
                    + 28.0)
                    .clamp(84.0, 210.0);
                if fx > x0 + pad_x && fx + bw > chip_area_max_x {
                    fx = x0 + pad_x;
                    fy += 36.0;
                }
                foot_btns.push((RectF::new(fx, fy, bw, 30.0), lbl, act));
                fx += bw + 8.0;
            }
            let drawer_h = (fy + 30.0 + pad_y - y).max(120.0);
            let drawer_box = RectF::new(x0, y, w, drawer_h);

            // Opaque `#1A1A1F` container (never glass in content layer)
            r.fill_rounded_rect(drawer_box, 14.0, Theme::BG_ELEVATED);
            r.stroke_rounded_rect(drawer_box, 14.0, Theme::SEPARATOR, 1.0);

            // Sub-row A: 音乐来源
            r.draw_text(
                "音乐来源",
                RectF::new(x0 + pad_x, y + pad_y, lbl_w - 8.0, chip_h),
                12.0,
                600,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            if src_chips.is_empty() {
                r.draw_text(
                    "尚未添加音乐目录",
                    RectF::new(chip_area_x, y + pad_y, chip_area_max_x - chip_area_x, chip_h),
                    12.0,
                    400,
                    Theme::TEXT_MUTED,
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                for (chip_r, chip_txt, src_id) in src_chips {
                    r.fill_rounded_rect(chip_r, 14.0, Theme::BG_TERTIARY);
                    r.stroke_rounded_rect(chip_r, 14.0, Color::rgba(255, 255, 255, 0.10), 1.0);
                    r.draw_text(
                        &chip_txt,
                        RectF::new(chip_r.x + 12.0, chip_r.y, (chip_r.w - 44.0).max(24.0), chip_r.h),
                        11.8,
                        500,
                        Theme::TEXT_PRIMARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let rm_r = RectF::new(chip_r.right() - 26.0, chip_r.y + 2.0, 24.0, 24.0);
                    let rm_hov = allow_hov && rm_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.draw_text(
                        "×",
                        rm_r,
                        14.0,
                        600,
                        if rm_hov { Theme::ACCENT_RED } else { Theme::TEXT_SECONDARY },
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: rm_r,
                        action: UiAction::RemoveLocalSource(src_id),
                    });
                }
            }

            // Hairline divider A -> B
            r.fill_rect(
                RectF::new(x0 + pad_x, div1_y, (w - pad_x * 2.0).max(1.0), 1.0),
                Theme::SEPARATOR,
            );

            // Sub-row B: 歌词库目录
            r.draw_text(
                "歌词库目录",
                RectF::new(x0 + pad_x, lyr_row_start, lbl_w - 8.0, chip_h),
                12.0,
                600,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            if lyr_chips.is_empty() {
                r.draw_text(
                    "尚未添加歌词库目录",
                    RectF::new(
                        chip_area_x,
                        lyr_row_start,
                        chip_area_max_x - chip_area_x,
                        chip_h,
                    ),
                    12.0,
                    400,
                    Theme::TEXT_MUTED,
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                for (chip_r, chip_txt, dir) in lyr_chips {
                    r.fill_rounded_rect(chip_r, 14.0, Theme::BG_TERTIARY);
                    r.fill_rounded_rect(chip_r, 14.0, acc.with_alpha(0.14));
                    r.stroke_rounded_rect(chip_r, 14.0, acc.with_alpha(0.32), 1.0);
                    r.draw_text(
                        &chip_txt,
                        RectF::new(chip_r.x + 12.0, chip_r.y, (chip_r.w - 44.0).max(24.0), chip_r.h),
                        11.8,
                        500,
                        Theme::TEXT_PRIMARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let rm_r = RectF::new(chip_r.right() - 26.0, chip_r.y + 2.0, 24.0, 24.0);
                    let rm_hov = allow_hov && rm_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.draw_text(
                        "×",
                        rm_r,
                        14.0,
                        600,
                        if rm_hov { Theme::ACCENT_RED } else { Theme::TEXT_SECONDARY },
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: rm_r,
                        action: UiAction::RemoveLyricsLibraryDir(dir),
                    });
                }
            }

            // Hairline divider B -> Footer actions
            r.fill_rect(
                RectF::new(x0 + pad_x, div2_y, (w - pad_x * 2.0).max(1.0), 1.0),
                Theme::SEPARATOR,
            );
            for (br, lbl, act) in foot_btns {
                self.draw_ipad_pill_btn(r, br, lbl, None, false, Some(act));
            }
            y = drawer_box.bottom() + 16.0;
        }

        // 3. 5-Segment Sub-Tab Bar (歌曲 / 专辑 / 艺人 / 文件夹 / 歌单) + Live Inline Search Row
        let mut max_seg_w = 56.0f32;
        for lbl in ["歌曲", "专辑", "艺人", "文件夹", "歌单"] {
            let tr = i18n::translate_ui_text(lbl);
            let sw = r.measure_single_line_text_width(tr.as_ref(), 12.6, 600).ceil() + 20.0;
            if sw > max_seg_w {
                max_seg_w = sw;
            }
        }
        let ideal_tab_w = (max_seg_w * 5.0 + 8.0).clamp(300.0, 480.0);
        let tab_w = if is_compact {
            w.min(460.0)
        } else {
            ideal_tab_w.min((w - 196.0).max(300.0))
        };
        let tab_items: [(&str, bool, UiAction); 5] = [
            (
                "歌曲",
                self.local_music_subtab == LocalMusicSubTab::Songs,
                UiAction::SetLocalMusicSubTab(LocalMusicSubTab::Songs),
            ),
            (
                "专辑",
                self.local_music_subtab == LocalMusicSubTab::Albums,
                UiAction::SetLocalMusicSubTab(LocalMusicSubTab::Albums),
            ),
            (
                "艺人",
                self.local_music_subtab == LocalMusicSubTab::Artists,
                UiAction::SetLocalMusicSubTab(LocalMusicSubTab::Artists),
            ),
            (
                "文件夹",
                self.local_music_subtab == LocalMusicSubTab::Folders,
                UiAction::SetLocalMusicSubTab(LocalMusicSubTab::Folders),
            ),
            (
                "歌单",
                self.local_music_subtab == LocalMusicSubTab::Playlists,
                UiAction::SetLocalMusicSubTab(LocalMusicSubTab::Playlists),
            ),
        ];
        self.draw_ipad_segmented(r, RectF::new(x0, y, tab_w, 34.0), tab_items, 12.6, false);

        let filter_r = if !is_compact && tab_w + 16.0 + 180.0 <= w {
            let filter_w = (w - tab_w - 16.0).clamp(180.0, 300.0);
            RectF::new(x0 + w - filter_w, y, filter_w, 34.0)
        } else {
            y += 42.0;
            RectF::new(x0, y, w, 34.0)
        };
        self.local_filter_rect = filter_r;
        let filter_hov = allow_hov && filter_r.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.fill_rounded_rect(
            filter_r,
            10.0,
            if self.local_filter_focused || filter_hov {
                Theme::BG_TERTIARY
            } else {
                Theme::BG_ELEVATED
            },
        );
        r.stroke_rounded_rect(
            filter_r,
            10.0,
            if self.local_filter_focused {
                acc
            } else {
                Color::rgba(255, 255, 255, 0.12)
            },
            if self.local_filter_focused { 1.4 } else { 1.0 },
        );
        r.draw_icon(
            SfIcon::Search,
            RectF::new(filter_r.x + 11.0, filter_r.y + 10.0, 14.0, 14.0),
            Theme::TEXT_SECONDARY,
        );
        let placeholder = match self.local_music_subtab {
            LocalMusicSubTab::Songs => "筛选本地歌曲、艺人或专辑...",
            LocalMusicSubTab::Albums => "筛选本地专辑...",
            LocalMusicSubTab::Artists => "筛选本地艺人...",
            LocalMusicSubTab::Folders => "筛选本地文件夹...",
            LocalMusicSubTab::Playlists => "筛选本地歌单...",
        };
        let has_q = !self.local_filter_query.is_empty();
        let filter_txt = if !has_q {
            if self.local_filter_focused {
                "|".to_string()
            } else {
                placeholder.to_string()
            }
        } else if self.local_filter_focused {
            format!("{}|", self.local_filter_query)
        } else {
            self.local_filter_query.clone()
        };
        r.draw_text(
            &filter_txt,
            RectF::new(
                filter_r.x + 31.0,
                filter_r.y,
                (filter_r.w - if has_q { 62.0 } else { 40.0 }).max(40.0),
                filter_r.h,
            ),
            12.6,
            if has_q { 500 } else { 400 },
            if has_q { Theme::TEXT_PRIMARY } else { Theme::TEXT_SECONDARY },
            TextAlign::Left,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: filter_r,
            action: UiAction::FocusLocalFilter,
        });
        if has_q {
            let clr_r = RectF::new(filter_r.right() - 31.0, filter_r.y + 3.0, 28.0, 28.0);
            let clr_hov = allow_hov && clr_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            if clr_hov {
                r.fill_rounded_rect(clr_r, 14.0, Color::rgba(255, 255, 255, 0.10));
            }
            r.draw_text(
                "×",
                clr_r,
                14.5,
                600,
                if clr_hov { Theme::TEXT_PRIMARY } else { Theme::TEXT_SECONDARY },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: clr_r,
                action: UiAction::ClearLocalFilter,
            });
        }

        y += 46.0;

        // 4. Content body
        if !has_library {
            if self.local_scanning {
                return self.draw_skeleton_track_rows(r, x0, y, w, 10);
            }
            return self.draw_local_nas_empty_prompt(r, x0, y, w);
        }

        let draw_filtered_empty = |this: &mut Self, r: &mut D2DRenderer, msg: &str, y0: f32| -> f32 {
            r.draw_text(
                msg,
                RectF::new(x0, y0 + 16.0, w, 26.0),
                14.5,
                500,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            if !this.local_filter_query.trim().is_empty() {
                this.draw_ipad_pill_btn(
                    r,
                    RectF::new(x0, y0 + 50.0, 96.0, 30.0),
                    "清除筛选",
                    None,
                    false,
                    Some(UiAction::ClearLocalFilter),
                );
                return y0 + 96.0;
            }
            y0 + 72.0
        };

        match self.local_music_subtab {
            LocalMusicSubTab::Songs => {
                let songs = self.filtered_local_songs_arc();
                if has_q {
                    r.draw_text(
                        &format!("匹配 {} 项", songs.len()),
                        RectF::new(x0, y - 8.0, w, 20.0),
                        11.8,
                        500,
                        Theme::TEXT_SECONDARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    y += 18.0;
                }
                if songs.is_empty() {
                    return draw_filtered_empty(self, r, "未找到匹配的本地歌曲", y);
                }
                self.draw_tracklist_rows(r, x0, y, w, &songs, TrackListSource::LocalMusicSongs)
            }
            LocalMusicSubTab::Albums => {
                let cards = self.filtered_local_cards_arc(LocalMusicSubTab::Albums, &self.local_albums);
                if has_q {
                    r.draw_text(
                        &format!("匹配 {} 项", cards.len()),
                        RectF::new(x0, y - 8.0, w, 20.0),
                        11.8,
                        500,
                        Theme::TEXT_SECONDARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    y += 18.0;
                }
                if cards.is_empty() {
                    return draw_filtered_empty(self, r, "未找到匹配的本地专辑", y);
                }
                self.draw_media_card_grid(r, x0, y, w, &cards)
            }
            LocalMusicSubTab::Artists => {
                let cards = self.filtered_local_cards_arc(LocalMusicSubTab::Artists, &self.local_artists);
                if has_q {
                    r.draw_text(
                        &format!("匹配 {} 项", cards.len()),
                        RectF::new(x0, y - 8.0, w, 20.0),
                        11.8,
                        500,
                        Theme::TEXT_SECONDARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    y += 18.0;
                }
                if cards.is_empty() {
                    return draw_filtered_empty(self, r, "未找到匹配的本地艺人", y);
                }
                self.draw_media_card_grid(r, x0, y, w, &cards)
            }
            LocalMusicSubTab::Folders => {
                let cards = self.filtered_local_cards_arc(LocalMusicSubTab::Folders, &self.local_folders);
                if has_q {
                    r.draw_text(
                        &format!("匹配 {} 项", cards.len()),
                        RectF::new(x0, y - 8.0, w, 20.0),
                        11.8,
                        500,
                        Theme::TEXT_SECONDARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    y += 18.0;
                }
                if cards.is_empty() {
                    return draw_filtered_empty(self, r, "未找到匹配的本地文件夹", y);
                }
                self.draw_media_card_grid(r, x0, y, w, &cards)
            }
            LocalMusicSubTab::Playlists => {
                let cards =
                    self.filtered_local_cards_arc(LocalMusicSubTab::Playlists, &self.local_playlists);
                if has_q {
                    r.draw_text(
                        &format!("匹配 {} 项", cards.len()),
                        RectF::new(x0, y - 8.0, w, 20.0),
                        11.8,
                        500,
                        Theme::TEXT_SECONDARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    y += 18.0;
                }
                if cards.is_empty() {
                    let msg = if self.local_playlists.is_empty() && !has_q {
                        "暂无本地歌单"
                    } else {
                        "未找到匹配的本地歌单"
                    };
                    return draw_filtered_empty(self, r, msg, y);
                }
                self.draw_media_card_grid(r, x0, y, w, &cards)
            }
        }
    }

    pub(in crate::app_ui) fn draw_local_nas_empty_prompt(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let card_w = w.min(680.0);
        let pad = 28.0f32;
        let acc = PlaybackBackend::Local.accent_color();
        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;

        let actions: [(&str, f32, bool, UiAction); 4] = [
            ("添加本地文件夹", 132.0, true, UiAction::PickLocalFolder),
            ("添加歌词库目录", 126.0, false, UiAction::PickLyricsLibraryDir),
            ("打开音频文件", 110.0, false, UiAction::PickLocalAudioFiles),
            ("配置 NAS 源", 104.0, false, UiAction::OpenSettingsForLocalNas),
        ];
        let mut bx = x0 + pad;
        let mut by = y + 12.0 + pad + 82.0;
        let max_bx = x0 + card_w - pad;
        let mut placed: Vec<(RectF, &str, bool, UiAction)> = Vec::with_capacity(4);
        for (lbl, bw, primary, act) in actions {
            if bx > x0 + pad && bx + bw > max_bx {
                bx = x0 + pad;
                by += 42.0;
            }
            placed.push((RectF::new(bx, by, bw, 34.0), lbl, primary, act));
            bx += bw + 10.0;
        }
        let card_h = (by + 34.0 + pad - (y + 12.0)).max(176.0);
        let card = RectF::new(x0, y + 12.0, card_w, card_h);

        r.fill_rounded_rect(card, 18.0, Theme::BG_ELEVATED);
        r.stroke_rounded_rect(card, 18.0, acc.with_alpha(0.28), 1.0);

        let badge = RectF::new(card.x + pad, card.y + pad, 56.0, 56.0);
        r.fill_rounded_rect(badge, 14.0, acc.with_alpha(0.16));
        r.stroke_rounded_rect(badge, 14.0, acc.with_alpha(0.32), 1.0);
        r.draw_icon(SfIcon::Folder, badge.inset(14.0, 14.0), acc);

        let text_x = badge.right() + 18.0;
        let text_w = (card.right() - pad - text_x).max(140.0);
        r.draw_text(
            "构建你的本地与 NAS 音乐库",
            RectF::new(text_x, card.y + pad, text_w, 26.0),
            18.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            "FLAC / ALAC / WAV / MP3 / AAC / OPUS · 支持 SMB / WebDAV / Subsonic 与拖放导入",
            RectF::new(text_x, card.y + pad + 30.0, text_w, 40.0),
            13.2,
            400,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            false,
            true,
        );

        for (br, lbl, primary, act) in placed {
            if primary {
                let hov = allow_hov && br.contains(self.mouse_pos.0, self.mouse_pos.1);
                let bg = if hov && self.mouse_down {
                    Color::rgba(255, 255, 255, 0.80)
                } else if hov {
                    Color::rgba(255, 255, 255, 0.92)
                } else {
                    Theme::HERO_PLAY_BG
                };
                r.fill_rounded_rect(br, 10.0, bg);
                r.draw_text(
                    lbl,
                    br,
                    12.8,
                    700,
                    Theme::HERO_PLAY_FG,
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: br,
                    action: act,
                });
            } else {
                self.draw_ipad_pill_btn(r, br, lbl, None, false, Some(act));
            }
        }
        card.bottom() + 24.0
    }

    pub(in crate::app_ui) fn draw_spotify_empty_prompt(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let card = RectF::new(x0, y + 12.0, w.min(640.0), 150.0);
        let acc = PlaybackBackend::Spotify.accent_color();
        r.fill_rounded_rect(card, 16.0, Theme::BG_ELEVATED);
        r.stroke_rounded_rect(card, 16.0, acc.with_alpha(0.35), 1.0);
        r.draw_text(
            "连接 Spotify 账号",
            RectF::new(card.x + 22.0, card.y + 18.0, card.w - 44.0, 26.0),
            17.5,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            "点击下方按钮打开内置 Edge Spotify 网页窗口并登录，或粘贴授权令牌 / sp_dc Cookie，即可同步你的歌单、收藏歌曲、听歌记录与完整曲库播放。",
            RectF::new(card.x + 22.0, card.y + 50.0, card.w - 44.0, 40.0),
            12.8,
            400,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            false,
            true,
        );
        let mut bx = card.x + 22.0;
        let by = card.bottom() - 46.0;
        for (lbl, bw, tint, act) in [
            ("打开 Spotify 登录窗口", 162.0f32, Some(acc), UiAction::StartSpotifyLogin),
            ("粘贴令牌 / sp_dc", 122.0, None, UiAction::PasteSpotifyToken),
            ("前往设置", 92.0, None, UiAction::Navigate(PageRoute::Settings)),
        ] {
            let br = RectF::new(bx, by, bw, 32.0);
            self.draw_ipad_pill_btn(r, br, lbl, tint, false, Some(act));
            bx += bw + 10.0;
        }
        card.bottom() + 24.0
    }

    pub(in crate::app_ui) fn draw_connect_account_prompt(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let card = RectF::new(x0, y + 12.0, w.min(560.0), 140.0);
        r.fill_rounded_rect(card, 14.0, Theme::BG_ELEVATED);
        r.stroke_rounded_rect(card, 14.0, Theme::SEPARATOR, 1.0);
        r.draw_text(
            "连接个人资料库",
            RectF::new(card.x + 22.0, card.y + 18.0, card.w - 44.0, 24.0),
            16.5,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            "播放已自动读取桌面版 Apple Music 登录状态；如需加载云端歌单与收藏，可直接按 Ctrl+V 或点击下方粘贴 Media-User-Token。",
            RectF::new(card.x + 22.0, card.y + 46.0, card.w - 44.0, 40.0),
            12.8,
            400,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            false,
            true,
        );
        let paste_btn = RectF::new(card.x + 22.0, card.bottom() - 40.0, 146.0, 30.0);
        let phov = paste_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            paste_btn,
            15.0,
            GlassBtnVariant::Tinted(Theme::ACCENT_RED),
            phov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        r.draw_text(
            "直接粘贴 Token",
            paste_btn,
            13.0,
            600,
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: paste_btn,
            action: UiAction::PasteUserToken,
        });

        let btn = RectF::new(paste_btn.right() + 10.0, card.bottom() - 40.0, 112.0, 30.0);
        let bhov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            btn,
            15.0,
            GlassBtnVariant::Regular,
            bhov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        r.draw_text(
            "前往设置",
            btn,
            13.0,
            500,
            Theme::TEXT_PRIMARY,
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

    pub(in crate::app_ui) fn draw_search_page(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let trimmed = self.search_query.trim().to_string();
        let hdr = if trimmed.is_empty() {
            self.settings.playback_backend.search_placeholder().to_string()
        } else {
            format!("“{}” 的搜索结果", trimmed)
        };
        r.draw_text(
            &hdr,
            RectF::new(x0, y, (w - 150.0).max(200.0), 36.0),
            26.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );
        if self.search_loading && !trimmed.is_empty() {
            let sp_cx = x0 + w - 102.0;
            let sp_cy = y + 18.0;
            r.draw_loading_spinner(
                sp_cx,
                sp_cy,
                7.5,
                self.spinner_phase,
                Theme::ACCENT_RED,
            );
            r.draw_text(
                "搜索中...",
                RectF::new(sp_cx + 14.0, y + 6.0, 86.0, 24.0),
                12.8,
                500,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
        }
        y += 44.0;

        // Ultra-fast flat iPadOS capsule filter tabs (zero heavy Liquid Glass refraction passes!)
        let filter_specs: [(&str, Option<usize>); 5] = [
            ("热门结果", None),
            ("歌曲", (!self.search_songs.is_empty()).then_some(self.search_songs.len())),
            ("艺人", (!self.search_artists.is_empty()).then_some(self.search_artists.len())),
            ("专辑", (!self.search_albums.is_empty()).then_some(self.search_albums.len())),
            ("播放列表", (!self.search_playlists.is_empty()).then_some(self.search_playlists.len())),
        ];
        let mut fx = x0;
        for (i, (label, cnt_opt)) in filter_specs.iter().enumerate() {
            let sel = self.search_filter == (i as u8);
            let txt = match cnt_opt {
                Some(n) => format!("{label} {n}"),
                None => (*label).to_string(),
            };
            let pill_w = (txt.chars().count() as f32 * 10.5 + 32.0).clamp(78.0, 128.0);
            let pill = RectF::new(fx, y, pill_w, 30.0);
            let hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
                && pill.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("srch_pill", label), hov);
            let bg = if sel {
                Theme::ACCENT_RED
            } else {
                Color::rgba(255, 255, 255, 0.065 + 0.055 * hov_t)
            };
            r.fill_rounded_rect(pill, 15.0, bg);
            if !sel {
                r.stroke_rounded_rect(
                    pill,
                    15.0,
                    Color::rgba(255, 255, 255, 0.08 + 0.08 * hov_t),
                    0.9,
                );
            }
            r.draw_text(
                &txt,
                pill,
                12.8,
                if sel { 600 } else { 500 },
                Theme::TEXT_PRIMARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: pill,
                action: UiAction::SetSearchFilter(i as u8),
            });
            fx += pill_w + 8.0;
        }
        y += 44.0;

        if trimmed.is_empty() {
            let empty_hint = match self.settings.playback_backend {
                PlaybackBackend::Bilibili => {
                    "输入关键词搜索 B 站音频，或直接粘贴 BV 号 / b23.tv / 收藏夹 / UP 主链接（Ctrl+F 聚焦，回车自动打开分 P 列表）。"
                }
                PlaybackBackend::Local => {
                    "在左侧搜索栏输入本地与 NAS 曲库中的歌曲、专辑、艺人或目录名称（Ctrl+F 快捷聚焦）。"
                }
                PlaybackBackend::Spotify => {
                    "输入关键词搜索 Spotify 歌曲、专辑、艺人，或直接粘贴 open.spotify.com / spotify: 链接（回车直达详情页）。"
                }
                _ => {
                    "在左侧搜索栏输入歌曲、艺人、专辑或歌单名称（Ctrl+F 快捷聚焦，支持中文输入法与 Ctrl+V 粘贴）。"
                }
            };
            r.draw_text(
                empty_hint,
                RectF::new(x0, y + 8.0, w, 26.0),
                14.0,
                400,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            y += 46.0;

            if !self.search_recent_queries.is_empty() {
                r.draw_text(
                    "最近搜索",
                    RectF::new(x0, y, 160.0, 24.0),
                    16.0,
                    700,
                    Theme::TEXT_PRIMARY,
                    TextAlign::Left,
                    true,
                    false,
                );
                let clr_r = RectF::new(x0 + w - 64.0, y, 64.0, 24.0);
                let clr_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
                    && clr_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                r.draw_text(
                    "清除",
                    clr_r,
                    13.0,
                    500,
                    if clr_hov { Theme::TEXT_PRIMARY } else { Theme::ACCENT_RED },
                    TextAlign::Right,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: clr_r,
                    action: UiAction::ClearRecentSearches,
                });
                y += 32.0;

                let recent = self.search_recent_queries.clone();
                let mut rx = x0;
                let mut ry = y;
                for q in recent {
                    let chip_w = (q.chars().count() as f32 * 11.5 + 28.0).clamp(64.0, 240.0);
                    if rx + chip_w > x0 + w && rx > x0 {
                        rx = x0;
                        ry += 36.0;
                    }
                    let chip = RectF::new(rx, ry, chip_w, 29.0);
                    let hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
                        && chip.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let hov_t = self.eval_hover_alpha(fnv1a_hover_key("srch_rec", &q), hov);
                    r.fill_rounded_rect(
                        chip,
                        14.5,
                        Color::rgba(255, 255, 255, 0.07 + 0.06 * hov_t),
                    );
                    r.stroke_rounded_rect(chip, 14.5, Color::rgba(255, 255, 255, 0.10), 0.9);
                    r.draw_text(
                        &q,
                        chip.inset(10.0, 0.0),
                        12.8,
                        500,
                        Theme::TEXT_PRIMARY,
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: chip,
                        action: UiAction::RunSearchQuery(q),
                    });
                    rx += chip_w + 8.0;
                }
                y = ry + 48.0;
            }
            return y + 20.0;
        }

        // Instant 0ms Local Library Matches (shown immediately while online search loads or alongside Overview!)
        if self.search_filter == 0
            && (!self.search_local_cards.is_empty() || !self.search_local_songs.is_empty())
        {
            r.draw_text(
                "来自你的资料库",
                RectF::new(x0, y, w, 26.0),
                17.5,
                700,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            y += 32.0;
            if !self.search_local_songs.is_empty() {
                let ls = std::mem::take(&mut self.search_local_songs);
                y = self.draw_tracklist_rows(r, x0, y, w, &ls, TrackListSource::SearchLocalSongs);
                self.search_local_songs = ls;
                y += 12.0;
            }
            if !self.search_local_cards.is_empty() {
                let lc = std::mem::take(&mut self.search_local_cards);
                y = self.draw_media_card_grid(r, x0, y, w, &lc);
                self.search_local_cards = lc;
                y += 18.0;
            }
        }

        let has_remote = !self.search_songs.is_empty()
            || !self.search_artists.is_empty()
            || !self.search_albums.is_empty()
            || !self.search_playlists.is_empty();

        if self.search_loading && !has_remote {
            y = self.draw_skeleton_track_rows(r, x0, y, w, 5);
            y += 10.0;
            y = self.draw_skeleton_card_grid(r, x0, y, w, 1);
            return y + 24.0;
        }

        if let Some(err) = self.search_error.clone() {
            if !has_remote {
                let card = RectF::new(x0, y + 6.0, w.min(560.0), 86.0);
                r.fill_rounded_rect(card, 12.0, Color::rgba(255, 255, 255, 0.05));
                r.stroke_rounded_rect(card, 12.0, Color::rgba(255, 255, 255, 0.09), 1.0);
                r.draw_text(
                    &format!("搜索请求失败：{err}"),
                    RectF::new(card.x + 16.0, card.y + 14.0, card.w - 32.0, 22.0),
                    13.5,
                    500,
                    Theme::TEXT_PRIMARY,
                    TextAlign::Left,
                    true,
                    false,
                );
                let retry_btn = RectF::new(card.x + 16.0, card.y + 44.0, 84.0, 28.0);
                r.fill_rounded_rect(retry_btn, 14.0, Theme::ACCENT_RED);
                r.draw_text(
                    "重试",
                    retry_btn,
                    12.8,
                    600,
                    Theme::TEXT_PRIMARY,
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: retry_btn,
                    action: UiAction::RefreshCurrentView,
                });
                return card.bottom() + 28.0;
            }
        }

        if !self.search_loading
            && !has_remote
            && self.search_local_cards.is_empty()
            && self.search_local_songs.is_empty()
            && self.last_search_typed.is_none()
        {
            r.draw_text(
                &format!("未找到与 “{trimmed}” 相关的结果，请尝试更换关键词。"),
                RectF::new(x0, y + 14.0, w, 28.0),
                14.2,
                400,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
            return y + 72.0;
        }

        // Section helper for Overview "查看全部 ›" links
        let draw_section_hdr = |r: &mut D2DRenderer,
                                    hit_regions: &mut Vec<HitRegion>,
                                    title: &str,
                                    total_n: usize,
                                    overview_cap: usize,
                                    target_filter: u8,
                                    cur_filter: u8,
                                    sy: f32| {
            r.draw_text(
                title,
                RectF::new(x0, sy, (w - 110.0).max(160.0), 26.0),
                18.0,
                700,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            if cur_filter == 0 && total_n > overview_cap {
                let more_r = RectF::new(x0 + w - 96.0, sy + 2.0, 96.0, 24.0);
                r.draw_text(
                    &format!("查看全部 ({total_n}) ›"),
                    more_r,
                    12.6,
                    500,
                    Theme::ACCENT_RED,
                    TextAlign::Right,
                    true,
                    false,
                );
                hit_regions.push(HitRegion {
                    rect: more_r,
                    action: UiAction::SetSearchFilter(target_filter),
                });
            }
        };

        if (self.search_filter == 0 || self.search_filter == 1) && !self.search_songs.is_empty() {
            let total_s = self.search_songs.len();
            let cur_f = self.search_filter;
            draw_section_hdr(r, &mut self.hit_regions, "歌曲", total_s, 5, 1, cur_f, y);
            y += 32.0;
            let s = std::mem::take(&mut self.search_songs);
            let lim = if self.search_filter == 0 {
                s.len().min(5)
            } else {
                s.len()
            };
            y = self.draw_tracklist_rows(r, x0, y, w, &s[..lim], TrackListSource::SearchSongs);
            self.search_songs = s;
            y += 22.0;
        }

        if (self.search_filter == 0 || self.search_filter == 2) && !self.search_artists.is_empty() {
            let total_ar = self.search_artists.len();
            let cur_f = self.search_filter;
            draw_section_hdr(r, &mut self.hit_regions, "艺人", total_ar, 6, 2, cur_f, y);
            y += 32.0;
            let ar = std::mem::take(&mut self.search_artists);
            let lim = if self.search_filter == 0 {
                ar.len().min(6)
            } else {
                ar.len()
            };
            y = self.draw_media_card_grid(r, x0, y, w, &ar[..lim]);
            self.search_artists = ar;
            y += 22.0;
        }

        if (self.search_filter == 0 || self.search_filter == 3) && !self.search_albums.is_empty() {
            let total_al = self.search_albums.len();
            let cur_f = self.search_filter;
            draw_section_hdr(r, &mut self.hit_regions, "专辑", total_al, 6, 3, cur_f, y);
            y += 32.0;
            let a = std::mem::take(&mut self.search_albums);
            let lim = if self.search_filter == 0 {
                a.len().min(6)
            } else {
                a.len()
            };
            y = self.draw_media_card_grid(r, x0, y, w, &a[..lim]);
            self.search_albums = a;
            y += 22.0;
        }

        if (self.search_filter == 0 || self.search_filter == 4) && !self.search_playlists.is_empty()
        {
            let total_pl = self.search_playlists.len();
            let cur_f = self.search_filter;
            draw_section_hdr(r, &mut self.hit_regions, "播放列表", total_pl, 6, 4, cur_f, y);
            y += 32.0;
            let p = std::mem::take(&mut self.search_playlists);
            let lim = if self.search_filter == 0 {
                p.len().min(6)
            } else {
                p.len()
            };
            y = self.draw_media_card_grid(r, x0, y, w, &p[..lim]);
            self.search_playlists = p;
        }

        y
    }

    pub(in crate::app_ui) fn draw_downloads_page(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let pending_cnt = self.pending_am_sync_count();
        r.draw_text(
            "已下载",
            RectF::new(x0, y, 160.0, 38.0),
            28.0,
            700,
            Theme::TEXT_PRIMARY,
            TextAlign::Left,
            true,
            false,
        );

        let open_btn = RectF::new(x0 + w - 114.0, y + 4.0, 114.0, 30.0);
        let open_hov = open_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            open_btn,
            15.0,
            GlassBtnVariant::Regular,
            open_hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        r.draw_text(
            "打开本地目录",
            open_btn,
            12.4,
            500,
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: open_btn,
            action: UiAction::OpenDownloadsFolder,
        });

        let mut left_cursor = open_btn.x;

        if self.am_sync_running {
            let cancel_w = 84.0;
            let cancel_btn = RectF::new(left_cursor - cancel_w - 8.0, y + 4.0, cancel_w, 30.0);
            let cancel_hov = cancel_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                cancel_btn,
                15.0,
                GlassBtnVariant::Tinted(Theme::ACCENT_RED),
                cancel_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_text(
                "取消同步",
                cancel_btn,
                12.1,
                600,
                Theme::TEXT_PRIMARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: cancel_btn,
                action: UiAction::CancelAmLibrarySync,
            });
            left_cursor = cancel_btn.x;
        }

        // Dedicated 「同步资料库」 button on the Downloads page (wakes Apple Music, auto-syncs & verifies!)
        let sync_w = if self.am_sync_running {
            132.0
        } else if pending_cnt > 0 {
            138.0
        } else {
            116.0
        };
        let sync_btn = RectF::new(left_cursor - sync_w - 8.0, y + 4.0, sync_w, 30.0);
        let sync_hov = sync_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            sync_btn,
            15.0,
            if self.am_sync_running {
                GlassBtnVariant::Tinted(Theme::SIGNAL_AMBER)
            } else if pending_cnt > 0 {
                GlassBtnVariant::Tinted(Theme::ACCENT_RED)
            } else {
                GlassBtnVariant::Regular
            },
            sync_hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        if self.am_sync_running {
            r.draw_loading_spinner(
                sync_btn.x + 16.0,
                sync_btn.center_y(),
                5.8,
                self.spinner_phase,
                Theme::TEXT_PRIMARY,
            );
        } else {
            r.draw_icon(
                SfIcon::UploadCloud,
                RectF::new(sync_btn.x + 10.0, sync_btn.y + 7.5, 15.0, 15.0),
                Theme::TEXT_PRIMARY,
            );
        }
        let sync_lbl = if self.am_sync_running {
            "同步验证中...".to_string()
        } else if pending_cnt > 0 {
            format!("同步资料库 ({pending_cnt})")
        } else {
            "同步资料库".to_string()
        };
        r.draw_text(
            &sync_lbl,
            RectF::new(sync_btn.x + 26.0, sync_btn.y, sync_btn.w - 32.0, sync_btn.h),
            12.3,
            if pending_cnt > 0 || self.am_sync_running { 600 } else { 500 },
            Theme::TEXT_PRIMARY,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: sync_btn,
            action: UiAction::SyncAmLibraryAndVerify { playlist_id: None },
        });

        left_cursor = sync_btn.x;
        if left_cursor - x0 >= 220.0 {
            let pause_btn = RectF::new(left_cursor - 108.0, y + 4.0, 100.0, 30.0);
            let pause_hov = pause_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                pause_btn,
                15.0,
                if self.downloads_paused {
                    GlassBtnVariant::Tinted(Theme::SIGNAL_AMBER)
                } else {
                    GlassBtnVariant::Regular
                },
                pause_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_text(
                if self.downloads_paused {
                    "恢复下载队列"
                } else {
                    "暂停下载队列"
                },
                pause_btn,
                12.2,
                500,
                Theme::TEXT_PRIMARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: pause_btn,
                action: UiAction::TogglePauseDownloads(!self.downloads_paused),
            });
            left_cursor = pause_btn.x;
        }

        if left_cursor - x0 >= 282.0 {
            let up_btn = RectF::new(left_cursor - 160.0, y + 4.0, 152.0, 30.0);
            let up_hov = up_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                up_btn,
                15.0,
                if self.local_am_upload_running {
                    GlassBtnVariant::Tinted(Theme::SIGNAL_AMBER)
                } else {
                    GlassBtnVariant::Regular
                },
                up_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_icon(
                SfIcon::UploadCloud,
                RectF::new(up_btn.x + 10.0, up_btn.y + 7.5, 15.0, 15.0),
                Theme::TEXT_PRIMARY,
            );
            r.draw_text(
                if self.local_am_upload_running {
                    "上传转码中..."
                } else {
                    "上传本地音频 (实验性)"
                },
                RectF::new(up_btn.x + 26.0, up_btn.y, up_btn.w - 32.0, up_btn.h),
                11.8,
                500,
                Theme::TEXT_PRIMARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: up_btn,
                action: UiAction::UploadLocalFilesToAmLibrary,
            });
        }

        y += 46.0;
        let mb = (self.downloads_info.total_bytes as f64) / (1024.0 * 1024.0);
        let summary = format!(
            "共 {} 项离线音频缓存 · 占用 {:.1} MB · 待同步 Apple Music：{} 首 · 路径：{}",
            self.downloads_info.items.len(),
            mb,
            pending_cnt,
            if self.downloads_info.media_folder.is_empty() {
                "默认媒体目录"
            } else {
                &self.downloads_info.media_folder
            }
        );
        r.draw_text(
            &summary,
            RectF::new(x0, y, w, 22.0),
            12.8,
            400,
            Theme::TEXT_SECONDARY,
            TextAlign::Left,
            true,
            false,
        );
        y += 30.0;

        // Pending Apple Music Sync Ledger Card (displays ALL unreconciled tracks with frustum culling — no silent cap!)
        let pending_entries: Vec<am_import::AmPendingSyncEntry> = self
            .am_pending_sync
            .iter()
            .filter(|e| e.status != am_import::AmSyncVerifyStatus::VerifiedSynced)
            .cloned()
            .collect();
        if !pending_entries.is_empty()
            || pending_cnt > 0
            || self.am_sync_running
            || self.am_sync_last_report.is_some()
        {
            let status_line_h = if self.am_sync_status_text.is_some()
                || self.am_sync_last_report.is_some()
            {
                24.0
            } else {
                0.0
            };
            let row_stride = 52.0f32;
            let rows_h = (pending_entries.len() as f32) * row_stride;
            let extra_hint_h = if pending_entries.is_empty() && pending_cnt > 0 {
                34.0
            } else {
                0.0
            };
            let card_h = 46.0 + status_line_h + rows_h + extra_hint_h + 12.0;
            let card = RectF::new(x0, y, w, card_h);
            r.fill_rounded_rect(card, 14.0, Color::rgba(250, 45, 72, 0.08));
            r.stroke_rounded_rect(card, 14.0, Theme::ACCENT_RED.with_alpha(0.32), 1.0);

            let mut cy = card.y + 12.0;
            // Small red status dot + title
            if pending_cnt > 0 {
                r.fill_circle(card.x + 20.0, cy + 12.0, 4.0, Theme::ACCENT_RED);
            }
            let sec_title = if pending_cnt > 0 {
                format!("多源上传资料库 (实验性) · 待同步 {pending_cnt} 首")
            } else {
                "Apple Music 资料库同步状态 (实验性)".to_string()
            };
            r.draw_text(
                &sec_title,
                RectF::new(
                    card.x + if pending_cnt > 0 { 32.0 } else { 16.0 },
                    cy,
                    card.w - 170.0,
                    24.0,
                ),
                14.5,
                700,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            let dir_btn = RectF::new(card.right() - 122.0, cy, 108.0, 24.0);
            let dir_hov = dir_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                dir_btn,
                12.0,
                GlassBtnVariant::Regular,
                dir_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_text(
                "打开导入目录",
                dir_btn,
                11.4,
                500,
                Theme::TEXT_SECONDARY,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: dir_btn,
                action: UiAction::OpenAmAutoAddFolder,
            });
            cy += 30.0;

            if let Some(ref prog) = self.am_sync_status_text {
                r.draw_text(
                    prog,
                    RectF::new(card.x + 16.0, cy, card.w - 32.0, 20.0),
                    12.2,
                    500,
                    Theme::SIGNAL_AMBER,
                    TextAlign::Left,
                    true,
                    false,
                );
                cy += 24.0;
            } else if let Some((ref rep, ok)) = self.am_sync_last_report {
                r.draw_text(
                    rep,
                    RectF::new(card.x + 16.0, cy, card.w - 32.0, 20.0),
                    12.2,
                    500,
                    if ok { Theme::SIGNAL_GREEN } else { Theme::ACCENT_RED },
                    TextAlign::Left,
                    true,
                    false,
                );
                cy += 24.0;
            }

            if pending_entries.is_empty() && pending_cnt > 0 {
                r.draw_text(
                    "检测到 Apple Music 自动导入目录中有待导入的音频文件，点击右上角「同步资料库」即可唤起 Apple Music 导入并验证。",
                    RectF::new(card.x + 16.0, cy + 4.0, card.w - 32.0, 24.0),
                    12.3,
                    400,
                    Theme::TEXT_SECONDARY,
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                let view_h = r.logical_height();
                let show_row_actions = !self.am_sync_running && w >= 460.0;
                for ent in &pending_entries {
                    if cy + 46.0 < -60.0 || cy > view_h + 80.0 {
                        cy += row_stride;
                        continue;
                    }
                    let prow = RectF::new(card.x + 12.0, cy, card.w - 24.0, 46.0);
                    let phov = prow.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.fill_rounded_rect(
                        prow,
                        9.0,
                        if phov { Theme::ROW_HOVER } else { Color::rgba(255, 255, 255, 0.04) },
                    );
                    let right_reserved = if show_row_actions { 206.0 } else { 126.0 };
                    let pl_note = if !ent.target_playlists.is_empty() {
                        let names: Vec<&str> = ent
                            .target_playlists
                            .iter()
                            .map(|(_, n)| n.as_str())
                            .take(2)
                            .collect();
                        format!(" · 歌单「{}」", names.join(" / "))
                    } else {
                        String::new()
                    };
                    r.draw_text(
                        &ent.title,
                        RectF::new(
                            prow.x + 12.0,
                            prow.y + 4.0,
                            (prow.w - right_reserved).max(80.0),
                            19.0,
                        ),
                        13.5,
                        600,
                        Theme::TEXT_PRIMARY,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    let err_note = match &ent.status {
                        am_import::AmSyncVerifyStatus::VerifyFailed(reason) if !reason.trim().is_empty() => {
                            Some(reason.as_str())
                        }
                        _ if !ent.last_error.trim().is_empty() => Some(ent.last_error.as_str()),
                        _ => None,
                    };
                    let (sub, sub_col) = if let Some(err_txt) = err_note {
                        (
                            format!(
                                "{} · {}",
                                if ent.artist.is_empty() { "未知艺人" } else { &ent.artist },
                                err_txt
                            ),
                            Color::rgba(255, 138, 152, 0.95),
                        )
                    } else {
                        (
                            format!(
                                "{} · {} · {}{pl_note}",
                                if ent.artist.is_empty() { "未知艺人" } else { &ent.artist },
                                ent.source_platform,
                                ent.output_format
                            ),
                            Theme::TEXT_SECONDARY,
                        )
                    };
                    r.draw_text(
                        &sub,
                        RectF::new(
                            prow.x + 12.0,
                            prow.y + 24.0,
                            (prow.w - right_reserved).max(80.0),
                            16.0,
                        ),
                        11.5,
                        400,
                        sub_col,
                        TextAlign::Left,
                        true,
                        false,
                    );

                    // Row click plays the staged/hybrid track (pushed BEFORE action pills so pills win hit-testing)
                    self.hit_regions.push(HitRegion {
                        rect: prow,
                        action: UiAction::PlaySingleTrack(ent.to_hybrid_track()),
                    });

                    let mut action_right = prow.right() - 10.0;
                    if show_row_actions {
                        let del_r = RectF::new(action_right - 26.0, prow.y + 11.0, 26.0, 24.0);
                        let del_hov = del_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        r.fill_rounded_rect(
                            del_r,
                            7.0,
                            if del_hov {
                                Color::rgba(250, 45, 72, 0.30)
                            } else {
                                Color::rgba(255, 255, 255, 0.08)
                            },
                        );
                        r.draw_text(
                            "×",
                            del_r,
                            13.5,
                            600,
                            if del_hov { Theme::TEXT_PRIMARY } else { Theme::TEXT_SECONDARY },
                            TextAlign::Center,
                            true,
                            false,
                        );
                        self.hit_regions.push(HitRegion {
                            rect: del_r,
                            action: UiAction::DeletePendingSyncEntry(ent.id.clone()),
                        });
                        action_right = del_r.x - 6.0;

                        let retry_r = RectF::new(action_right - 46.0, prow.y + 11.0, 46.0, 24.0);
                        let retry_hov = retry_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        r.fill_rounded_rect(
                            retry_r,
                            7.0,
                            if retry_hov {
                                Theme::ACCENT_RED.with_alpha(0.32)
                            } else {
                                Color::rgba(255, 255, 255, 0.08)
                            },
                        );
                        r.draw_text(
                            "重试",
                            retry_r,
                            11.2,
                            600,
                            Theme::TEXT_PRIMARY,
                            TextAlign::Center,
                            true,
                            false,
                        );
                        self.hit_regions.push(HitRegion {
                            rect: retry_r,
                            action: UiAction::RetrySyncSinglePendingTrack(ent.id.clone()),
                        });
                        action_right = retry_r.x - 6.0;
                    }

                    let badge = ent.status.short_badge();
                    let badge_r = RectF::new(action_right - 98.0, prow.y + 12.0, 98.0, 22.0);
                    let (bg_c, fg_c) = match &ent.status {
                        am_import::AmSyncVerifyStatus::Syncing => (
                            Color::rgba(255, 184, 0, 0.18),
                            Theme::SIGNAL_AMBER,
                        ),
                        am_import::AmSyncVerifyStatus::LocalIngestedAwaitingCloud => (
                            Color::rgba(92, 184, 255, 0.18),
                            Color::rgba(148, 212, 255, 0.96),
                        ),
                        am_import::AmSyncVerifyStatus::VerifyFailed(_) => (
                            Color::rgba(250, 45, 72, 0.22),
                            Color::rgba(255, 130, 146, 0.98),
                        ),
                        _ => (
                            Color::rgba(250, 45, 72, 0.16),
                            Color::rgba(255, 136, 152, 0.96),
                        ),
                    };
                    r.fill_rounded_rect(badge_r, 8.0, bg_c);
                    r.draw_text(
                        badge,
                        badge_r,
                        11.0,
                        600,
                        fg_c,
                        TextAlign::Center,
                        true,
                        false,
                    );
                    cy += row_stride;
                }
            }
            y += card_h + 18.0;
        }

        let items = std::mem::take(&mut self.downloads_info.items);
        if items.is_empty() {
            r.draw_text(
                "本地目录暂无已缓存的离线音频文件。",
                RectF::new(x0, y + 20.0, w, 26.0),
                14.0,
                400,
                Theme::TEXT_MUTED,
                TextAlign::Left,
                true,
                false,
            );
            return y + 70.0;
        }

        let view_h = r.logical_height();
        for item in &items {
            if y + 54.0 < -60.0 || y > view_h + 80.0 {
                y += 62.0;
                continue;
            }
            let row = RectF::new(x0, y, w, 54.0);
            r.fill_rounded_rect(row, 10.0, Theme::BG_ELEVATED);
            r.draw_text(
                &item.title,
                RectF::new(row.x + 16.0, row.y + 7.0, row.w - 230.0, 20.0),
                14.0,
                600,
                Theme::TEXT_PRIMARY,
                TextAlign::Left,
                true,
                false,
            );
            let meta = format!(
                "{} · {} · {:.1} MB",
                item.artist,
                item.format,
                (item.size_bytes as f64) / (1024.0 * 1024.0)
            );
            r.draw_text(
                &meta,
                RectF::new(row.x + 16.0, row.y + 28.0, row.w - 230.0, 18.0),
                12.0,
                400,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );

            let rev_btn = RectF::new(row.right() - 106.0, row.y + 13.0, 44.0, 28.0);
            let del_btn = RectF::new(row.right() - 54.0, row.y + 13.0, 40.0, 28.0);
            let rev_hov = rev_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            let del_hov = del_btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_liquid_glass_button(
                rev_btn,
                7.0,
                GlassBtnVariant::Regular,
                rev_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_icon(SfIcon::Folder, rev_btn.inset(6.0, 6.0), Theme::TEXT_PRIMARY);
            r.draw_liquid_glass_button(
                del_btn,
                7.0,
                GlassBtnVariant::Tinted(Theme::ACCENT_RED),
                del_hov,
                self.mouse_down,
                self.mouse_pos,
                self.glass_off(),
            );
            r.draw_icon(SfIcon::Trash, del_btn.inset(6.0, 6.0), Theme::TEXT_PRIMARY);

            self.hit_regions.push(HitRegion {
                rect: rev_btn,
                action: UiAction::RevealDownload(item.path.clone()),
            });
            self.hit_regions.push(HitRegion {
                rect: del_btn,
                action: UiAction::DeleteDownload(item.path.clone()),
            });
            y += 62.0;
        }
        self.downloads_info.items = items;
        y
    }
}

#[cfg(test)]
mod local_missing_art_cache_tests {
    use super::*;

    fn mk_local_track(id: &str, art: Option<&str>) -> AgentTrackInput {
        AgentTrackInput {
            id: id.to_string(),
            name: format!("Track {id}"),
            artist_name: "Artist".to_string(),
            album_name: "Album".to_string(),
            artwork_url: art.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn local_has_missing_artwork_caches_and_invalidates_on_rev_bump() {
        let mut ui = AppUi::new(0);
        assert!(!ui.local_has_missing_artwork());

        ui.local_songs = vec![
            mk_local_track("local:1", Some("local-art://1")),
            mk_local_track("local:2", None),
        ];
        ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
        assert!(ui.local_has_missing_artwork());
        // Repeat call hits O(1) cache cleanly.
        assert!(ui.local_has_missing_artwork());

        // Patching artwork + bumping `local_lib_rev` invalidates cache.
        ui.local_songs[1].artwork_url = Some("local-art://2".to_string());
        ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
        assert!(!ui.local_has_missing_artwork());
    }
}
