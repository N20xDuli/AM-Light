use super::*;

const ROW: f32 = 58.0;
const DOCK_HEIGHT: f32 = 136.0;
const LIBRARY_ROW: f32 = 44.0;
/// Position of 资料库 in the bottom bar.
const LIBRARY_TAB: usize = 3;

fn visible_rows(y: f32, count: usize, clip: RectF) -> std::ops::Range<usize> {
    let first = ((clip.y - y) / ROW).floor().max(0.0) as usize;
    let end = ((clip.bottom() - y) / ROW).ceil().max(0.0) as usize;
    first.min(count)..end.min(count)
}

/// Bottom-bar tab a page belongs to. `None` for pages that stay under the tab they were opened
/// from, such as an album.
fn tab_of(route: &PageRoute) -> Option<usize> {
    match route {
        PageRoute::Home => Some(0),
        PageRoute::Browse => Some(1),
        PageRoute::Radio => Some(2),
        PageRoute::Search => Some(4),
        PageRoute::ContainerDetail { .. } | PageRoute::Settings | PageRoute::Visualizer => None,
        _ => Some(LIBRARY_TAB),
    }
}

impl AppUi {
    pub(super) fn draw_compact_content(&mut self, r: &mut D2DRenderer, win: RectF) {
        self.sidebar_nav_rect = RectF::default();
        self.local_master_rect = RectF::default();
        self.local_filter_rect = RectF::default();
        self.detail_desc_rect = RectF::default();
        self.search_box_rect = RectF::default();
        self.alpha_index.reset_for_route();
        self.page_scrollbar.last_hit_rect = RectF::default();
        let route = self.route.clone();
        let search = route == PageRoute::Search;
        let top = if search { 106.0 } else { TOP_BAR_GUARD_H };
        let safe_band = RectF::new(0.0, top, win.w, (win.h - top - DOCK_HEIGHT).max(1.0));
        let begin = self.hit_regions.len();
        // Clip visually to the entire window so scrolling content bleeds beneath both the top
        // floating controls (and compact Search bar) and the bottom dock. Hit testing stays
        // restricted to `safe_band`.
        r.push_clip(win);
        // Rows below the dock and the top controls must not light up under the pointer.
        let real_mouse = self.mouse_pos;
        if !safe_band.contains(real_mouse.0, real_mouse.1) {
            self.mouse_pos = (-9999.0, -9999.0);
        }
        // Same page transition as the wide layout.
        let ease = if self.settings.reduce_motion {
            1.0
        } else {
            pace::settle(self.route_trans)
        };
        let pushed_trans = ease < 0.996 && r.push_opacity_layer(win, 0.20 + 0.80 * ease);
        // Scrolled content dissolves on its way below the top controls instead of colliding with them.
        let pushed_edge = r.push_scroll_box_fade_layer(win, self.scroll_y.clamp(0.0, top).round(), 0.0);
        let origin = top - self.scroll_y;
        let mut y = origin;
        let custom = matches!(route, PageRoute::Home | PageRoute::Browse)
            && self.settings.playback_backend == PlaybackBackend::CustomSource;
        if !search
            && !custom
            && !matches!(route, PageRoute::ContainerDetail { .. } | PageRoute::Settings)
        {
            if y + 42.0 >= win.y && y <= win.bottom() {
                let title = if route == PageRoute::LibPlaylists {
                    "资料库".to_owned()
                } else {
                    self.minimal_route_title(&route)
                };
                r.draw_text(
                    &title,
                    RectF::new(22.0, y, win.w - 44.0, 42.0),
                    26.0,
                    700,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            y += 46.0;
        }
        let start = y;
        match &route {
            _ if custom => y = self.draw_custom_sources_home_page(r, 14.0, y, win.w - 28.0),
            PageRoute::ContainerDetail { .. } => {
                if let Some(detail) = self.detail_data.take() {
                    y = self.compact_detail(r, win, safe_band, y, &detail);
                    self.detail_data = Some(detail);
                }
            }
            PageRoute::Search => y = self.compact_search(r, win, safe_band, y),
            PageRoute::LibPlaylists => {
                for (key, label, icon, dest) in self.sidebar_library_items_for() {
                    let row = RectF::new(14.0, y, win.w - 28.0, LIBRARY_ROW);
                    if row.bottom() >= win.y && row.y <= win.bottom() {
                        self.compact_hover(r, safe_band, row, fnv1a_hover_key("compact_lib", key));
                        r.draw_icon(
                            icon,
                            RectF::new(22.0, y + 12.0, 20.0, 20.0),
                            Theme::accent(),
                        );
                        r.draw_text(
                            label,
                            RectF::new(56.0, y, win.w - 100.0, LIBRARY_ROW),
                            15.0,
                            500,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_icon(
                            SfIcon::ChevronRight,
                            RectF::new(win.w - 41.0, y + 15.0, 14.0, 14.0),
                            Theme::text_muted(),
                        );
                        r.draw_line(
                            56.0,
                            y + LIBRARY_ROW - 0.5,
                            win.w - 20.0,
                            y + LIBRARY_ROW - 0.5,
                            Theme::separator(),
                            0.75,
                        );
                        self.hit_regions.push(HitRegion {
                            rect: row,
                            action: UiAction::Navigate(dest),
                        });
                    }
                    y += LIBRARY_ROW;
                }
                if y + 46.0 >= win.y && y <= win.bottom() {
                    let title = self.minimal_route_title(&route);
                    r.draw_text(
                        &title,
                        RectF::new(22.0, y + 8.0, win.w - 44.0, 38.0),
                        19.0,
                        650,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                y += 48.0;
                let use_lib_cards = self
                    .lib_cards
                    .get("playlists")
                    .is_some_and(|c| !c.is_empty());
                let cards = if use_lib_cards {
                    self.lib_cards
                        .get_mut("playlists")
                        .map(std::mem::take)
                        .unwrap_or_default()
                } else {
                    std::mem::take(&mut self.sidebar_playlists)
                };
                let extras = self.sidebar_virtual_playlist_extras(&cards);
                y = self.compact_cards(r, win, safe_band, y, &cards);
                if use_lib_cards {
                    if let Some(slot) = self.lib_cards.get_mut("playlists") {
                        *slot = cards;
                    }
                } else {
                    self.sidebar_playlists = cards;
                }
                y = self.compact_cards(r, win, safe_band, y, &extras);
            }
            PageRoute::Home | PageRoute::Browse
                if (route == PageRoute::Home && !self.home_sections.is_empty())
                    || (route == PageRoute::Browse && !self.browse_sections.is_empty()) =>
            {
                let sections = if route == PageRoute::Home {
                    std::mem::take(&mut self.home_sections)
                } else {
                    std::mem::take(&mut self.browse_sections)
                };
                for section in &sections {
                    if !section.title.is_empty() {
                        if y + 36.0 >= win.y && y <= win.bottom() {
                            r.draw_text(
                                &section.title,
                                RectF::new(22.0, y, win.w - 44.0, 36.0),
                                17.0,
                                650,
                                Theme::text_primary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        y += 36.0;
                    }
                    if !section.tracks.is_empty() {
                        y = self.compact_tracks(r, win, safe_band, y, &section.tracks, None);
                    } else {
                        for index in visible_rows(y, section.items.len(), win) {
                            let item = &section.items[index];
                            self.compact_platform_card(r, win, safe_band, y + index as f32 * ROW, item);
                        }
                        y += section.items.len() as f32 * ROW;
                    }
                }
                if route == PageRoute::Home {
                    self.home_sections = sections;
                } else {
                    self.browse_sections = sections;
                }
            }
            PageRoute::Home if self.home_shelves.is_empty() && !self.home_songs.is_empty() => {
                let songs = std::mem::take(&mut self.home_songs);
                y = self.compact_tracks(r, win, safe_band, y, &songs, Some(TrackListSource::HomeSongs));
                self.home_songs = songs;
            }
            PageRoute::LibSongs => {
                let songs = self.lib_songs_with_hybrid_arc();
                y = self.compact_tracks(r, win, safe_band, y, &songs, Some(TrackListSource::LibrarySongs));
            }
            PageRoute::LocalMusic => {
                let tracks = self.current_local_visible_tracks_arc();
                y = self.compact_tracks(
                    r,
                    win,
                    safe_band,
                    y,
                    &tracks,
                    Some(TrackListSource::LocalMusicSongs),
                );
            }
            PageRoute::LibRecent => {
                let key = Some((self.recent_history_rev, self.settings.playback_backend));
                if self.cached_merged_recent_key != key {
                    self.cached_merged_recent_tracks = self.merged_recent_history_tracks();
                    self.cached_merged_recent_key = key;
                }
                let recent = std::mem::take(&mut self.cached_merged_recent_tracks);
                for index in visible_rows(y, recent.len(), win) {
                    self.compact_track(
                        r,
                        win,
                        safe_band,
                        y + index as f32 * ROW,
                        &recent[index].track,
                        None,
                        index,
                    );
                }
                y += recent.len() as f32 * ROW;
                self.cached_merged_recent_tracks = recent;
            }
            PageRoute::Settings => y = self.draw_settings_page(r, 14.0, y, win.w - 28.0),
            _ => {
                // The square player's editorial renderer already understands backend-specific routes.
                let saved_scroll = self.minimal_scroll_y;
                self.minimal_scroll_y = -start;
                let height = self.draw_minimal_list_view(r, win, &route);
                self.minimal_scroll_y = saved_scroll;
                y += height;
                for hit in &mut self.hit_regions[begin..] {
                    if let UiAction::MinimalOpenRoute(ref route) = hit.action {
                        hit.action = UiAction::Navigate(route.clone());
                    }
                }
            }
        }
        if y == start && !search {
            let route_loading = self.detail_loading
                || self.local_scanning
                || match route {
                    PageRoute::Home => {
                        self.home_in_flight.load(std::sync::atomic::Ordering::Relaxed) > 0
                    }
                    PageRoute::Browse => {
                        self.browse_in_flight.load(std::sync::atomic::Ordering::Relaxed) > 0
                    }
                    PageRoute::Radio => {
                        self.radio_in_flight.load(std::sync::atomic::Ordering::Relaxed) > 0
                    }
                    PageRoute::LibArtists => self
                        .lib_in_flight
                        .get("artists")
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed) > 0),
                    PageRoute::LibAlbums => self
                        .lib_in_flight
                        .get("albums")
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed) > 0),
                    PageRoute::LibForYou => self
                        .lib_in_flight
                        .get("foryou")
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed) > 0),
                    PageRoute::LibSongs => self
                        .lib_in_flight
                        .get("songs")
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed) > 0),
                    _ => false,
                };
            let message = if route_loading {
                "加载中…"
            } else {
                "暂无内容"
            };
            r.draw_text(
                message,
                safe_band,
                15.0,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                false,
            );
        }
        if pushed_edge {
            r.pop_layer();
        }
        if pushed_trans {
            r.pop_layer();
        }
        self.mouse_pos = real_mouse;
        r.pop_clip();
        let mut next = begin;
        for i in begin..self.hit_regions.len() {
            if let Some(rect) = intersect_rect(safe_band, self.hit_regions[i].rect) {
                self.hit_regions[i].rect = rect;
                self.hit_regions.swap(next, i);
                next += 1;
            }
        }
        self.hit_regions.truncate(next);
        self.max_scroll_y = (y - origin + 16.0 - safe_band.h).max(0.0);
        self.settle_page_scroll_bounds();
        self.scroll_target_y = self.scroll_target_y.max(0.0);
        // The page got shorter than the place it is scrolled to.
        let clamped_scroll = self.scroll_y.clamp(0.0, self.max_scroll_y);
        if (clamped_scroll - self.scroll_y).abs() > 0.5 {
            self.scroll_y = clamped_scroll;
            // This frame was laid out elsewhere: a trace of speed asks for one more.
            self.scroll_vel_y = 1.0;
        }
    }

    fn compact_art(&mut self, r: &mut D2DRenderer, url: Option<&str>, rect: RectF) {
        let radius = (rect.w * 0.12).min(14.0);
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            self.request_artwork_sized(r, url, false, if rect.w > 100.0 { 480 } else { 160 });
            if r.draw_rounded_artwork(url, false, rect, radius, 1.0) {
                return;
            }
        }
        r.fill_rounded_rect(rect, radius, Theme::control_fill());
        r.draw_icon(
            SfIcon::MusicNote,
            rect.inset(rect.w * 0.29, rect.h * 0.29),
            Theme::text_muted(),
        );
    }

    /// Hover highlight of a full-width row. Nothing lights up below the dock and the top controls.
    fn compact_hover(&mut self, r: &mut D2DRenderer, safe_band: RectF, row: RectF, key: u64) {
        let (mx, my) = self.mouse_pos;
        let t = self.eval_hover_alpha(key, safe_band.contains(mx, my) && row.contains(mx, my));
        if t > 0.005 {
            let fill = Theme::row_hover();
            r.fill_rounded_rect(row, 10.0, fill.with_alpha(fill.a * t));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compact_row(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        hover_key: u64,
        title: &str,
        subtitle: &str,
        art: Option<&str>,
        action: UiAction,
    ) {
        let rect = RectF::new(10.0, y, clip.w - 20.0, ROW);
        self.compact_hover(r, safe_band, rect, hover_key);
        self.compact_art(r, art, RectF::new(20.0, y + 7.0, 44.0, 44.0));
        let text_w = clip.w - 136.0;
        let primary = if !self.smtc.title.is_empty()
            && title == self.smtc.title
            && subtitle == self.smtc.artist
        {
            Theme::accent()
        } else {
            Theme::text_primary()
        };
        if subtitle.is_empty() {
            r.draw_text(
                title,
                RectF::new(76.0, y, text_w, ROW),
                15.0,
                500,
                primary,
                TextAlign::Left,
                true,
                false,
            );
        } else {
            r.draw_text(
                title,
                RectF::new(76.0, y + 6.0, text_w, 24.0),
                15.0,
                500,
                primary,
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                subtitle,
                RectF::new(76.0, y + 29.0, text_w, 21.0),
                13.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.draw_line(
            76.0,
            y + ROW - 0.5,
            clip.w - 20.0,
            y + ROW - 0.5,
            Theme::separator(),
            0.75,
        );
        self.hit_regions.push(HitRegion { rect, action });
    }

    fn compact_card(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        card: &MediaCardItem,
    ) {
        if let Some(song) = card.track_input.as_ref() {
            self.compact_track(r, clip, safe_band, y, song, None, 0);
            return;
        }
        let direct = matches!(
            card.kind.as_str(),
            "song" | "songs" | "stations" | "station" | "ne-song" | "qq-song" | "kg-song" | "kg-fm"
        );
        let action = if direct {
            UiAction::PlayContainer {
                kind: card.kind.clone(),
                id: card.id.clone(),
                shuffle: false,
            }
        } else {
            UiAction::Navigate(PageRoute::ContainerDetail {
                kind: card.kind.clone(),
                id: card.id.clone(),
                title_hint: card.title.clone(),
            })
        };
        self.compact_row(
            r,
            clip,
            safe_band,
            y,
            fnv1a_hover_key("compact_card", &card.id),
            &card.title,
            &card.subtitle,
            card.artwork_url.as_deref(),
            action,
        );
        r.draw_icon(
            if direct {
                SfIcon::Play
            } else {
                SfIcon::ChevronRight
            },
            RectF::new(clip.w - 41.0, y + 22.0, 14.0, 14.0),
            Theme::text_secondary(),
        );
    }

    fn compact_platform_card(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        card: &PlatformCard,
    ) {
        if let Some(song) = card.track_input.as_ref() {
            self.compact_track(r, clip, safe_band, y, song, None, 0);
            return;
        }
        let direct = matches!(
            card.kind.as_str(),
            "song" | "songs" | "stations" | "station" | "ne-song" | "qq-song" | "kg-song" | "kg-fm"
        );
        let action = if direct {
            UiAction::PlayContainer {
                kind: card.kind.clone(),
                id: card.id.clone(),
                shuffle: false,
            }
        } else {
            UiAction::Navigate(PageRoute::ContainerDetail {
                kind: card.kind.clone(),
                id: card.id.clone(),
                title_hint: card.title.clone(),
            })
        };
        self.compact_row(
            r,
            clip,
            safe_band,
            y,
            fnv1a_hover_key("compact_card", &card.id),
            &card.title,
            &card.subtitle,
            card.artwork_url.as_deref(),
            action,
        );
        r.draw_icon(
            if direct {
                SfIcon::Play
            } else {
                SfIcon::ChevronRight
            },
            RectF::new(clip.w - 41.0, y + 22.0, 14.0, 14.0),
            Theme::text_secondary(),
        );
    }

    fn compact_cards(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        cards: &[MediaCardItem],
    ) -> f32 {
        for index in visible_rows(y, cards.len(), clip) {
            self.compact_card(r, clip, safe_band, y + index as f32 * ROW, &cards[index]);
        }
        y + cards.len() as f32 * ROW
    }

    #[allow(clippy::too_many_arguments)]
    fn compact_track(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        song: &AgentTrackInput,
        source: Option<TrackListSource>,
        index: usize,
    ) {
        let action = match source {
            Some(source) => UiAction::PlayTrackList { source, index },
            None => UiAction::PlaySingleTrack(song.clone()),
        };
        self.compact_row(
            r,
            clip,
            safe_band,
            y,
            fnv1a_hover_key("compact_song", &song.id) ^ (index as u64).rotate_left(40),
            &song.name,
            &song.artist_name,
            song.artwork_url.as_deref(),
            action,
        );
        let anchor = RectF::new(clip.w - 53.0, y + 10.0, 38.0, 38.0);
        self.maybe_record_live_track_ctx_anchor(song, anchor);
        r.draw_icon(
            SfIcon::MoreDots,
            anchor.inset(10.0, 10.0),
            Theme::text_secondary(),
        );
        self.hit_regions.push(HitRegion {
            rect: anchor,
            action: UiAction::OpenTrackContextMenu {
                track: song.clone(),
                anchor,
            },
        });
    }

    fn compact_tracks(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        y: f32,
        tracks: &[AgentTrackInput],
        source: Option<TrackListSource>,
    ) -> f32 {
        for index in visible_rows(y, tracks.len(), clip) {
            self.compact_track(
                r,
                clip,
                safe_band,
                y + index as f32 * ROW,
                &tracks[index],
                source,
                index,
            );
        }
        y + tracks.len() as f32 * ROW
    }

    fn compact_detail(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        mut y: f32,
        detail: &ContainerDetailData,
    ) -> f32 {
        let side = (safe_band.h * 0.39).clamp(128.0, clip.w * 0.53);
        let art = RectF::new(clip.center_x() - side * 0.5, y + 8.0, side, side);
        if art.bottom() > clip.y && art.y < clip.bottom() {
            self.compact_art(r, detail.artwork_url.as_deref(), art);
        }
        y = art.bottom() + 12.0;
        if y + 28.0 >= clip.y && y <= clip.bottom() {
            r.draw_text(
                &detail.title,
                RectF::new(18.0, y, clip.w - 36.0, 28.0),
                20.0,
                700,
                Theme::text_primary(),
                TextAlign::Center,
                true,
                false,
            );
        }
        y += 28.0;
        if y + 22.0 >= clip.y && y <= clip.bottom() {
            r.draw_text(
                &detail.subtitle,
                RectF::new(18.0, y, clip.w - 36.0, 22.0),
                14.0,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                false,
            );
        }
        y += 32.0;
        let tracks = self.detail_tracks_sorted_arc_for(detail);
        if !tracks.is_empty() {
            if y + 40.0 >= clip.y && y <= clip.bottom() {
                let play = RectF::new(clip.center_x() - 83.0, y, 166.0, 40.0);
                let color = Theme::text_primary();
                r.fill_rounded_rect(play, 20.0, color);
                r.draw_icon(
                    SfIcon::Play,
                    RectF::new(play.x + 29.0, y + 12.0, 16.0, 16.0),
                    Theme::bg_primary(),
                );
                r.draw_text(
                    "播放",
                    RectF::new(play.x + 44.0, y, play.w - 64.0, 40.0),
                    15.0,
                    600,
                    Theme::bg_primary(),
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: play,
                    action: UiAction::PlayDetailTracks {
                        start_index: 0,
                        shuffle: false,
                    },
                });
                let more = RectF::new(play.right() + 14.0, y, 40.0, 40.0);
                let shuffle = RectF::new(play.x - 54.0, y, 40.0, 40.0);
                for (rect, icon, action) in [
                    (
                        shuffle,
                        SfIcon::Shuffle,
                        UiAction::PlayDetailTracks {
                            start_index: 0,
                            shuffle: true,
                        },
                    ),
                    (
                        more,
                        SfIcon::MoreDots,
                        UiAction::OpenDetailContextMenu { anchor: more },
                    ),
                ] {
                    r.fill_rounded_rect(rect, 20.0, Theme::control_fill());
                    r.draw_icon(icon, rect.inset(10.0, 10.0), color);
                    self.hit_regions.push(HitRegion { rect, action });
                }
            }
            y += 54.0;
            y = self.compact_tracks(
                r,
                clip,
                safe_band,
                y,
                &tracks,
                Some(TrackListSource::DetailTracks),
            );
        }
        y = self.draw_bili_fav_detail_more(r, 20.0, y, clip.w - 40.0, detail);
        y = self.compact_cards(r, clip, safe_band, y, &detail.related_albums);
        for section in &detail.release_sections {
            if y + 36.0 >= clip.y && y <= clip.bottom() {
                r.draw_text(
                    &section.title,
                    RectF::new(20.0, y, clip.w - 40.0, 36.0),
                    16.0,
                    600,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            y = self.compact_cards(r, clip, safe_band, y + 36.0, &section.items);
        }
        y
    }

    fn compact_search(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        mut y: f32,
    ) -> f32 {
        if self.search_query.trim().is_empty() {
            return self.compact_recent_searches(r, clip, safe_band, y);
        }
        // The narrow layout has no tab for library matches; they are part of "all" here.
        if self.search_filter > 4 {
            self.search_filter = 0;
        }
        let col = (clip.w - 28.0) / 5.0;
        for (i, label) in ["全部", "歌曲", "艺人", "专辑", "播放列表"]
            .into_iter()
            .enumerate()
        {
            let rect = RectF::new(14.0 + col * i as f32, y, col - 2.0, 32.0);
            let active = self.search_filter == i as u8;
            if active {
                r.fill_rounded_rect(rect, 16.0, Theme::accent_soft());
            }
            r.draw_text(
                label,
                rect,
                13.0,
                600,
                if active {
                    Theme::accent()
                } else {
                    Theme::text_secondary()
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::SetSearchFilter(i as u8),
            });
        }
        y += 40.0;
        let start = y;
        if self.search_filter == 0 {
            let local = std::mem::take(&mut self.search_local_songs);
            y = self.compact_tracks(r, clip, safe_band, y, &local, Some(TrackListSource::SearchLocalSongs));
            self.search_local_songs = local;
        }
        if self.search_filter <= 1 {
            let songs = std::mem::take(&mut self.search_songs);
            y = self.compact_tracks(r, clip, safe_band, y, &songs, Some(TrackListSource::SearchSongs));
            self.search_songs = songs;
        }
        for filter in [0, 2, 3, 4] {
            if self.search_filter != 0 && self.search_filter != filter {
                continue;
            }
            let cards = match filter {
                0 => std::mem::take(&mut self.search_local_cards),
                2 => std::mem::take(&mut self.search_artists),
                3 => std::mem::take(&mut self.search_albums),
                _ => std::mem::take(&mut self.search_playlists),
            };
            y = self.compact_cards(r, clip, safe_band, y, &cards);
            match filter {
                0 => self.search_local_cards = cards,
                2 => self.search_artists = cards,
                3 => self.search_albums = cards,
                _ => self.search_playlists = cards,
            }
        }
        if y == start {
            let status = if self.search_loading {
                "搜索中..."
            } else {
                self.search_error.as_deref().unwrap_or("暂无内容")
            };
            r.draw_text(
                status,
                safe_band,
                14.0,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                true,
            );
        }
        if self.settings.playback_backend == PlaybackBackend::Bilibili && self.search_num_pages > 1
        {
            y = self.draw_bili_search_pagination_bar(r, 16.0, y + 8.0, clip.w - 32.0);
        }
        y
    }

    /// Search page before anything is typed: what was searched for lately, or a hint.
    fn compact_recent_searches(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        safe_band: RectF,
        mut y: f32,
    ) -> f32 {
        if self.search_recent_queries.is_empty() {
            let cy = safe_band.center_y();
            r.draw_icon(
                SfIcon::Search,
                RectF::new(safe_band.center_x() - 16.0, cy - 40.0, 32.0, 32.0),
                Theme::text_muted().with_alpha(0.55),
            );
            r.draw_text(
                "搜索歌曲、专辑或艺人",
                RectF::new(24.0, cy + 6.0, clip.w - 48.0, 24.0),
                15.0,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                false,
            );
            return y;
        }
        y += 6.0;
        r.draw_text(
            "最近搜索",
            RectF::new(22.0, y, clip.w - 130.0, 32.0),
            17.0,
            650,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let clear = RectF::new(clip.w - 100.0, y, 84.0, 32.0);
        let clear_hov = clear.contains(self.mouse_pos.0, self.mouse_pos.1);
        let clear_t = self.eval_hover_alpha(fnv1a_hover_key("compact_recent", "\0clear"), clear_hov);
        r.draw_text(
            "清除",
            RectF::new(clear.x, clear.y, clear.w - 6.0, clear.h),
            14.0,
            500,
            Theme::accent().lerp(Theme::text_primary(), clear_t),
            TextAlign::Right,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: clear,
            action: UiAction::ClearRecentSearches,
        });
        y += 36.0;
        let recent = std::mem::take(&mut self.search_recent_queries);
        for query in &recent {
            let row = RectF::new(14.0, y, clip.w - 28.0, LIBRARY_ROW);
            self.compact_hover(r, safe_band, row, fnv1a_hover_key("compact_recent", query));
            r.draw_icon(
                SfIcon::Clock,
                RectF::new(23.0, y + 13.0, 18.0, 18.0),
                Theme::text_muted(),
            );
            r.draw_text_raw(
                query,
                RectF::new(54.0, y, clip.w - 78.0, LIBRARY_ROW),
                15.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_line(
                54.0,
                y + LIBRARY_ROW - 0.5,
                clip.w - 20.0,
                y + LIBRARY_ROW - 0.5,
                Theme::separator(),
                0.75,
            );
            self.hit_regions.push(HitRegion {
                rect: row,
                action: UiAction::RunSearchQuery(query.clone()),
            });
            y += LIBRARY_ROW;
        }
        self.search_recent_queries = recent;
        y
    }

    /// Tab that is lit: an album opened on 主页 keeps 主页 lit.
    fn compact_active_tab(&self) -> usize {
        tab_of(&self.route)
            .or_else(|| self.nav_history.iter().rev().find_map(|e| tab_of(&e.route)))
            .unwrap_or(LIBRARY_TAB)
    }

    pub(super) fn draw_compact_dock(&mut self, r: &mut D2DRenderer, win: RectF) {
        if self.route == PageRoute::Search {
            self.draw_music_search_box(r, RectF::new(16.0, 60.0, win.w - 32.0, 36.0));
        }
        let now = RectF::new(14.0, win.bottom() - DOCK_HEIGHT + 5.0, win.w - 28.0, 56.0);
        let outline = self.player_fx.place_bar(now, now.h * 0.5);
        // The growing player pushes the tabs out of the window.
        let pushed = outline.map_or(DOCK_HEIGHT, |(glass, _)| glass.bottom() - now.bottom());
        let tabs = RectF::new(14.0, now.bottom() + 7.0 + pushed, now.w, 56.0);
        for (rect, radius) in outline.into_iter().chain([(tabs, tabs.h * 0.5)]) {
            r.draw_liquid_glass(
                rect,
                radius,
                20.0,
                Theme::glass_bar_fill(),
                Theme::glass_rim_light(),
                self.glass_off(),
            );
        }
        let content = self.player_fx.bar_content();
        let fades = content < 1.0 && r.push_opacity_layer(now, content);
        self.hit_regions.push(HitRegion {
            rect: now,
            action: UiAction::ToggleLyricsOverlay,
        });
        self.draw_player_cover(r, RectF::new(now.x + 10.0, now.y + 8.0, 40.0, 40.0), 8.0);
        let idle = self.smtc.title.is_empty() && !self.playback_loading;
        let title = if self.smtc.title.is_empty() {
            "未在播放".to_string()
        } else {
            self.smtc.title.clone()
        };
        let artist = if self.player_fx.loading_shown() {
            "正在加载…".to_string()
        } else {
            self.smtc.artist.clone()
        };
        let texts = RectF::new(now.x + 60.0, now.y, now.w - 198.0, now.h);
        let title_y = if artist.is_empty() { 17.0 } else { 7.0 };
        let title_rect = RectF::new(texts.x, texts.y + title_y, texts.w, 22.0);
        let artist_rect = RectF::new(texts.x, texts.y + 28.0, texts.w, 20.0);
        r.push_clip(RectF::new(texts.x - 4.0, texts.y, texts.w + 8.0, texts.h));
        let (dx, alpha) = self.draw_leaving_song(
            r,
            (&title, title_rect, 14.0, 600),
            (&artist, artist_rect, 12.5),
        );
        let fade = |c: Color| c.with_alpha(c.a * alpha);
        for (text, rect, size, weight, color) in [
            (&title, title_rect, 14.0, 600, Theme::text_primary()),
            (&artist, artist_rect, 12.5, 400, Theme::text_secondary()),
        ] {
            r.draw_text(
                text,
                RectF::new(rect.x + dx, rect.y, rect.w, rect.h),
                size,
                weight,
                fade(color),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.pop_clip();
        for (i, (press, action)) in [
            (Fx::PressPrev, UiAction::PrevTrack),
            (Fx::PressPlay, UiAction::TogglePlayPause),
            (Fx::PressNext, UiAction::NextTrack),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = RectF::new(
                now.right() - 132.0 + i as f32 * 40.0,
                now.y + 8.0,
                40.0,
                40.0,
            );
            let hov = rect.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("compact_dock", "btn") ^ i as u64, hov);
            let fill = Theme::control_fill_hover();
            r.fill_rounded_rect(rect, 20.0, fill.with_alpha(fill.a * hov_t));
            let scale = self
                .player_fx
                .press_scale(press, hov && self.mouse_down && self.active_drag.is_none());
            let glyph = rect.inset(10.0, 10.0);
            let ink = Theme::text_primary();
            if i == 1 {
                self.draw_play_state(r, glyph, 11.0, ink, scale);
            } else {
                r.draw_skip_icon(
                    glyph,
                    ink.with_alpha(if idle { ink.a * 0.34 } else { ink.a }),
                    i == 2,
                    self.player_fx.skip_t(i == 2),
                    scale,
                );
            }
            self.hit_regions.push(HitRegion { rect, action });
        }
        if self.smtc.duration_sec > 0.5 {
            let line = RectF::new(now.x + 24.0, now.bottom() - 4.0, now.w - 48.0, 2.0);
            r.fill_rounded_rect(line, 1.0, Theme::ink(0.12));
            let frac = (self.smtc.position_sec / self.smtc.duration_sec).clamp(0.0, 1.0) as f32;
            crate::lyrics_view::draw_smooth_progress_fill(r, line, frac, Theme::ink(0.72));
        }
        if fades {
            r.pop_layer();
        }
        self.hit_regions.push(HitRegion {
            rect: tabs,
            action: UiAction::SwallowClick,
        });
        let col = (tabs.w - 12.0) / 5.0;
        let radio = backends::backend_for(self.settings.playback_backend).sidebar_radio_label();
        let tab_items = [
            ("主页", SfIcon::House, PageRoute::Home),
            ("新发现", SfIcon::Grid, PageRoute::Browse),
            (radio, SfIcon::Radio, PageRoute::Radio),
            ("资料库", SfIcon::MusicNote, PageRoute::LibPlaylists),
            ("搜索", SfIcon::Search, PageRoute::Search),
        ];
        let active_idx = self.compact_active_tab();
        let drag_active = self.compact_tab_drag_active;
        let drag_px = self.compact_tab_drag_x.unwrap_or(self.mouse_pos.0);
        let min_cx = tabs.x + 6.0 - 6.0;
        let max_cx = tabs.right() - 6.0 + 6.0;
        let clamped_px = drag_px.clamp(min_cx, max_cx);
        let display_idx = if drag_active {
            (((clamped_px - (tabs.x + 6.0)) / col.max(1.0)).floor() as isize).clamp(0, 4) as usize
        } else {
            active_idx
        };
        let target_x = if drag_active {
            (clamped_px - col * 0.5).clamp(tabs.x + 6.0 - 6.0, tabs.right() - 6.0 - col + 6.0)
        } else {
            tabs.x + 6.0 + active_idx as f32 * col
        };
        // Without glass the highlight only slides: it neither bounces nor lifts nor grows.
        let plain = self.glass_off();
        let lens_spring = if drag_active {
            pace::FOLLOW
        } else if plain {
            pace::CONTROL
        } else {
            pace::LENS
        };
        if !self.compact_tab_init || self.settings.reduce_motion {
            self.compact_tab_x.snap(target_x);
            self.compact_tab_w.snap(col);
            self.compact_tab_init = true;
        } else if (self.compact_tab_x.target - target_x).abs() > 0.1
            || (self.compact_tab_w.target - col).abs() > 0.1
        {
            self.compact_tab_x.animate_to(target_x, lens_spring);
            self.compact_tab_w.animate_to(col, lens_spring);
        }
        let lift = if plain {
            0.0
        } else {
            self.compact_tab_drag_lift.value.clamp(0.0, 1.0)
        };
        let raw_lens = RectF::new(
            self.compact_tab_x.value,
            tabs.y + 4.0,
            self.compact_tab_w.value.max(24.0),
            48.0,
        );
        let lens_hov = drag_active || raw_lens.contains(self.mouse_pos.0, self.mouse_pos.1);
        let lens_pressed = drag_active || (lens_hov && self.mouse_down);
        let lens_dy = if drag_active || plain {
            0.0
        } else if lens_pressed {
            -1.5
        } else if lens_hov {
            -1.0
        } else {
            0.0
        };
        let expand_x = 9.0 * lift;
        let expand_y = 7.0 * lift;
        let raw_lens_w = (raw_lens.w + expand_x * 2.0).min((win.w - 4.0).max(24.0));
        let lens_x = (raw_lens.x - expand_x).clamp(2.0, (win.w - 2.0 - raw_lens_w).max(2.0));
        let lens_rect = RectF::new(
            lens_x,
            raw_lens.y + lens_dy - expand_y,
            raw_lens_w,
            raw_lens.h + expand_y * 2.0,
        );
        r.draw_liquid_glass_tab_lens(
            lens_rect,
            lens_rect.h * 0.5,
            lens_hov,
            lens_pressed,
            lift,
            self.mouse_pos,
            self.glass_off(),
        );
        for (i, (label, icon, _route)) in tab_items.into_iter().enumerate() {
            let rect = RectF::new(tabs.x + 6.0 + i as f32 * col, tabs.y + 4.0, col, 48.0);
            let current = i == display_idx;
            let hov = !drag_active && !current && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("compact_tab", label), hov);
            if !current && hov_t > 0.005 {
                let fill = Theme::control_fill_hover();
                r.fill_rounded_rect(rect, 24.0, fill.with_alpha(fill.a * 0.45 * hov_t));
            }
            let dy = if current { lens_dy } else { 0.0 };
            let color = if current {
                Theme::accent()
            } else {
                Theme::text_primary()
            };
            r.draw_icon(
                icon,
                RectF::new(rect.center_x() - 10.0, rect.y + 5.0 + dy, 20.0, 20.0),
                color,
            );
            let label_size = fit_text_size(r, label, 600, 11.5, 9.5, col - 8.0);
            r.draw_text(
                label,
                RectF::new(rect.x, rect.y + 26.0 + dy, col, 18.0),
                label_size,
                600,
                color,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect,
                action: UiAction::CompactTabPress {
                    track: tabs,
                    tab_idx: i,
                },
            });
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn albums_keep_the_tab_they_were_opened_from() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("compact-tab");
        let mut ui = AppUi::new(0);
        ui.route = PageRoute::Home;
        ui.nav_history.clear();
        let album = |id: &str| PageRoute::ContainerDetail {
            kind: "albums".into(),
            id: id.into(),
            title_hint: String::new(),
        };
        for (page, tab) in [
            (PageRoute::Home, 0),
            (PageRoute::Browse, 1),
            (PageRoute::Search, 4),
            (PageRoute::LibAlbums, LIBRARY_TAB),
        ] {
            ui.navigate_to(page);
            assert_eq!(ui.compact_active_tab(), tab);
            ui.navigate_to(album("a"));
            ui.navigate_to(album("b"));
            assert_eq!(ui.compact_active_tab(), tab);
        }
        ui.nav_history.clear();
        assert_eq!(ui.compact_active_tab(), LIBRARY_TAB);
    }

    #[test]
    fn minimal_back_returns_to_the_place_the_page_was_left_at() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("minimal-scroll");
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = false;
        ui.set_minimal_mode(true);
        ui.minimal_scroll_target_y = 320.0;
        ui.minimal_open_route(PageRoute::LibAlbums);
        assert_eq!(ui.minimal_scroll_target_y, 0.0);
        ui.minimal_scroll_target_y = 90.0;
        ui.minimal_open_route(PageRoute::LibSongs);
        // Opening the page already shown adds nothing to go back to.
        ui.minimal_open_route(PageRoute::LibSongs);
        ui.minimal_navigate_back();
        assert_eq!((ui.minimal_scroll_y, ui.minimal_scroll_target_y), (90.0, 90.0));
        assert!(ui.route_trans < 0.1 && ui.route_trans_dir < 0.0);
        ui.minimal_navigate_back();
        assert_eq!(ui.minimal_scroll_y, 320.0);
        // At the root there is nothing left to restore.
        ui.minimal_navigate_back();
        assert_eq!(ui.minimal_scroll_y, 0.0);
        // The stack drops its oldest pages together with their offsets.
        for i in 0..40 {
            let id = i.to_string();
            ui.minimal_open_route(PageRoute::ContainerDetail {
                kind: "albums".into(),
                id,
                title_hint: String::new(),
            });
        }
        assert_eq!(ui.minimal_scroll_stack.len() + 1, ui.minimal_nav_stack.len());
    }
}
