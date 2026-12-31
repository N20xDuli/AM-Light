//! Draws screens with made-up offline data into PNG files, to look at. Not a check:
//! `cargo test --lib ui_gallery -- --ignored --nocapture --test-threads=1`
//!
//! `AM_LIGHT_GALLERY_DIR` output folder, `_SCENES` names separated by commas (`lyrics*` works, empty
//! means all, `list` prints them), `_SIZE=1280x820`, `_DPI=1.0`, `_THEME=dark|light`,
//! `_COVER=blue` (`lyrics_menu_bright`), `_LANG=zh|tw|en|ja|ko`, `_STYLE=liquid|frosted|solid`, `_PAUSED=1`, `_FRAMES=12` (motion strips).
use super::*;
use super::settings_nav::{SettingsDetailPage, SettingsSectionId};
use crate::bili_sponsorblock::SponsorBlockCategory;
use crate::backends::{HomeSection, HomeSectionLayout, PlatformCard, ShelfMoreTarget};
use crate::comments::{
    CommentPlatform, CommentSortTab, CommentsPageResult, SongCommentItem, COMMENTS_PAGE_SIZE,
};
use crate::lyrics::{LyricLine, LyricSyllable};

const COVERS: usize = 16;
const DT: f32 = 1.0 / 60.0;

type SceneFn = fn(&mut Stage);

/// Name and setup. Every scene starts from a new `AppUi` that is playing a song.
const SCENES: &[(&str, SceneFn)] = &[
    ("home", |s| s.home()),
    ("home_scrolled", |s| {
        s.home();
        s.scroll(620.0);
    }),
    ("home_editorial", |s| {
        s.ui.home_shelves = s.shelves();
        s.route(PageRoute::Home);
    }),
    ("home_card_hover", |s| {
        s.home();
        s.frames(4);
        s.hover(|a| matches!(a, UiAction::OpenContainerFromCard { .. }));
    }),
    ("home_loading", |s| s.route(PageRoute::Home)),
    ("discover", |s| {
        s.ui.browse_shelves = s.shelves();
        s.route(PageRoute::Browse);
    }),
    ("radio", |s| {
        s.ui.radio_shelves = s.radio_shelves();
        s.route(PageRoute::Radio);
    }),
    ("recent", |s| s.recent()),
    ("recent_empty", |s| s.route(PageRoute::LibRecent)),
    ("search_empty", |s| {
        s.ui.search_recent_queries = strings(&["Lumen Orchestra", "晴れた日に", "深夜自习室", "lo-fi"]);
        s.route(PageRoute::Search);
    }),
    ("search_results", |s| s.search("night")),
    ("search_local", |s| {
        s.ui.settings.playback_backend = PlaybackBackend::Local;
        s.search("night");
    }),
    ("search_songs", |s| {
        s.search("night");
        s.ui.search_filter = 1;
    }),
    ("search_none", |s| {
        s.route(PageRoute::Search);
        s.ui.search_query = "qwertyuiop".into();
        s.ui.search_completed_query = "qwertyuiop".into();
        s.ui.last_dispatched_query = "qwertyuiop".into();
    }),
    ("lib_songs", |s| s.route(PageRoute::LibSongs)),
    ("lib_songs_hover", |s| {
        s.route(PageRoute::LibSongs);
        s.frames(4);
        s.at(700.0, 430.0);
    }),
    ("lib_albums", |s| s.route(PageRoute::LibAlbums)),
    ("lib_artists", |s| s.route(PageRoute::LibArtists)),
    ("lib_playlists", |s| s.route(PageRoute::LibPlaylists)),
    ("lib_empty", |s| {
        s.ui.lib_songs.clear();
        s.ui.local_songs.clear();
        s.ui.lib_cards.clear();
        s.route(PageRoute::LibSongs);
    }),
    ("lib_albums_empty", |s| {
        s.ui.lib_cards.clear();
        s.route(PageRoute::LibAlbums);
    }),
    ("cover_flow", |s| {
        s.route(PageRoute::LibAlbums);
        s.ui.albums_cover_flow = true;
        s.ui.cover_flow_target = 5;
        s.ui.cover_flow_index = 5.0;
    }),
    ("album", |s| s.album()),
    ("album_scrolled", |s| {
        s.album();
        s.scroll(360.0);
    }),
    ("album_loading", |s| {
        s.album();
        s.ui.detail_data = None;
        s.ui.detail_loading = true;
    }),
    ("album_error", |s| {
        s.album();
        s.ui.detail_data = None;
        s.ui.detail_error = Some("request timed out".into());
    }),
    ("playlist", |s| s.playlist()),
    ("playlist_scrolled", |s| {
        s.playlist();
        s.scroll(500.0);
    }),
    ("artist", |s| s.artist()),
    ("artist_scrolled", |s| {
        s.artist();
        s.scroll(560.0);
    }),
    ("local", |s| s.local(LocalMusicSubTab::Songs)),
    ("local_albums", |s| s.local(LocalMusicSubTab::Albums)),
    ("local_artists", |s| s.local(LocalMusicSubTab::Artists)),
    ("local_folders", |s| s.local(LocalMusicSubTab::Folders)),
    ("local_batch", |s| {
        s.local(LocalMusicSubTab::Songs);
        s.act(UiAction::EnterLocalBatchMode);
        s.act(UiAction::LocalBatchToggleTrack("g:3".into()));
        s.act(UiAction::LocalBatchToggleTrack("g:5".into()));
    }),
    ("local_empty", |s| {
        s.ui.local_songs.clear();
        s.ui.lib_songs.clear();
        s.ui.local_lib_rev += 1;
        s.local(LocalMusicSubTab::Songs);
    }),
    ("downloads", |s| {
        s.ui.downloads_info = downloads();
        s.route(PageRoute::LibDownloads);
    }),
    ("downloads_empty", |s| s.route(PageRoute::LibDownloads)),
    ("sidebar_collapsed", |s| {
        s.home();
        s.act(UiAction::ToggleSidebar);
    }),
    ("sidebar_edit", |s| {
        s.home();
        s.act(UiAction::ToggleSidebarEdit);
    }),
    ("sidebar_footer", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::ToggleSidebarFooterPopover);
    }),
    ("sidebar_sections_closed", |s| {
        s.home();
        s.act(UiAction::ToggleSectionLibrary);
        s.act(UiAction::ToggleSectionPlaylists);
    }),
    ("minimal", |s| s.minimal()),
    ("minimal_list", |s| {
        s.minimal();
        s.act(UiAction::MinimalOpenRoute(PageRoute::LibSongs));
    }),
    ("player_idle", |s| {
        s.home();
        s.ui.smtc = SmtcState::default();
        s.ui.current_lyrics = None;
    }),
    ("player_long_title", |s| {
        s.home();
        s.ui.smtc.title = "A Very Long Song Title That Goes On (feat. Somebody Else) [2026 Remastered Edition]".into();
        s.ui.smtc.artist = "The International Philharmonic Lumen Orchestra & Friends".into();
    }),
    ("player_loading", |s| {
        s.home();
        s.ui.playback_loading = true;
        s.ui.playback_loading_started = Some(Instant::now());
    }),
    ("queue", |s| {
        s.home();
        s.queue();
        s.frames(3);
        s.act(UiAction::ToggleQueuePopover);
    }),
    ("queue_empty", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::ToggleQueuePopover);
    }),
    ("volume", |s| {
        s.home();
        s.frames(3);
        let icon = s.ui.volume_popover_anchor;
        s.at(icon.center_x(), icon.center_y());
    }),
    ("output_devices", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::ToggleOutputDevicePopover);
        s.ui.devices = devices();
    }),
    ("more", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::ToggleMorePopover);
    }),
    ("context_menu", |s| {
        s.route(PageRoute::LibSongs);
        s.frames(3);
        s.context_menu();
    }),
    ("context_menu_playlists", |s| {
        s.route(PageRoute::LibSongs);
        s.frames(3);
        s.context_menu();
        s.act(UiAction::ToggleContextPlaylistSubmenu);
    }),
    ("context_menu_detail_sort", |s| {
        s.playlist();
        s.frames(3);
        s.click(|a| matches!(a, UiAction::OpenDetailContextMenu { .. }));
        s.frames(3);
        s.act(UiAction::ToggleContextSortSubmenu);
    }),
    ("lyrics_menu", |s| s.lyrics_menu(ContextMenuTarget::NowPlaying)),
    ("lyrics_menu_bright", |s| {
        s.lyrics(word_lyrics());
        s.ui.smtc.artwork_url = Some(art(if env("COVER").is_empty() { 6 } else { 2 }));
        s.frames(40);
        let more = s.ui.lyrics_view.hit_zones.iter().find_map(|z| match z.action {
            LyricsHitAction::OpenMoreMenu(button) => Some(button),
            _ => None,
        });
        let button = more.expect("the lyrics page has a menu button");
        s.ui.context_menu = Some(ContextMenuState::new(button, ContextMenuTarget::NowPlaying, true));
    }),
    ("lyrics_menu_display", |s| {
        s.lyrics_menu(ContextMenuTarget::NowPlaying);
        s.act(UiAction::ToggleContextDisplaySubmenu);
    }),
    ("lyrics_menu_translate", |s| s.lyrics_menu(ContextMenuTarget::LyricsTranslate)),
    ("toast", |s| {
        s.home();
        s.toast("已添加到播放列表“Late Night Study”", false);
    }),
    ("toast_error", |s| {
        s.home();
        s.toast("无法连接到服务器：请求超时，请检查网络后重试。如果问题持续存在，请在设置中检查代理。", true);
    }),
    ("modal_close", |s| {
        s.home();
        s.frames(3);
        s.ui.close_prompt_open = true;
    }),
    ("modal_confirm", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::AskBefore(Box::new(UiAction::ClearLocalPlayHistory)));
    }),
    ("modal_playlist_name", |s| {
        s.local(LocalMusicSubTab::Playlists);
        s.frames(3);
        s.act(UiAction::LocalPlaylist(LocalPlaylistAction::New(Vec::new())));
    }),
    ("modal_transfer", |s| {
        s.playlist();
        s.frames(3);
        s.ui.transfer_modal = Some(transfer(s.tracks(0..14), false));
    }),
    ("modal_transfer_done", |s| {
        s.playlist();
        s.frames(3);
        s.ui.transfer_modal = Some(transfer(s.tracks(0..14), true));
    }),
    ("modal_update", |s| {
        s.home();
        s.frames(3);
        s.ui.update_modal = Some(update_modal());
    }),
    ("modal_whats_new", |s| {
        s.home();
        s.frames(3);
        s.ui.open_whats_new_modal(PostUpdateSummary {
            version: "0.4.1".into(),
            notes: String::new(),
            installed_at: String::new(),
        });
    }),
    ("modal_artists", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::OpenArtistPicker {
            artists: strings(&["Lumen Orchestra", "Mina Lin", "Haru & The Keys"]),
            source_title: "Aurora Highway".into(),
        });
    }),
    ("modal_listen_together", |s| {
        s.home();
        s.frames(3);
        s.act(UiAction::OpenListenTogetherModal);
    }),
    ("comments", |s| s.comments()),
    ("lyrics", |s| s.lyrics(word_lyrics())),
    ("lyrics_plain", |s| {
        let mut l = word_lyrics();
        for line in &mut l.lines {
            line.syllables.clear();
            line.has_word_sync = false;
            line.translation = None;
        }
        l.is_syllable_synced = false;
        s.lyrics(l);
    }),
    ("lyrics_none", |s| {
        s.lyrics(word_lyrics());
        s.ui.attach_current_lyrics(None);
    }),
    ("lyrics_loading", |s| {
        s.lyrics(word_lyrics());
        s.ui.attach_current_lyrics(None);
        s.ui.lyrics_loading = true;
    }),
    ("lyrics_immersive", |s| {
        s.lyrics(word_lyrics());
        s.act(UiAction::ToggleLyricsImmersiveMode);
    }),
    ("lyrics_hover", |s| {
        s.lyrics(word_lyrics());
        let (x, y) = (s.w * 0.3, s.h * 0.7);
        s.at(x, y);
    }),
    ("lyrics_queue", |s| {
        s.queue();
        s.lyrics(word_lyrics());
        s.frames(3);
        s.act(UiAction::ToggleQueuePopover);
    }),
    ("visualizer", |s| s.route(PageRoute::Visualizer)),
    ("settings", |s| s.route(PageRoute::Settings)),
    ("settings_general", |s| s.settings(SettingsSectionId::General)),
    ("settings_sources", |s| s.settings(SettingsSectionId::Sources)),
    ("settings_audio", |s| s.settings(SettingsSectionId::Audio)),
    ("settings_library", |s| s.settings(SettingsSectionId::Library)),
    ("settings_appearance", |s| s.settings(SettingsSectionId::Appearance)),
    ("settings_lyrics", |s| s.settings(SettingsSectionId::Lyrics)),
    ("settings_advanced", |s| s.settings(SettingsSectionId::Advanced)),
    ("settings_about", |s| s.settings(SettingsSectionId::About)),
    ("settings_hotkeys", |s| s.settings_detail(SettingsDetailPage::Hotkeys)),
    ("settings_colors", |s| s.settings_detail(SettingsDetailPage::CustomColors)),
    ("settings_background", |s| s.settings_detail(SettingsDetailPage::AppBackground)),
    ("settings_background_media", |s| {
        s.ui.settings.custom_bg_mode = CustomBgMode::CustomMedia;
        s.ui.settings.custom_bg_path = "C:\\Pictures\\wallpaper.png".to_string();
        s.settings_detail(SettingsDetailPage::AppBackground);
    }),
    ("settings_material", |s| s.settings_detail(SettingsDetailPage::Material)),
    ("settings_typography", |s| s.settings_detail(SettingsDetailPage::Typography)),
    ("settings_motion", |s| s.settings_detail(SettingsDetailPage::Motion)),
    ("settings_desktop_lyrics", |s| s.settings_detail(SettingsDetailPage::DesktopLyrics)),
    ("settings_cache", |s| s.settings_detail(SettingsDetailPage::Cache)),
    ("settings_custom_sources", |s| s.settings_detail(SettingsDetailPage::CustomSources)),
    ("settings_plugins", |s| s.settings_detail(SettingsDetailPage::Plugins)),
    ("settings_bili", |s| s.settings_detail(SettingsDetailPage::BiliPlayback)),
    ("settings_window", |s| {
        s.home();
        s.frames(3);
        s.ui.open_settings_overlay(None);
    }),
    ("settings_window_appearance", |s| {
        s.home();
        s.frames(3);
        s.ui.open_settings_overlay(Some(SettingsSectionId::Appearance));
    }),
    ("custom_source_home", |s| {
        s.ui.settings.playback_backend = PlaybackBackend::CustomSource;
        s.route(PageRoute::Home);
    }),
    ("bili_home", |s| s.bili(PageRoute::Home)),
    ("bili_favorites", |s| s.bili(PageRoute::BiliFavorites)),
    ("bili_dynamic", |s| s.bili(PageRoute::BiliDynamic)),
    ("bili_messages", |s| s.bili(PageRoute::BiliMessages)),
    ("bili_video", |s| s.bili_video()),
    ("bili_video_skipped", |s| {
        s.bili_video();
        s.skip_segments();
        s.ui.bili_video_stage.sponsor_undo_toast = Some(page_bili_video::BiliSponsorSkipToast {
            uuid: "s1".into(),
            category: SponsorBlockCategory::Sponsor,
            from_sec: 30.0,
            to_sec: 68.0,
            created_at: Instant::now(),
        });
    }),
    ("bili_video_menu", |s| {
        s.bili_video();
        s.skip_segments();
        s.ui.bili_video_stage.sponsor_prompt_seg =
            s.ui.bili_video_stage.sponsor_segments.get(1).cloned();
        s.frames(3);
        s.act(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::PlayerSettings));
    }),
    ("bili_video_danmaku", |s| {
        s.bili_video();
        s.frames(3);
        s.act(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::DanmakuSettings));
    }),
    ("bili_video_words", |s| {
        s.bili_video();
        s.ui.settings.bili_danmaku_blocklist_enabled = true;
        s.ui.settings.bili_danmaku_blocklist =
            strings(&["前方高能", "/233+/i", "剧透", "第一", "签到打卡", "火钳刘明", "/^[0-9]+$/"]);
        s.ui.bili_video_stage.dm_settings_tab = 1;
        s.frames(3);
        s.act(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::DanmakuSettings));
    }),
    ("bili_video_comments_end", |s| {
        s.bili_video();
        s.ui.bili_video_stage.comments_more_error = Some("timeout".into());
        s.frames(3);
        s.ui.bili_video_stage.left_scroll_target_y = 9000.0;
    }),
];

/// Name, what is on screen before, and what starts the change.
const STRIPS: &[(&str, SceneFn, SceneFn)] = &[
    ("move_route", |s| s.home(), |s| s.act(UiAction::Navigate(PageRoute::LibSongs))),
    ("move_album_open", |s| s.home(), |s| {
        s.click(|a| matches!(a, UiAction::OpenContainerFromCard { .. }));
        let data = s.album_data();
        s.ui.detail_data = Some(data);
        s.ui.detail_loading = false;
    }),
    ("move_lyrics_open", |s| s.home(), |s| s.act(UiAction::ToggleLyricsOverlay)),
    ("move_lyrics_close", |s| s.lyrics(word_lyrics()), |s| s.act(UiAction::ToggleLyricsOverlay)),
    ("move_lyrics_open_album", |s| s.album(), |s| s.act(UiAction::ToggleLyricsOverlay)),
    ("move_lyrics_lines", |s| s.lyrics(word_lyrics()), |s| s.play_from(63.8)),
    ("move_queue", |s| {
        s.home();
        s.queue();
    }, |s| s.act(UiAction::ToggleQueuePopover)),
    ("move_sidebar_footer", |s| s.home(), |s| s.act(UiAction::ToggleSidebarFooterPopover)),
    ("move_more", |s| s.home(), |s| s.act(UiAction::ToggleMorePopover)),
    ("move_context_menu", |s| s.route(PageRoute::LibSongs), |s| s.context_menu()),
    ("move_more_close", |s| {
        s.home();
        s.act(UiAction::ToggleMorePopover);
    }, |s| s.act(UiAction::ToggleMorePopover)),
    ("move_dialog", |s| s.home(), |s| s.ui.close_prompt_open = true),
    ("move_card_hover", |s| s.home(), |s| {
        s.hover(|a| matches!(a, UiAction::OpenContainerFromCard { .. }));
    }),
    ("move_sidebar", |s| s.home(), |s| s.act(UiAction::ToggleSidebar)),
    ("move_settings_window", |s| s.home(), |s| s.ui.open_settings_overlay(None)),
    ("move_toast", |s| s.home(), |s| s.toast("已添加到资料库", false)),
    ("move_wheel", |s| s.home(), |s| {
        s.at(700.0, 400.0);
        s.ui.on_wheel(-3.0);
    }),
];

struct Stage {
    ui: AppUi,
    r: D2DRenderer,
    w: f32,
    h: f32,
}

impl Stage {
    fn act(&mut self, a: UiAction) {
        self.ui.execute_action(a);
    }

    fn at(&mut self, x: f32, y: f32) {
        self.ui.on_mouse_move(x, y);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.ui.step_and_render_ex(&mut self.r, DT, true);
        }
    }

    /// Draws until movement started by the scene has ended.
    fn settle(&mut self) {
        // Fades of new covers use the clock, not the frame time.
        std::thread::sleep(std::time::Duration::from_millis(200));
        for _ in 0..34 {
            // Hold the song in place, so two runs give the same picture.
            self.ui.playhead_anchor_inst = Instant::now();
            self.ui.step_and_render_ex(&mut self.r, 0.08, true);
        }
    }

    fn find(&self, want: fn(&UiAction) -> bool) -> RectF {
        let hit = self.ui.hit_regions.iter().find(|h| want(&h.action) && h.rect.x >= 0.0);
        hit.expect("the control is not on screen").rect
    }

    fn hover(&mut self, want: fn(&UiAction) -> bool) {
        let c = self.find(want);
        self.at(c.center_x(), c.center_y());
    }

    fn click(&mut self, want: fn(&UiAction) -> bool) {
        let c = self.find(want);
        self.at(c.center_x(), c.center_y());
        self.ui.on_mouse_down(c.center_x(), c.center_y());
        self.ui.on_mouse_up(c.center_x(), c.center_y());
    }

    fn scroll(&mut self, y: f32) {
        self.frames(2);
        self.ui.scroll_y = y.min(self.ui.max_scroll_y);
        self.ui.scroll_target_y = self.ui.scroll_y;
    }

    fn route(&mut self, route: PageRoute) {
        self.ui.route = route;
        self.ui.route_trans = 1.0;
    }

    fn tracks(&self, range: std::ops::Range<usize>) -> Vec<AgentTrackInput> {
        range.map(track).collect()
    }

    fn home(&mut self) {
        self.ui.home_sections = vec![
            section("top", "为你精选", HomeSectionLayout::HomeTopPicks, 0, 6),
            section("recent", "最近播放", HomeSectionLayout::SquareShelf, 4, 10),
            section("songs", "新歌推荐", HomeSectionLayout::TrackGrid, 2, 12),
            section("artists", "常听艺人", HomeSectionLayout::CircularArtists, 6, 8),
            section("stations", "电台", HomeSectionLayout::RadioStationRow, 9, 6),
        ];
        self.route(PageRoute::Home);
    }

    fn shelves(&self) -> Vec<am_api::EditorialShelf> {
        use am_api::EditorialShelfKind as K;
        vec![
            shelf("最新推荐", K::HeroFlowcase, 0, 6),
            shelf("新歌精选", K::TrackGrid, 3, 12),
            shelf("热门播放列表", K::SquareShelf, 6, 10),
            shelf("每周热门 100 首", K::SquareShelf, 1, 8),
        ]
    }

    fn radio_shelves(&self) -> Vec<am_api::EditorialShelf> {
        use am_api::EditorialShelfKind as K;
        vec![
            shelf("正在直播", K::HeroFlowcase, 5, 4),
            shelf("按风格浏览电台", K::RadioStationRow, 2, 9),
            shelf("精选电台", K::SquareShelf, 8, 8),
        ]
    }

    fn recent(&mut self) {
        let mut e: Vec<PlayHistoryEntry> = Vec::new();
        for (i, track) in self.tracks(0..24).into_iter().enumerate() {
            e.push(PlayHistoryEntry {
                track,
                played_at_unix: Some(1_798_000_000 - i as u64 * 5400),
                play_count: Some(30 - i as u64),
                ..Default::default()
            });
        }
        self.ui.recent_history_bundle.recent_tracks = e;
        self.ui.recent_history_bundle.recent_containers =
            (0..8).map(|i| platform_card(i, "albums")).collect();
        self.ui.recent_history_rev += 1;
        self.route(PageRoute::LibRecent);
    }

    fn search(&mut self, q: &str) {
        self.ui.search_query = q.to_string();
        self.ui.search_cursor = q.len();
        self.ui.search_completed_query = q.to_string();
        self.ui.last_dispatched_query = q.to_string();
        self.ui.search_songs = self.tracks(0..20);
        self.ui.search_albums = cards("albums", 0, 10);
        self.ui.search_artists = cards("artists", 4, 8);
        self.ui.search_playlists = cards("playlists", 8, 8);
        self.ui.search_results_rev += 1;
        self.route(PageRoute::Search);
    }

    fn open_detail(&mut self, data: ContainerDetailData) {
        self.ui.pending_detail_id = data.id.clone();
        self.ui.pending_detail_title = data.title.clone();
        self.ui.pending_detail_artwork = data.artwork_url.clone();
        self.route(PageRoute::ContainerDetail {
            kind: data.kind.clone(),
            id: data.id.clone(),
            title_hint: data.title.clone(),
        });
        self.ui.detail_data = Some(data);
        self.ui.detail_loading = false;
        self.ui.detail_data_rev += 1;
    }

    fn album_data(&self) -> ContainerDetailData {
        ContainerDetailData {
            id: "g-0".into(),
            kind: "albums".into(),
            title: "Aurora Highway".into(),
            subtitle: "Lumen Orchestra · 2026".into(),
            description: "一张写给深夜公路的唱片：合成器铺出远处的极光，弦乐从车窗外缓缓经过。Recorded over two winters, it follows one long drive from dusk to first light.".into(),
            artwork_url: Some(art(0)),
            motion_video_url: None,
            tracks: self
                .tracks(0..14)
                .into_iter()
                .map(|mut t| {
                    t.album_name = "Aurora Highway".into();
                    t.artwork_url = Some(art(0));
                    t
                })
                .collect(),
            related_albums: cards("albums", 3, 8),
            release_sections: Vec::new(),
        }
    }

    fn album(&mut self) {
        let data = self.album_data();
        self.open_detail(data);
    }

    fn playlist(&mut self) {
        self.open_detail(ContainerDetailData {
            id: "pl-4".into(),
            kind: "library-playlists".into(),
            title: "Late Night Study · 深夜自习室".into(),
            subtitle: "我的播放列表".into(),
            description: "专注时听的歌。".into(),
            artwork_url: Some(art(4)),
            motion_video_url: None,
            tracks: self.tracks(0..40),
            related_albums: Vec::new(),
            release_sections: Vec::new(),
        });
    }

    fn artist(&mut self) {
        let part = |key: &str, title: &str, from| ArtistReleaseSection {
            key: key.into(),
            title: title.into(),
            items: cards("albums", from, 8),
        };
        self.open_detail(ContainerDetailData {
            id: "ar-6".into(),
            kind: "artists".into(),
            title: "Mina Lin".into(),
            subtitle: "独立流行".into(),
            description: "Singer-songwriter from Taipei.".into(),
            artwork_url: Some(art(6)),
            motion_video_url: None,
            tracks: self.tracks(0..12),
            related_albums: cards("albums", 0, 10),
            release_sections: vec![part("albums", "专辑", 0), part("singles", "单曲与 EP", 5)],
        });
    }

    fn local(&mut self, tab: LocalMusicSubTab) {
        self.ui.settings.playback_backend = PlaybackBackend::Local;
        self.route(PageRoute::LocalMusic);
        self.act(UiAction::SetLocalMusicSubTab(tab));
    }

    fn minimal(&mut self) {
        self.home();
        self.ui.set_minimal_mode(true);
    }

    fn queue(&mut self) {
        self.ui.test_base_queue = Some(self.tracks(0..18));
        self.ui.play_next_queue = self.tracks(20..22).into();
        self.ui.play_next_queue_ver += 1;
    }

    fn lyrics_menu(&mut self, target: ContextMenuTarget) {
        self.lyrics(word_lyrics());
        self.frames(30);
        self.ui.settings.local_bitperfect_enabled = true;
        let button = RectF::new(self.w - 60.0, 24.0, 32.0, 32.0);
        self.ui.context_menu = Some(ContextMenuState::new(button, target, true));
        self.frames(3);
    }

    fn context_menu(&mut self) {
        let anchor = RectF::new(self.w * 0.55, self.h * 0.35, 1.0, 1.0);
        self.act(UiAction::OpenTrackContextMenu { track: track(2), anchor });
    }

    fn toast(&mut self, text: &str, error: bool) {
        self.ui.banner_text = Some((text.to_string(), error, Instant::now()));
        self.ui.banner_duration_ms = 60_000;
    }

    fn comments(&mut self) {
        self.home();
        self.ui.settings.playback_backend = PlaybackBackend::NetEase;
        self.frames(2);
        self.act(UiAction::OpenCommentsModal);
        let (epoch, key) = (self.ui.comments_modal.epoch, self.ui.comments_modal.track_key.clone());
        let page = CommentsPageResult {
            platform: CommentPlatform::Ncm,
            tab: CommentSortTab::Hot,
            resolved_song_id: "1".into(),
            hot_total: Some(262),
            latest_total: Some(10_523),
            page: 1,
            page_size: COMMENTS_PAGE_SIZE,
            total_pages: 14,
            items: comments(),
            error: None,
            bili_next_offset: None,
            has_more: true,
        };
        self.ui.comments_modal.ingest(epoch, &key, page);
    }

    fn lyrics(&mut self, l: ParsedLyrics) {
        self.home();
        self.ui.attach_current_lyrics(Some(l));
        self.ui.show_lyrics_overlay = true;
        self.ui.lyrics_open_spring.snap(1.0);
        self.play_from(61.4);
    }

    fn play_from(&mut self, sec: f64) {
        self.ui.smtc.position_sec = sec;
        self.ui.playhead_anchor_sec = sec;
        self.ui.playhead_anchor_inst = Instant::now();
    }

    fn settings(&mut self, id: SettingsSectionId) {
        self.route(PageRoute::Settings);
        self.ui.settings_nav.open_subpage_instant(id);
    }

    fn settings_detail(&mut self, page: SettingsDetailPage) {
        self.route(PageRoute::Settings);
        self.act(UiAction::OpenSettingsDetail(page));
    }

    fn bili(&mut self, route: PageRoute) {
        self.ui.settings.playback_backend = PlaybackBackend::Bilibili;
        self.ui.settings.bili_ui_mode = BiliUiMode::Video;
        self.ui.bili_home.feed_items = (0..24).map(bili_item).collect();
        self.ui.bili_social.fav_folders = (0..8)
            .map(|i| crate::bilibili_api::BiliCard {
                id: format!("{i}"),
                kind: "bili-fav".into(),
                title: ALBUMS[i].0.into(),
                subtitle: format!("{} 个视频", 12 + i * 7),
                artwork_url: Some(art(i)),
                ..Default::default()
            })
            .collect();
        self.ui.bili_social.fav_selected_id = "0".into();
        self.ui.bili_social.fav_tracks = self.tracks(0..18);
        self.route(route);
    }

    fn skip_segments(&mut self) {
        let duration = self.ui.smtc.duration_sec;
        self.ui.bili_video_stage.sponsor_segments = [
            (SponsorBlockCategory::Intro, 0.0, 0.06),
            (SponsorBlockCategory::Sponsor, 0.3, 0.42),
            (SponsorBlockCategory::Outro, 0.93, 1.0),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (category, from, to))| crate::bili_sponsorblock::SponsorSegment {
            uuid: format!("s{i}"),
            cid: None,
            category,
            start_sec: duration * from,
            end_sec: duration * to,
            action_type: "skip".into(),
        })
        .collect();
    }

    fn bili_video(&mut self) {
        self.bili(PageRoute::Home);
        self.ui.playing_backend = Some(PlaybackBackend::Bilibili);
        self.ui.smtc.adam_id = Some("bili:BV1xx411c7mD:1000".into());
        self.ui.smtc.backend_mode = "bilibili".into();
        self.act(UiAction::OpenBiliVideoStage);
        let episode = |i: usize| crate::bilibili_api::BiliVideoEpisode {
            bvid: format!("BVtest{i:06}"),
            cid: 1000 + i as u64,
            title: format!("第 {} 集 {}", i + 1, SONGS[i % SONGS.len()]),
            duration_sec: 180.0 + i as f64 * 7.0,
            cover_url: Some(art(i)),
            track_input: track(i),
        };
        self.ui.bili_video_stage.page_info = Some(crate::bilibili_api::BiliVideoPageInfo {
            bvid: "BV1xx411c7mD".into(),
            aid: 170001,
            cid: 1000,
            title: "【4K】一小时极光公路：深夜驾驶合成器音乐".into(),
            owner_mid: 1,
            owner_name: "流明管弦乐团".into(),
            collection_title: Some("深夜公路系列".into()),
            collection_episodes: (0..24).map(episode).collect(),
            ..Default::default()
        });
        self.ui.bili_video_stage.page_info_loading = false;
        self.ui.bili_video_stage.comments = comments();
        self.ui.bili_video_stage.comments_total = Some(5230);
        self.ui.bili_video_stage.comments_loading = false;
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn art(i: usize) -> String {
    format!("local-art://gallery-{}", i % COVERS)
}

const ALBUMS: [(&str, &str); COVERS] = [
    ("Aurora Highway", "Lumen Orchestra"),
    ("Neon Mirage", "Kuroi Wave"),
    ("Midnight Harbor", "Sora Takahashi"),
    ("琥珀磁带", "Noriaki Saito"),
    ("Velvet Echoes", "Mina Lin"),
    ("Coral Transit", "Haru & The Keys"),
    ("翡翠大道", "Kaito Ensemble"),
    ("Solaris Garden", "Yuki Mori"),
    ("Cobalt Drift", "Echo Park"),
    ("Crimson Arcade", "Vesper Club"),
    ("Moss & Glass", "Aoi Watanabe"),
    ("Indigo Pulse", "Ren Sato"),
    ("夜の図書館で会いましょう", "Hana Mori"),
    ("Paper Planes Over Taipei (Deluxe Edition)", "The International Philharmonic Lumen Orchestra"),
    ("서울의 밤", "Min Seo"),
    ("Quiet Machines", "Field Unit"),
];

const SONGS: [&str; 20] = [
    "Aurora Highway", "晚风里的站台", "Neon Mirage", "星屑のメモリー", "Paper Lanterns",
    "Slow Dive (feat. Mina Lin)", "琥珀色的下午", "밤편지처럼", "Glass Elevator", "Second Sunrise",
    "海边的录音机", "Night Swimming in the Neon Rain, Pt. II (Extended Version)", "Harbor Lights",
    "静かな機械", "Velvet Room", "Signal Lost", "雨停之前", "Crimson Arcade", "Low Tide", "Outro",
];

fn track(i: usize) -> AgentTrackInput {
    let (album, artist) = ALBUMS[i % COVERS];
    let traits: &[&str] = [&["lossless"][..], &["hi-res-lossless", "atmos"], &[], &["lossless", "atmos"]][i % 4];
    AgentTrackInput {
        id: format!("g:{i}"),
        catalog_id: Some(format!("{}", 1_600_000_000 + i)),
        kind: Some("songs".into()),
        name: SONGS[i % SONGS.len()].into(),
        artist_name: artist.into(),
        album_name: album.into(),
        duration_sec: 152.0 + (i * 37 % 190) as f64,
        artwork_url: Some(art(i)),
        audio_traits: strings(traits),
    }
}

fn cards(kind: &str, from: usize, n: usize) -> Vec<MediaCardItem> {
    let card = |i: usize| {
        let (album, artist) = ALBUMS[i % COVERS];
        let (title, subtitle) = match kind {
            "artists" => (artist, ""),
            "albums" => (album, artist),
            _ => (["Late Night Study", "通勤路上", "Sunday Slow", "跑步 170 BPM", "雨の日"][i % 5], "24 首歌曲"),
        };
        MediaCardItem {
            id: format!("{kind}-{i}"),
            kind: kind.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            artwork_url: Some(art(i)),
            ..Default::default()
        }
    };
    (from..from + n).map(card).collect()
}

fn platform_card(i: usize, kind: &str) -> PlatformCard {
    let (album, artist) = ALBUMS[i % COVERS];
    let artist_card = kind == "artists";
    PlatformCard {
        id: format!("{kind}-{i}"),
        kind: kind.into(),
        title: if artist_card { artist } else { album }.into(),
        subtitle: if artist_card { "" } else { artist }.into(),
        description: "合成器、弦乐与一条没有尽头的公路。".into(),
        artwork_url: Some(art(i)),
        badge: None,
        track_input: (kind == "songs").then(|| track(i)),
        play_count: Some(12_000 + i as u64 * 913),
        item_count: Some(12),
        motion_video_url: None,
        motion_tall_video_url: None,
    }
}

fn section(id: &str, title: &str, layout: HomeSectionLayout, from: usize, n: usize) -> HomeSection {
    let songs = matches!(layout, HomeSectionLayout::TrackGrid);
    let kind = match layout {
        HomeSectionLayout::CircularArtists => "artists",
        HomeSectionLayout::TrackGrid => "songs",
        HomeSectionLayout::RadioStationRow => "stations",
        _ => "albums",
    };
    HomeSection {
        id: id.into(),
        title: title.into(),
        subtitle: String::new(),
        layout,
        items: (from..from + n).map(|i| platform_card(i, kind)).collect(),
        tracks: if songs { (from..from + n).map(track).collect() } else { Vec::new() },
        more: ShelfMoreTarget::ExpandInline,
    }
}

fn shelf(title: &str, kind: am_api::EditorialShelfKind, from: usize, n: usize) -> am_api::EditorialShelf {
    let songs = matches!(kind, am_api::EditorialShelfKind::TrackGrid);
    let item = |i: usize| {
        let (album, artist) = ALBUMS[i % COVERS];
        am_api::EditorialItem {
            id: format!("e-{i}"),
            kind: if songs { "song" } else { "album" }.into(),
            play_kind: if songs { "songs" } else { "albums" }.into(),
            title: if songs { SONGS[i % SONGS.len()] } else { album }.into(),
            subtitle: artist.into(),
            badge: if i % 3 == 0 { "新专辑".into() } else { String::new() },
            artwork_url: art(i),
            storefront: "cn".into(),
            ..Default::default()
        }
    };
    am_api::EditorialShelf {
        title: title.into(),
        subtitle: String::new(),
        kind,
        items: (from..from + n).map(item).collect(),
    }
}

fn word_lyrics() -> ParsedLyrics {
    let text = [
        ("Headlights paint the ", "road in ", "silver ", "thread", "车灯把公路画成银线"),
        ("And the ", "radio ", "hums what ", "we never said", "电台哼着我们没说出口的话"),
        ("Hold ", "me ", "closer ", "under neon light", "在霓虹灯下抱紧我"),
        ("Every ", "mile ", "is a ", "slow goodnight", "每一里都是缓慢的晚安"),
        ("Oh, ", "aurora ", "over the ", "northern line, burning brighter than we ever did", "北方线上的极光，比我们任何时候都更明亮"),
        ("Stay ", "a ", "little ", "longer", "再多留一会儿"),
    ];
    let lines = (0..36).map(|i| {
        let start = i as f64 * 4.0;
        let (a, b, c, d, tr) = text[i % text.len()];
        let mut at = 0u32;
        let mut syllables = Vec::new();
        for (w, t) in [a, b, c, d].iter().enumerate() {
            let len = t.encode_utf16().count() as u32;
            syllables.push(LyricSyllable {
                text: t.to_string(),
                start_sec: start + w as f64 * 0.85,
                end_sec: start + (w + 1) as f64 * 0.85,
                utf16_start: at,
                utf16_len: len,
                ..Default::default()
            });
            at += len;
        }
        LyricLine {
            start_sec: start,
            end_sec: start + 4.0,
            text: [a, b, c, d].concat(),
            syllables,
            has_word_sync: true,
            translation: Some(tr.into()),
            ..Default::default()
        }
    });
    ParsedLyrics {
        source_name: "AMLL".into(),
        is_syllable_synced: true,
        lines: lines.collect(),
        songwriters: strings(&["Mina Lin", "Sora Takahashi"]),
        source_lang: Some("en".into()),
    }
}

fn comments() -> Vec<SongCommentItem> {
    let rows = [
        ("晚风知我意", "循环了一整个晚上，还是会在同一句停下来发呆。", 3421),
        ("maggie_c", "The strings in the second verse are unreal. 第二段的弦乐太绝了，每次开夜车都会放这张。希望下一张也能保持这个水准，编曲、混音、人声的位置都刚刚好。", 2388),
        ("Jossy-Y", "副歌一出来瞬间起鸡皮疙瘩。", 1383),
        ("静かな機械", "この曲を聴きながら帰る夜道が好き。", 912),
        ("大老虎呦呦呦", "第一次听是在去机场的路上。", 77),
        ("한강", "가사가 너무 좋아요.", 12),
    ];
    let item = |(i, (user, text, likes)): (usize, (&str, &str, u64))| SongCommentItem {
        id: i.to_string(),
        user_name: user.into(),
        avatar_url: if i % 3 == 2 { String::new() } else { art(i + 3) },
        content: text.into(),
        time_text: "2026/11/28".into(),
        ip_location: "来自浙江".into(),
        liked_count: likes,
        liked: i == 1,
        ..Default::default()
    };
    rows.into_iter().enumerate().map(item).collect()
}

fn downloads() -> crate::downloads::DownloadsOverview {
    let item = |i: usize| crate::downloads::DownloadedTrackItem {
        path: format!("D:\\Music\\AM Light\\{i}.m4a"),
        title: SONGS[i].into(),
        track_number: Some(i as u32 + 1),
        artist: ALBUMS[i % COVERS].1.into(),
        album: ALBUMS[i % COVERS].0.into(),
        format: "ALAC".into(),
        resolution: Some("24-bit/96 kHz".into()),
        bitrate_kbps: Some(2300),
        size_bytes: 48_000_000 + i as u64 * 3_100_000,
        complete: i != 2,
        modified_unix: 1_798_000_000,
    };
    crate::downloads::DownloadsOverview {
        media_folder: "D:\\Music\\AM Light".into(),
        folder_exists: true,
        total_bytes: 912_000_000,
        complete_count: 13,
        partial_count: 1,
        items: (0..14).map(item).collect(),
    }
}

fn devices() -> Vec<AudioOutputDevice> {
    let dev = |i: usize, name: &str| AudioOutputDevice {
        id: i.to_string(),
        name: name.into(),
        is_default: i == 0,
        sample_rate: 48_000,
        bit_depth: 24,
        channels: 2,
        format_tag: "PCM".into(),
        spatial_audio_active: false,
    };
    vec![dev(0, "扬声器 (Realtek(R) Audio)"), dev(1, "WH-1000XM5"), dev(2, "DELL U2723QE (NVIDIA High Definition Audio)")]
}

fn transfer(tracks: Vec<AgentTrackInput>, done: bool) -> PlaylistTransferState {
    let n = tracks.len();
    PlaylistTransferState {
        source_title: "Late Night Study · 深夜自习室".into(),
        source_kind: "am-playlist".into(),
        target_backend: if done { PlaybackBackend::AppleMusicNative } else { PlaybackBackend::NetEase },
        fallback_download_to_am_library: false,
        fallback_download_to_netease_cloud: false,
        running: false,
        done,
        completed: if done { n } else { 0 },
        matched: if done { 5 } else { 0 },
        fallback_imported: 0,
        fallback_failed: 0,
        fallback_cloud_uploaded: 0,
        used_fallback_sync: false,
        total: n,
        phase_label: String::new(),
        current_track_name: String::new(),
        result_msg: done.then(|| format!("5/{n}")),
        error_msg: None,
        created_playlist_id: None,
        matched_tracks: if done { tracks[..5].to_vec() } else { Vec::new() },
        unmatched_tracks: if done { tracks[5..].to_vec() } else { Vec::new() },
        source_tracks: tracks,
        unmatched_scroll_y: 0.0,
        unmatched_max_scroll_y: 0.0,
    }
}

fn update_modal() -> UpdateAvailableModalState {
    let notes = "- 首页卡片滚动更顺滑\n- 修复歌词页在窄窗口下的重叠\n- 新增 B 站网页快捷键\n- 支持自定义音源";
    UpdateAvailableModalState {
        info: ReleaseUpdateInfo {
            version: "0.5.0".into(),
            tag: "v0.5.0".into(),
            name: "AM Light 0.5.0".into(),
            notes: notes.into(),
            installer_url: String::new(),
            installer_name: "AM-Light-Setup.exe".into(),
            expected_sha256: None,
            release_url: None,
        },
        notes_lines: format_release_notes_preview(notes, 8),
        downloading: false,
        download_progress: 0.0,
        downloaded_bytes: 0,
        total_bytes: Some(24_000_000),
        staged_installer_path: None,
        error_msg: None,
        status_text: None,
    }
}

fn bili_item(i: usize) -> crate::bilibili_api::BiliFeedVideoItem {
    crate::bilibili_api::BiliFeedVideoItem {
        bvid: format!("BVfeed{i:06}"),
        cid: Some(i as u64),
        title: format!("【现场】{} 完整版 · 深夜公路合成器音乐 4K", SONGS[i % SONGS.len()]),
        author: ALBUMS[i % COVERS].1.into(),
        author_mid: i as u64,
        author_face: None,
        cover_url: Some(art(i)),
        duration_sec: 200.0 + i as f64 * 41.0,
        play_count: 12_345 * (i as u64 + 1),
        danmaku_count: 321 * (i as u64 + 1),
        pubdate: 1_797_000_000 - i as i64 * 86_400,
        reason: (i % 4 == 0).then(|| "1万点赞".to_string()),
        typename: "音乐现场".into(),
        track_input: track(i),
    }
}

/// A cover with a gradient and one simple shape, so neighbours are easy to tell apart.
fn cover(i: usize) -> d2d_renderer::DecodedArtworkCpu {
    const C: [[[u8; 3]; 3]; 8] = [
        [[18, 24, 74], [122, 62, 190], [92, 240, 200]],
        [[236, 56, 132], [255, 136, 76], [255, 236, 170]],
        [[12, 44, 92], [60, 150, 230], [255, 196, 68]],
        [[150, 58, 26], [250, 170, 80], [255, 240, 214]],
        [[82, 20, 60], [226, 84, 130], [255, 214, 226]],
        [[14, 92, 84], [110, 220, 170], [250, 250, 220]],
        [[236, 232, 224], [196, 186, 172], [40, 40, 46]],
        [[22, 22, 26], [70, 74, 84], [230, 60, 60]],
    ];
    let [a, b, c] = C[i % C.len()];
    let n = 480usize;
    let mut pixels = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 / n as f32, y as f32 / n as f32);
            let t = (fx * 0.35 + fy * 0.65).clamp(0.0, 1.0);
            let d = (fx - 0.5).hypot(fy - 0.46);
            let inside = match i % 5 {
                0 => ((0.25 - d) * 90.0).clamp(0.0, 1.0),
                1 => ((0.012 - ((d * 11.0).fract() - 0.5).abs() * 0.09 + 0.02) * 60.0).clamp(0.0, 1.0),
                2 => ((fy - 0.62 - (fx * 9.0).sin() * 0.05) * 90.0).clamp(0.0, 1.0),
                3 => if (fx * 6.0) as i32 % 2 == 0 && (0.2..0.8).contains(&fy) { 0.75 } else { 0.0 },
                _ => ((0.08 - (fx - fy).abs()) * 60.0).clamp(0.0, 1.0),
            };
            for k in [2, 1, 0] {
                let base = a[k] as f32 + (b[k] as f32 - a[k] as f32) * t;
                pixels.push((base + (c[k] as f32 - base) * inside * 0.9) as u8);
            }
            pixels.push(255);
        }
    }
    let rgb = |c: [u8; 3]| Color::rgb(c[0], c[1], c[2]);
    d2d_renderer::DecodedArtworkCpu {
        pixels,
        width: n as u32,
        height: n as u32,
        palette: [rgb(a), rgb(b), rgb(c), rgb(a).lerp(rgb(b), 0.5)],
    }
}

fn new_ui(lang: AppLanguage, light: bool, style: UiSurfaceStyle, paused: bool) -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.language = lang;
    i18n::set_active_language(lang);
    ui.settings.theme_mode = if light { AppThemeMode::Light } else { AppThemeMode::Dark };
    ui.settings.set_surface_style(style);
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    ui.settings.user_token = "gallery".into();
    ui.settings.lyrics_free_blur = false;
    // Software drawing is slow; without this the glass falls back to a plain tint.
    ui.settings.perf_policy.mode = PerfPolicyMode::MaxVisuals;
    ui.lyrics_view.music_free_blur = false;
    ui.playing_backend = Some(PlaybackBackend::AppleMusicNative);
    ui.is_window_focused = true;
    ui.current_monitor_hz = 60;
    ui.sidebar_open_spring.snap(1.0);
    ui.mouse_pos = (-1000.0, -1000.0);
    let songs: Vec<_> = (0..60).map(track).collect();
    ui.local_songs = songs.clone();
    ui.local_lib_rev += 1;
    ui.lib_songs = songs;
    ui.lib_songs_rev += 1;
    ui.lib_cards.insert("albums".into(), cards("albums", 0, 16));
    ui.lib_cards.insert("artists".into(), cards("artists", 0, 16));
    ui.lib_cards.insert("playlists".into(), cards("library-playlists", 0, 10));
    ui.lib_cards_rev += 1;
    ui.local_albums = cards("albums", 0, 16);
    ui.local_artists = cards("artists", 0, 16);
    ui.local_folders = cards("folders", 0, 5);
    ui.sidebar_playlists = cards("library-playlists", 3, 9);
    ui.sidebar_epoch += 1;
    ui.smtc = SmtcState {
        active: true,
        title: "Aurora Highway".into(),
        artist: "Lumen Orchestra".into(),
        album: "Aurora Highway".into(),
        status: if paused { "Paused" } else { "Playing" }.into(),
        position_sec: 61.4,
        duration_sec: 248.0,
        artwork_url: Some(art(0)),
        backend_mode: "agent".into(),
        audio_quality: Some("Lossless".into()),
        volume: Some(0.62),
        adam_id: Some("1600000000".into()),
        position_is_calibrated: true,
        ..Default::default()
    };
    ui.playhead_anchor_sec = 61.4;
    ui.playhead_anchor_inst = Instant::now();
    ui.smtc_anchor_calibrated = true;
    ui.current_lyrics = Some(word_lyrics());
    ui
}

fn env(name: &str) -> String {
    std::env::var(format!("AM_LIGHT_GALLERY_{name}")).unwrap_or_default()
}

fn wanted(list: &str, name: &str) -> bool {
    let all = list.is_empty() && !name.starts_with("move_");
    all || list.split(',').any(|p| match p.trim().strip_suffix('*') {
        Some(head) => name.starts_with(head),
        None => p.trim() == name,
    })
}

/// Puts equally sized BGRA frames side by side at half size.
fn contact_sheet(frames: &[Vec<u8>], w: usize, h: usize, cols: usize) -> (u32, u32, Vec<u8>) {
    let (tw, th, gap) = (w / 2, h / 2, 6);
    let rows = frames.len().div_ceil(cols);
    let (sw, sh) = (cols * (tw + gap), rows * (th + gap));
    let mut out = vec![128u8; sw * sh * 4];
    for (i, f) in frames.iter().enumerate() {
        let (ox, oy) = ((i % cols) * (tw + gap), (i / cols) * (th + gap));
        for y in 0..th {
            for x in 0..tw {
                for k in 0..4 {
                    let px = |dx: usize, dy: usize| f[((y * 2 + dy) * w + x * 2 + dx) * 4 + k] as u32;
                    let v = (px(0, 0) + px(1, 0) + px(0, 1) + px(1, 1)) / 4;
                    out[((oy + y) * sw + ox + x) * 4 + k] = v as u8;
                }
            }
        }
    }
    (sw as u32, sh as u32, out)
}

#[test]
#[ignore = "draws pictures to look at, not a check"]
fn ui_gallery() {
    let list = env("SCENES");
    if list == "list" {
        for (n, _) in SCENES {
            println!("{n}");
        }
        for (n, _, _) in STRIPS {
            println!("{n}");
        }
        return;
    }
    let dir = env("DIR");
    let dir = PathBuf::from(if dir.is_empty() { "target/ui-gallery".into() } else { dir });
    fs::create_dir_all(&dir).expect("create the output folder");
    let num = |s: &str, or: f32| s.trim().parse::<f32>().unwrap_or(or);
    let size = env("SIZE");
    let (sw, sh) = size.split_once('x').unwrap_or(("1280", "820"));
    let (w, h, dpi) = (num(sw, 1280.0), num(sh, 820.0), num(&env("DPI"), 1.0));
    let light = env("THEME") == "light";
    let lang = match env("LANG").as_str() {
        "en" => AppLanguage::En,
        "tw" => AppLanguage::ZhTw,
        "ja" => AppLanguage::Ja,
        "ko" => AppLanguage::Ko,
        _ => AppLanguage::ZhCn,
    };
    let style = match env("STYLE").as_str() {
        "frosted" => UiSurfaceStyle::FrostedGlass,
        "solid" => UiSurfaceStyle::Solid,
        _ => UiSurfaceStyle::LiquidGlass,
    };
    let paused = env("PAUSED") == "1";
    let steps = num(&env("FRAMES"), 12.0) as usize;

    let _data = crate::paths::ScopedTestDataDir::temp_unique("ui_gallery");
    let (prev_light, prev_lang) = (Theme::is_light(), i18n::active_language());
    let (hwnd, com_init, r) = create_offscreen_test_renderer(windows::core::w!("AMLightGallery"));
    let mut slot = Some(r);
    let mut run = |name: &str, setup: SceneFn, start: Option<SceneFn>| {
        let mut r = slot.take().expect("renderer");
        r.resize((w * dpi) as u32, (h * dpi) as u32, dpi);
        for i in 0..COVERS {
            r.upload_decoded_artwork(art(i), cover(i), true);
            r.upload_decoded_artwork(art(i), cover(i), false);
        }
        let mut s = Stage { ui: new_ui(lang, light, style, paused), r, w, h };
        s.frames(1);
        setup(&mut s);
        s.settle();
        let path = dir.join(format!("{name}.png"));
        if let Some(start) = start {
            let mut shots = Vec::new();
            let mut grab = |s: &Stage| shots.push(s.r.readback_backbuffer_bgra().expect("readback").2);
            grab(&s);
            start(&mut s);
            for _ in 1..steps {
                // Two frames apart, so twelve pictures cover about 0.37 s.
                std::thread::sleep(std::time::Duration::from_millis(8));
                s.frames(2);
                grab(&s);
            }
            let (pw, ph) = (s.r.width_px as usize, s.r.height_px as usize);
            let (sw, sh, px) = contact_sheet(&shots, pw, ph, 3);
            s.r.write_bgra_to_png(sw, sh, &px, &path).expect("save png");
        } else {
            s.r.save_backbuffer_to_png(&path).expect("save png");
        }
        let moving = if paused && s.ui.needs_continuous_animation() { "  still asks for frames" } else { "" };
        println!("[gallery] {name}{moving}");
        slot = Some(s.r);
    };
    for (name, setup) in SCENES {
        if wanted(&list, name) {
            run(name, *setup, None);
        }
    }
    for (name, setup, start) in STRIPS {
        if wanted(&list, name) {
            run(name, *setup, Some(*start));
        }
    }
    drop(slot);
    Theme::set_light_mode(prev_light);
    i18n::set_active_language(prev_lang);
    destroy_offscreen_test_window(hwnd, com_init);
}
