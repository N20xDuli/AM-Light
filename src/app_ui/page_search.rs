//! Search page: recent searches and categories before typing, then the result overview and the
//! single-type lists.

use super::*;

/// `search_filter` value for the matches in the user's own library.
pub(in crate::app_ui) const SEARCH_FILTER_LIBRARY: u8 = 5;

const CHIP_H: f32 = 30.0;
const TILE_H: f32 = 72.0;
const TILE_GAP: f32 = 12.0;

/// One category: Chinese name (also the query on Chinese services), colours, icon.
type Category = (&'static str, [u32; 2], SfIcon);

const CATEGORIES: [Category; 12] = [
    ("流行", [0xF0_4A_72, 0xB8_24_5C], SfIcon::Star),
    ("摇滚", [0xD9_4A_3A, 0x8E_22_2A], SfIcon::Flame),
    ("嘻哈", [0xD9_7A_1E, 0x9A_48_10], SfIcon::Mic),
    ("节奏布鲁斯", [0x9A_5A_D8, 0x5C_2E_9E], SfIcon::Heartbeat),
    ("电子", [0x2A_8C_E0, 0x1A_4E_A8], SfIcon::Visualizer),
    ("民谣", [0x3E_9A_5E, 0x1F_64_48], SfIcon::Sun),
    ("爵士", [0xA0_6E_3C, 0x62_3E_24], SfIcon::Moon),
    ("古典", [0x6C_78_94, 0x3C_46_60], SfIcon::MusicNote),
    ("轻音乐", [0x2C_9C_9C, 0x17_62_70], SfIcon::Sparkles),
    ("原声带", [0x5A_62_D4, 0x34_38_92], SfIcon::Albums),
    ("动漫", [0xD8_56_A8, 0x8C_2C_7C], SfIcon::SparklesOutline),
    ("韩国流行", [0xE0_60_54, 0xA4_32_54], SfIcon::ListenTogetherPeople),
];

const BILI_CATEGORIES: [Category; 12] = [
    ("翻唱", [0xF0_4A_72, 0xB8_24_5C], SfIcon::Mic),
    ("演奏", [0x2A_8C_E0, 0x1A_4E_A8], SfIcon::MusicNote),
    ("音乐现场", [0xD9_4A_3A, 0x8E_22_2A], SfIcon::Flame),
    ("音乐视频", [0x9A_5A_D8, 0x5C_2E_9E], SfIcon::BiliTv),
    ("原创音乐", [0xD9_7A_1E, 0x9A_48_10], SfIcon::Star),
    ("虚拟歌手", [0x2C_9C_9C, 0x17_62_70], SfIcon::Sparkles),
    ("国风", [0x3E_9A_5E, 0x1F_64_48], SfIcon::Sun),
    ("电子", [0x5A_62_D4, 0x34_38_92], SfIcon::Visualizer),
    ("动漫", [0xD8_56_A8, 0x8C_2C_7C], SfIcon::SparklesOutline),
    ("轻音乐", [0x6C_78_94, 0x3C_46_60], SfIcon::Moon),
    ("爵士", [0xA0_6E_3C, 0x62_3E_24], SfIcon::Albums),
    ("韩国流行", [0xE0_60_54, 0xA4_32_54], SfIcon::ListenTogetherPeople),
];

/// A result on the overview, by its place in the list it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopHit {
    Song(usize),
    Artist(usize),
    Album(usize),
    Playlist(usize),
}

/// How well a title answers the query (lowercase): 3 the same, 2 starts with it, 1 contains it.
fn title_rank(title: &str, query: &str) -> u8 {
    let title = title.trim().to_lowercase();
    if query.is_empty() {
        0
    } else if title == query {
        3
    } else if title.starts_with(query) {
        2
    } else {
        u8::from(title.contains(query))
    }
}

/// Whether the overview begins with the mixed "Top Results". Those are for the catalogue of a
/// service; songs and folders of one's own have no charts.
fn has_top_hits(backend: PlaybackBackend) -> bool {
    !matches!(backend, PlaybackBackend::Bilibili | PlaybackBackend::Local)
}

/// The mixed list on the overview: the best title match first, then the services' own order with
/// the types taking turns. A second artist or playlist shows only when its name fits the query.
fn pick_top_hits(
    query: &str,
    artists: &[MediaCardItem],
    songs: &[AgentTrackInput],
    albums: &[MediaCardItem],
    playlists: &[MediaCardItem],
    max: usize,
) -> Vec<TopHit> {
    use TopHit::*;
    let query = query.trim().to_lowercase();
    let rank = |hit: &TopHit| match *hit {
        Song(i) => songs.get(i).map(|s| title_rank(&s.name, &query)),
        Artist(i) => artists.get(i).map(|c| title_rank(&c.title, &query)),
        Album(i) => albums.get(i).map(|c| title_rank(&c.title, &query)),
        Playlist(i) => playlists.get(i).map(|c| title_rank(&c.title, &query)),
    };
    let order = [
        Artist(0), Song(0), Album(0), Song(1), Playlist(0), Song(2), Album(1), Song(3), Album(2),
    ];
    let mut hits: Vec<TopHit> = order.into_iter().filter(|h| rank(h).is_some()).collect();
    hits.extend([Artist(1), Playlist(1)].into_iter().filter(|h| rank(h).is_some_and(|r| r > 0)));
    let mut best = 0;
    for (i, hit) in hits.iter().enumerate() {
        if rank(hit) > rank(&hits[best]) {
            best = i;
        }
    }
    if best > 0 {
        let hit = hits.remove(best);
        hits.insert(0, hit);
    }
    hits.truncate(max);
    hits
}

/// `(columns, tile width)` of the mixed result grid.
fn tile_columns(w: f32) -> (usize, f32) {
    let cols = if w >= 860.0 {
        3
    } else if w >= 540.0 {
        2
    } else {
        1
    };
    (cols, (w - TILE_GAP * (cols - 1) as f32) / cols as f32)
}

/// Tiles shown before the rest needs its own list: two rows, or four on a single column.
fn tile_cap(w: f32) -> usize {
    match tile_columns(w).0 {
        1 => 4,
        cols => cols * 2,
    }
}

/// Type word under a result; services name the same thing differently.
fn kind_word(kind: &str, fallback: &'static str) -> &'static str {
    let k = kind.to_ascii_lowercase();
    if k.contains("artist") || k == "bili-up" {
        "艺人"
    } else if k.contains("playlist") {
        "播放列表"
    } else if k.contains("album") {
        "专辑"
    } else if k.contains("station") {
        "电台"
    } else {
        fallback
    }
}

struct Tile<'a> {
    key: &'a str,
    title: &'a str,
    detail: &'a str,
    kind: &'static str,
    artwork: Option<&'a str>,
    round: bool,
    /// The song is playing now, or being fetched.
    current: bool,
    loading: bool,
    play: Option<UiAction>,
}

impl AppUi {
    pub(in crate::app_ui) fn draw_search_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let bar_w = (w * 0.62).clamp(240.0, 640.0).min(w);
        let bar = RectF::new(x0 + (w - bar_w) * 0.5, y + 6.0, bar_w, 44.0);
        self.draw_music_search_box(r, bar);
        y = bar.bottom() + 22.0;
        let query = self.search_query.trim().to_string();
        if query.is_empty() {
            return self.draw_search_landing(r, x0, y, w);
        }

        // From the first key on, not only once the request is out.
        let searching = self.search_loading || self.last_search_typed.is_some();
        let busy_w = if searching {
            Self::fitted_w(r, "搜索中...", 12.8, 500, 26.0, 60.0)
        } else {
            0.0
        };
        r.draw_text(
            &format!("“{query}” 的搜索结果"),
            RectF::new(x0, y, (w - busy_w - 12.0).max(120.0), 36.0),
            26.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if searching {
            let bx = x0 + w - busy_w;
            r.draw_loading_spinner(bx + 8.0, y + 18.0, 6.5, self.spinner_phase, Theme::accent());
            r.draw_text(
                "搜索中...",
                RectF::new(bx + 22.0, y + 6.0, busy_w - 22.0, 24.0),
                12.8,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
        }
        y = self.draw_search_filter_chips(r, x0, y + 46.0, w) + 16.0;

        let filter = self.search_filter;
        let local_n = self.search_local_songs.len() + self.search_local_cards.len();
        if filter == SEARCH_FILTER_LIBRARY {
            if local_n == 0 {
                return self.draw_search_nothing(r, x0, y, w, &query);
            }
            return self.draw_search_library_list(r, x0, y, w);
        }

        // Shown at once, before the service answers.
        if filter == 0 && local_n > 0 {
            let cap = tile_cap(w);
            y = self.draw_search_section_header(
                r, x0, y, w, "来自你的资料库", (local_n > cap).then_some((local_n, SEARCH_FILTER_LIBRARY)),
            );
            y = self.draw_search_library_tiles(r, x0, y, w, cap) + 22.0;
        }

        let is_bili = self.settings.playback_backend == PlaybackBackend::Bilibili;
        let has_remote = !self.search_songs.is_empty()
            || !self.search_artists.is_empty()
            || !self.search_albums.is_empty()
            || !self.search_playlists.is_empty();
        if !has_remote {
            if searching {
                if filter == 0 && self.settings.playback_backend != PlaybackBackend::Local {
                    y = self.draw_skeleton_tiles(r, x0, y, w) + 22.0;
                }
                return self.draw_skeleton_track_rows(r, x0, y, w, 5) + 24.0;
            }
            if let Some(err) = self.search_error.clone() {
                return self.draw_empty_state(
                    r,
                    x0,
                    y,
                    w,
                    EmptyState {
                        icon: SfIcon::Search,
                        title: "无法完成搜索",
                        body: &err,
                        actions: vec![("重试", UiAction::RefreshCurrentView)],
                        accent: Theme::accent(),
                    },
                );
            }
            if filter == 0 && local_n > 0 {
                return y;
            }
            y = self.draw_search_nothing(r, x0, y, w, &query);
            if is_bili && self.search_page > 1 {
                // The way back from a page without results.
                y = self.draw_bili_search_pagination_bar(r, x0, y + 6.0, w);
            }
            return y;
        }
        let nothing_of_type = match filter {
            1 => self.search_songs.is_empty(),
            2 => self.search_artists.is_empty(),
            3 => self.search_albums.is_empty(),
            4 => self.search_playlists.is_empty(),
            _ => false,
        };
        if nothing_of_type {
            if searching {
                return self.draw_skeleton_track_rows(r, x0, y, w, 6) + 24.0;
            }
            y = self.draw_search_nothing(r, x0, y, w, &query);
            if is_bili {
                y = self.draw_bili_search_pagination_bar(r, x0, y + 6.0, w);
            }
            return y;
        }

        // The last answer stays, dimmed, until the one for the new text is here.
        let stale = searching && self.search_completed_query != query;
        let opacity = if stale { 0.45 } else { 0.45 + 0.55 * self.local_anim.results_reveal_t };
        let dimmed = opacity < 0.998
            && r.push_opacity_layer(
                RectF::new(x0 - 16.0, 0.0, w + 32.0, r.logical_height()),
                opacity,
            );
        y = self.draw_search_results(r, x0, y, w);
        if dimmed {
            r.pop_layer();
        }
        y
    }

    fn draw_search_results(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let filter = self.search_filter;
        let is_bili = self.settings.playback_backend == PlaybackBackend::Bilibili;
        let songs_cap = if is_bili { 16 } else { 5 };
        let cards_cap = if is_bili { 12 } else { 6 };
        let more = |total: usize, cap: usize, target: u8| {
            (filter == 0 && total > cap).then_some((total, target))
        };

        if filter == 0 && has_top_hits(self.settings.playback_backend) {
            let hits = pick_top_hits(
                &self.search_completed_query,
                &self.search_artists,
                &self.search_songs,
                &self.search_albums,
                &self.search_playlists,
                tile_cap(w),
            );
            // A few results are easier to read in the lists below.
            if hits.len() >= 3 {
                y = self.draw_search_section_header(r, x0, y, w, "热门结果", None);
                y = self.draw_top_hits(r, x0, y, w, &hits) + 22.0;
            }
        }

        if filter <= 1 && !self.search_songs.is_empty() {
            let songs = std::mem::take(&mut self.search_songs);
            let title = "歌曲";
            y = self.draw_search_section_header(r, x0, y, w, title, more(songs.len(), songs_cap, 1));
            let shown = if filter == 0 { songs.len().min(songs_cap) } else { songs.len() };
            y = if self.is_bili_video_mode() {
                self.draw_bili_video_track_grid(r, x0, y, w, &songs[..shown], "bsrch")
            } else {
                self.draw_tracklist_rows(r, x0, y, w, &songs[..shown], TrackListSource::SearchSongs)
            };
            self.search_songs = songs;
            y += 22.0;
        }

        for (id, title, cap) in [
            (2u8, "艺人", 6usize),
            (3, if is_bili { "视频与分 P" } else { "专辑" }, cards_cap),
            (4, if is_bili { "收藏夹与合集" } else { "播放列表" }, 6),
        ] {
            if filter != 0 && filter != id {
                continue;
            }
            let list = std::mem::take(self.search_cards_mut(id));
            if !list.is_empty() {
                y = self.draw_search_section_header(r, x0, y, w, title, more(list.len(), cap, id));
                let shown = if filter == 0 { list.len().min(cap) } else { list.len() };
                y = self.draw_media_card_grid(r, x0, y, w, &list[..shown]) + 22.0;
            }
            *self.search_cards_mut(id) = list;
        }

        if is_bili {
            y = self.draw_bili_search_pagination_bar(r, x0, y + 6.0, w);
        }
        y
    }

    fn search_cards_mut(&mut self, filter: u8) -> &mut Vec<MediaCardItem> {
        match filter {
            2 => &mut self.search_artists,
            3 => &mut self.search_albums,
            _ => &mut self.search_playlists,
        }
    }

    /// Type filters with the number of results behind each name. They wrap on narrow pages.
    fn draw_search_filter_chips(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let playlists = if self.settings.playback_backend == PlaybackBackend::Bilibili {
            "收藏夹"
        } else {
            "播放列表"
        };
        let local_n = self.search_local_songs.len() + self.search_local_cards.len();
        let overview =
            if self.settings.playback_backend == PlaybackBackend::Local { "全部" } else { "热门结果" };
        let chips: [(&str, usize); 6] = [
            (overview, 0),
            ("歌曲", self.search_songs.len()),
            ("艺人", self.search_artists.len()),
            ("专辑", self.search_albums.len()),
            (playlists, self.search_playlists.len()),
            ("资料库", local_n),
        ];
        let mut x = x0;
        for (i, (label, count)) in chips.into_iter().enumerate() {
            let selected = self.search_filter == i as u8;
            if i as u8 == SEARCH_FILTER_LIBRARY && count == 0 && !selected {
                continue;
            }
            let name = i18n::translate_ui_text(label);
            let count = if count > 0 { count.to_string() } else { String::new() };
            let name_w = r.measure_single_line_text_width(&name, 12.8, 600).ceil() + 2.0;
            let count_w = if count.is_empty() {
                0.0
            } else {
                r.measure_single_line_text_width(&count, 12.0, 500).ceil() + 8.0
            };
            let chip_w = (name_w + count_w + 28.0).max(56.0);
            if x > x0 && x + chip_w > x0 + w {
                x = x0;
                y += CHIP_H + 8.0;
            }
            let chip = RectF::new(x, y, chip_w, CHIP_H);
            let hov_t = {
                let hov = self.search_pointer_in(chip);
                self.eval_hover_alpha(fnv1a_hover_key("srch_pill", label), hov)
            };
            let accent = Theme::accent();
            let bg = if selected { accent } else { Theme::ink(0.065 + 0.055 * hov_t) };
            r.fill_rounded_rect(chip, CHIP_H * 0.5, bg);
            if !selected && !Theme::is_light() {
                r.stroke_rounded_rect_inset(
                    chip,
                    CHIP_H * 0.5,
                    Theme::ink(0.08 + 0.08 * hov_t),
                    0.9,
                );
            }
            let fg = if selected { label_on(accent) } else { Theme::text_primary() };
            let tx = chip.x + (chip.w - name_w - count_w) * 0.5;
            let weight = if selected { 600 } else { 500 };
            r.draw_text_raw(
                &name,
                RectF::new(tx, chip.y, name_w, chip.h),
                12.8,
                weight,
                fg,
                TextAlign::Left,
                true,
                false,
            );
            if !count.is_empty() {
                r.draw_text_raw(
                    &count,
                    RectF::new(tx + name_w, chip.y, count_w, chip.h),
                    12.0,
                    500,
                    if selected { fg.with_alpha(0.86) } else { Theme::text_secondary() },
                    TextAlign::Right,
                    true,
                    false,
                );
            }
            self.hit_regions.push(HitRegion {
                rect: chip,
                action: UiAction::SetSearchFilter(i as u8),
            });
            x += chip_w + 8.0;
        }
        y + CHIP_H
    }

    fn search_pointer_in(&self, rect: RectF) -> bool {
        self.mouse_pos.1 >= TOP_BAR_GUARD_H && rect.contains(self.mouse_pos.0, self.mouse_pos.1)
    }

    /// Section title; with `more` it links to the full list as `(how many, filter)`.
    fn draw_search_section_header(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        title: &str,
        more: Option<(usize, u8)>,
    ) -> f32 {
        let mut title_w = w;
        if let Some((total, filter)) = more {
            let label = format!("查看全部 ({total}) ›");
            let link_w = Self::fitted_w(r, &label, 12.6, 500, 6.0, 40.0).min(w * 0.5);
            let link = RectF::new(x0 + w - link_w, y - 1.0, link_w, 28.0);
            let hov = self.search_pointer_in(link);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("srch_more", title), hov);
            r.draw_text(
                &label,
                link,
                12.6,
                500,
                Theme::accent().lerp(Theme::text_primary(), hov_t),
                TextAlign::Right,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: link,
                action: UiAction::SetSearchFilter(filter),
            });
            title_w -= link_w + 12.0;
        }
        r.draw_text(
            title,
            RectF::new(x0, y, title_w, 26.0),
            18.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y + 34.0
    }

    /// "No results": for the whole search, or for the chosen type while others have some.
    fn draw_search_nothing(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        query: &str,
    ) -> f32 {
        self.draw_empty_state(
            r,
            x0,
            y,
            w,
            EmptyState {
                icon: SfIcon::Search,
                title: &format!("没有“{query}”的搜索结果"),
                body: "请检查拼写，或换个关键词。",
                actions: if self.search_filter == 0 {
                    Vec::new()
                } else {
                    vec![("显示全部结果", UiAction::SetSearchFilter(0))]
                },
                accent: Theme::accent(),
            },
        )
    }

    fn draw_top_hits(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        hits: &[TopHit],
    ) -> f32 {
        let songs = std::mem::take(&mut self.search_songs);
        let artists = std::mem::take(&mut self.search_artists);
        let albums = std::mem::take(&mut self.search_albums);
        let playlists = std::mem::take(&mut self.search_playlists);
        for (slot, hit) in hits.iter().enumerate() {
            let rect = Self::tile_rect(x0, y, w, slot);
            match *hit {
                TopHit::Song(i) => {
                    self.draw_song_tile(r, rect, &songs[i], TrackListSource::SearchSongs, i)
                }
                TopHit::Artist(i) => self.draw_card_tile(r, rect, &artists[i], "艺人"),
                TopHit::Album(i) => self.draw_card_tile(r, rect, &albums[i], "专辑"),
                TopHit::Playlist(i) => self.draw_card_tile(r, rect, &playlists[i], "播放列表"),
            }
        }
        self.search_songs = songs;
        self.search_artists = artists;
        self.search_albums = albums;
        self.search_playlists = playlists;
        Self::tiles_bottom(y, w, hits.len())
    }

    /// Up to `cap` library matches: playlists, albums and artists first, then songs.
    fn draw_search_library_tiles(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        cap: usize,
    ) -> f32 {
        let cards = std::mem::take(&mut self.search_local_cards);
        let songs = std::mem::take(&mut self.search_local_songs);
        // Neither kind may push the other out.
        let songs_n = songs.len().min(cap - cards.len().min(cap / 2));
        let cards_n = cards.len().min(cap - songs_n);
        for (slot, card) in cards.iter().take(cards_n).enumerate() {
            self.draw_card_tile(r, Self::tile_rect(x0, y, w, slot), card, "播放列表");
        }
        for (i, song) in songs.iter().take(songs_n).enumerate() {
            let rect = Self::tile_rect(x0, y, w, cards_n + i);
            self.draw_song_tile(r, rect, song, TrackListSource::SearchLocalSongs, i);
        }
        self.search_local_cards = cards;
        self.search_local_songs = songs;
        Self::tiles_bottom(y, w, cards_n + songs_n)
    }

    fn draw_search_library_list(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        if !self.search_local_songs.is_empty() {
            y = self.draw_search_section_header(r, x0, y, w, "歌曲", None);
            let songs = std::mem::take(&mut self.search_local_songs);
            y = self.draw_tracklist_rows(r, x0, y, w, &songs, TrackListSource::SearchLocalSongs);
            self.search_local_songs = songs;
            y += 22.0;
        }
        if !self.search_local_cards.is_empty() {
            y = self.draw_search_section_header(r, x0, y, w, "播放列表、专辑和艺人", None);
            let cards = std::mem::take(&mut self.search_local_cards);
            y = self.draw_media_card_grid(r, x0, y, w, &cards);
            self.search_local_cards = cards;
            y += 22.0;
        }
        y
    }

    fn tile_rect(x0: f32, y: f32, w: f32, slot: usize) -> RectF {
        let (cols, tile_w) = tile_columns(w);
        RectF::new(
            x0 + (slot % cols) as f32 * (tile_w + TILE_GAP),
            y + (slot / cols) as f32 * (TILE_H + TILE_GAP),
            tile_w,
            TILE_H,
        )
    }

    fn tiles_bottom(y: f32, w: f32, count: usize) -> f32 {
        let rows = count.div_ceil(tile_columns(w).0);
        y + rows as f32 * (TILE_H + TILE_GAP) - if rows > 0 { TILE_GAP } else { 0.0 }
    }

    fn draw_skeleton_tiles(&self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        let cap = tile_cap(w);
        for slot in 0..cap {
            let rect = Self::tile_rect(x0, y, w, slot);
            let a = self.skeleton_pulse_alpha(slot as f32 * 0.28);
            r.fill_rounded_rect(rect, 14.0, Theme::ink(a * 0.55));
            let art = RectF::new(rect.x + 8.0, rect.y + 8.0, TILE_H - 16.0, TILE_H - 16.0);
            r.fill_rounded_rect(art, 8.0, Theme::ink(a * 1.25));
            let tx = art.right() + 12.0;
            let tw = (rect.right() - tx - 16.0).max(40.0);
            r.fill_rounded_rect(RectF::new(tx, rect.y + 20.0, tw * 0.62, 12.0), 5.5, Theme::ink(a * 1.3));
            r.fill_rounded_rect(RectF::new(tx, rect.y + 41.0, tw * 0.40, 10.0), 4.5, Theme::ink(a));
        }
        Self::tiles_bottom(y, w, cap)
    }

    fn draw_song_tile(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        song: &AgentTrackInput,
        source: TrackListSource,
        index: usize,
    ) {
        let id = song.effective_adam_id_str();
        let is_this = |other: Option<&str>| {
            other.is_some_and(|o| !o.is_empty() && (o == id || o == song.id))
        };
        let tile = Tile {
            key: if id.is_empty() { &song.name } else { id },
            title: &song.name,
            detail: &song.artist_name,
            kind: "歌曲",
            artwork: song.artwork_url.as_deref(),
            round: false,
            current: is_this(self.smtc.adam_id.as_deref()),
            loading: self.playback_loading
                && is_this(self.playback_loading_track_id.as_deref()),
            play: None,
        };
        // The whole tile plays, so the action itself needs no separate button.
        self.draw_result_tile(r, rect, tile, UiAction::PlayTrackList { source, index });
    }

    fn draw_card_tile(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        card: &MediaCardItem,
        fallback_kind: &'static str,
    ) {
        let round = is_artist_media_kind(&card.kind);
        let art = Self::tile_art_rect(rect);
        let tile = Tile {
            key: &card.id,
            title: &card.title,
            detail: if round { "" } else { &card.subtitle },
            kind: kind_word(&card.kind, fallback_kind),
            artwork: card.artwork_url.as_deref(),
            round,
            current: false,
            loading: false,
            play: (!round).then(|| UiAction::PlayContainer {
                kind: card.kind.clone(),
                id: card.id.clone(),
                shuffle: false,
            }),
        };
        let open = UiAction::OpenContainerFromCard {
            kind: card.kind.clone(),
            id: card.id.clone(),
            title_hint: card.title.clone(),
            artwork_url: card.artwork_url.clone(),
            motion_video_url: None,
            card_rect: art,
            card_radius: if round { art.w * 0.5 } else { 8.0 },
        };
        self.draw_result_tile(r, rect, tile, open);
    }

    fn tile_art_rect(rect: RectF) -> RectF {
        RectF::new(rect.x + 8.0, rect.y + 8.0, rect.h - 16.0, rect.h - 16.0)
    }

    fn draw_result_tile(&mut self, r: &mut D2DRenderer, rect: RectF, tile: Tile, open: UiAction) {
        if rect.bottom() < -80.0 || rect.y > r.logical_height() + 80.0 {
            return;
        }
        let hov = self.search_pointer_in(rect);
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("srch_tile", tile.key), hov);
        r.fill_rounded_rect(rect, 14.0, Theme::ink(0.045 + 0.05 * hov_t));

        let art = Self::tile_art_rect(rect);
        let radius = if tile.round { art.w * 0.5 } else { 8.0 };
        let mut drew = false;
        if let Some(url) = tile.artwork.filter(|u| !u.is_empty()) {
            self.request_artwork_sized(r, url, false, 160);
            drew = r.draw_rounded_artwork(url, false, art, radius, 1.0);
        }
        if !drew {
            r.fill_rounded_rect(art, radius, Theme::bg_tertiary());
            let icon = if tile.round {
                SfIcon::Mic
            } else if tile.kind == "歌曲" {
                SfIcon::MusicNote
            } else {
                SfIcon::Albums
            };
            r.draw_icon(icon, art.inset(17.0, 17.0), Theme::text_muted());
        }
        if tile.loading {
            r.fill_rounded_rect(art, radius, Color::rgba(0, 0, 0, 0.46));
            let white = Color::rgb(255, 255, 255);
            r.draw_loading_spinner(art.center_x(), art.center_y(), 7.0, self.spinner_phase, white);
        } else if hov_t > 0.01 && !tile.round {
            r.fill_rounded_rect(art, radius, Color::rgba(0, 0, 0, 0.42 * hov_t));
            r.draw_icon(
                SfIcon::Play,
                RectF::new(art.center_x() - 8.0, art.center_y() - 9.0, 18.0, 18.0),
                Color::rgba(255, 255, 255, hov_t),
            );
        }
        r.stroke_rounded_rect_inset(art, radius, Theme::ink(0.10), 0.9);

        let tx = art.right() + 12.0;
        let chevron_w = if tile.round { 22.0 } else { 0.0 };
        let tw = (rect.right() - tx - 12.0 - chevron_w).max(20.0);
        r.draw_text_raw(
            tile.title,
            RectF::new(tx, rect.y + 16.0, tw, 20.0),
            14.0,
            600,
            if tile.current { Theme::accent() } else { Theme::text_primary() },
            TextAlign::Left,
            true,
            false,
        );
        let kind = i18n::translate_ui_text(tile.kind);
        let detail = tile.detail.trim();
        let line = if detail.is_empty() || detail == tile.kind || detail == kind {
            kind.into_owned()
        } else {
            format!("{kind} · {detail}")
        };
        r.draw_text_raw(
            &line,
            RectF::new(tx, rect.y + 37.0, tw, 18.0),
            12.2,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        if tile.round {
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(rect.right() - 26.0 + 2.0 * hov_t, rect.center_y() - 6.0, 12.0, 12.0),
                Theme::text_muted().lerp(Theme::text_primary(), hov_t),
            );
        }
        self.hit_regions.push(HitRegion { rect, action: open });
        if let Some(action) = tile.play {
            self.hit_regions.push(HitRegion { rect: art, action });
        }
    }

    /// Before anything is typed: recent searches, then categories to start from.
    fn draw_search_landing(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let backend = self.settings.playback_backend;
        let hint = match backend {
            PlaybackBackend::Bilibili => "也可粘贴 BV 号或 B 站链接",
            PlaybackBackend::Spotify => "也可粘贴 Spotify 链接",
            _ => "搜索歌曲、专辑或艺人",
        };
        let offline = backend == PlaybackBackend::Local;
        if offline && self.search_recent_queries.is_empty() {
            return self.draw_empty_state(
                r,
                x0,
                y + 8.0,
                w,
                EmptyState {
                    icon: SfIcon::Search,
                    title: "搜索本地音乐",
                    body: hint,
                    actions: Vec::new(),
                    accent: Theme::accent(),
                },
            );
        }
        r.draw_text(
            hint,
            RectF::new(x0, y, w, 22.0),
            13.5,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        y += 34.0;
        if !self.search_recent_queries.is_empty() {
            y = self.draw_recent_searches(r, x0, y, w) + 30.0;
        }
        if offline {
            return y;
        }
        y = self.draw_search_section_header(r, x0, y, w, "浏览类别", None);
        self.draw_search_categories(r, x0, y, w) + 20.0
    }

    fn draw_recent_searches(&mut self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let clear_w = Self::fitted_w(r, "清除", 13.0, 500, 8.0, 40.0);
        let clear = RectF::new(x0 + w - clear_w, y - 1.0, clear_w, 28.0);
        let clear_hov = self.search_pointer_in(clear);
        let clear_t = self.eval_hover_alpha(fnv1a_hover_key("srch_rec", "\u{1}clear"), clear_hov);
        r.draw_text(
            "清除",
            clear,
            13.0,
            500,
            Theme::accent().lerp(Theme::text_primary(), clear_t),
            TextAlign::Right,
            true,
            false,
        );
        self.hit_regions.push(HitRegion { rect: clear, action: UiAction::ClearRecentSearches });
        r.draw_text(
            "最近搜索",
            RectF::new(x0, y, w - clear_w - 12.0, 26.0),
            18.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y += 36.0;

        const CLOSE_W: f32 = 28.0;
        let recent = std::mem::take(&mut self.search_recent_queries);
        let mut x = x0;
        for query in &recent {
            let text_w = r.measure_single_line_text_width(query, 13.0, 500).ceil() + 2.0;
            let chip_w = (text_w + 14.0 + CLOSE_W + 2.0).min(260.0).min(w);
            if x > x0 && x + chip_w > x0 + w {
                x = x0;
                y += CHIP_H + 8.0;
            }
            let chip = RectF::new(x, y, chip_w, CHIP_H);
            let close = RectF::new(chip.right() - CLOSE_W, y, CLOSE_W, CHIP_H);
            let hov = self.search_pointer_in(chip);
            let key = fnv1a_hover_key("srch_rec", query);
            let hov_t = self.eval_hover_alpha(key, hov);
            let close_hov = self.search_pointer_in(close);
            let close_t = self.eval_hover_alpha(key ^ 0x584D_4152, close_hov);
            r.fill_rounded_rect(chip, CHIP_H * 0.5, Theme::ink(0.07 + 0.05 * hov_t));
            if !Theme::is_light() {
                r.stroke_rounded_rect_inset(chip, CHIP_H * 0.5, Theme::ink(0.10), 0.9);
            }
            r.draw_text_raw(
                query,
                RectF::new(chip.x + 14.0, chip.y, chip.w - 14.0 - CLOSE_W, chip.h),
                13.0,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            if close_t > 0.005 {
                r.fill_circle(
                    close.center_x() - 1.0,
                    close.center_y(),
                    9.0,
                    Theme::ink(0.12 * close_t),
                );
            }
            r.draw_icon(
                SfIcon::WinClose,
                RectF::new(close.center_x() - 5.0, close.center_y() - 4.0, 8.0, 8.0),
                Theme::text_muted().lerp(Theme::text_primary(), close_t),
            );
            self.hit_regions.push(HitRegion {
                rect: RectF::new(chip.x, chip.y, chip.w - CLOSE_W, chip.h),
                action: UiAction::RunSearchQuery(query.clone()),
            });
            self.hit_regions.push(HitRegion {
                rect: close,
                action: UiAction::RemoveRecentSearch(query.clone()),
            });
            x += chip_w + 8.0;
        }
        self.search_recent_queries = recent;
        y + CHIP_H
    }

    fn draw_search_categories(&mut self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        const GAP: f32 = 14.0;
        const TILE: f32 = 96.0;
        let backend = self.settings.playback_backend;
        let list = if backend == PlaybackBackend::Bilibili { &BILI_CATEGORIES } else { &CATEGORIES };
        // The services with a Chinese catalogue find more with the Chinese word.
        let chinese = matches!(
            backend,
            PlaybackBackend::NetEase
                | PlaybackBackend::QQMusic
                | PlaybackBackend::KuGou
                | PlaybackBackend::Bilibili
                | PlaybackBackend::CustomSource
        );
        let cols = ((w + GAP) / (176.0 + GAP)).floor().clamp(2.0, 6.0) as usize;
        let tile_w = (w - GAP * (cols - 1) as f32) / cols as f32;
        let rgb = |c: u32| Color::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        let win_h = r.logical_height();
        // Full rows only.
        let count = list.len() / cols * cols;
        for (i, &(name, [top, bottom], icon)) in list.iter().take(count).enumerate() {
            let rect = RectF::new(
                x0 + (i % cols) as f32 * (tile_w + GAP),
                y + (i / cols) as f32 * (TILE + GAP),
                tile_w,
                TILE,
            );
            if rect.bottom() < 0.0 || rect.y > win_h {
                continue;
            }
            let hov = self.search_pointer_in(rect);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("srch_cat", name), hov);
            r.fill_linear_gradient_rect(
                rect, 14.0, rect.x, rect.y, rect.right(), rect.bottom(), rgb(top), rgb(bottom),
            );
            r.draw_icon(
                icon,
                RectF::new(rect.right() - 58.0, rect.y + 12.0, 44.0, 44.0),
                Color::rgba(255, 255, 255, 0.26 + 0.10 * hov_t),
            );
            let veil = if hov && self.mouse_down {
                Color::rgba(0, 0, 0, 0.16)
            } else {
                Color::rgba(255, 255, 255, 0.09 * hov_t)
            };
            if veil.a > 0.004 {
                r.fill_rounded_rect(rect, 14.0, veil);
            }
            let label = i18n::ui_label(name);
            r.draw_text_raw(
                &label,
                RectF::new(rect.x + 14.0, rect.bottom() - 36.0, rect.w - 28.0, 24.0),
                16.0,
                700,
                Color::rgb(255, 255, 255),
                TextAlign::Left,
                true,
                false,
            );
            let query = if chinese { name.to_string() } else { label.into_owned() };
            self.hit_regions.push(HitRegion { rect, action: UiAction::RunSearchQuery(query) });
        }
        y + (count / cols) as f32 * (TILE + GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_catalogue_of_a_service_has_top_results() {
        assert!(!has_top_hits(PlaybackBackend::Local));
        assert!(!has_top_hits(PlaybackBackend::Bilibili));
        for be in [PlaybackBackend::AppleMusicNative, PlaybackBackend::NetEase, PlaybackBackend::QQMusic] {
            assert!(has_top_hits(be));
        }
    }

    fn card(kind: &str, title: &str) -> MediaCardItem {
        MediaCardItem { kind: kind.into(), id: title.into(), title: title.into(), ..Default::default() }
    }

    fn song(name: &str) -> AgentTrackInput {
        AgentTrackInput { id: name.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn best_title_match_leads_and_types_take_turns() {
        let artists = [card("artists", "Someone Else"), card("artists", "Nobody")];
        let songs = [song("Red (Live)"), song("Red"), song("Blue")];
        let albums = [card("albums", "Greatest")];
        let hits = pick_top_hits("red", &artists, &songs, &albums, &[], 6);
        assert_eq!(hits[0], TopHit::Song(1), "the exact title comes first");
        assert_eq!(
            hits[1..],
            [TopHit::Artist(0), TopHit::Song(0), TopHit::Album(0), TopHit::Song(2)],
            "the rest keeps its order, without the unrelated second artist"
        );
        assert_eq!(pick_top_hits("nobody", &artists, &songs, &albums, &[], 2)[0], TopHit::Artist(1));
        assert!(pick_top_hits("x", &[], &[], &[], &[], 6).is_empty());
    }

    #[test]
    fn tiles_stay_inside_the_page_at_every_width() {
        for w in [300.0f32, 539.0, 540.0, 860.0, 1500.0] {
            let cap = tile_cap(w);
            for slot in 0..cap {
                let t = AppUi::tile_rect(20.0, 0.0, w, slot);
                assert!(t.x >= 20.0 && t.right() <= 20.0 + w + 0.01, "w {w} slot {slot}: {t:?}");
                assert!(t.bottom() <= AppUi::tiles_bottom(0.0, w, cap) + 0.01);
            }
        }
    }
}
