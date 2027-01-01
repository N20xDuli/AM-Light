use super::*;

pub(in crate::app_ui) struct PendingArtistViewSlice {
    idx: usize,
    key: &'static str,
    title: &'static str,
    first_items: Vec<Value>,
    next_href: Option<String>,
    total_hint: Option<usize>,
}

pub(in crate::app_ui) struct PendingArtistExpandJob {
    catalog_artist_id: String,
    views: Vec<PendingArtistViewSlice>,
}

impl AppUi {
    pub fn fetch_library_route(&self, route: &PageRoute) {
        if matches!(route, PageRoute::LibDownloads) {
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            let dl_dir = crate::custom_sources::downloader::resolve_download_dir(&self.settings.download_dir);
            self.rt.spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    let hint = am_agent::get_cached_library_url();
                    downloads::list_downloads_with_extra_dir(hint.as_deref(), Some(&dl_dir))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                let _ = tx.send(AsyncMsg::DownloadsLoaded(res));
                Self::post_ui_wake(hwnd);
            });
            return;
        }

        // Backend-adaptive Library routes for NetEase, QQ Music, Local, Bilibili & Spotify!
        let lib_guard = Self::route_to_lib_key(route).and_then(|k| self.acquire_lib_in_flight(k));
        if matches!(route, PageRoute::LibRecent)
            && matches!(
                self.settings.playback_backend,
                PlaybackBackend::NetEase
                    | PlaybackBackend::QQMusic
                    | PlaybackBackend::KuGou
                    | PlaybackBackend::Bilibili
                    | PlaybackBackend::Spotify
            )
        {
            let backend = self.settings.playback_backend;
            let (should_fetch, ctx) = match backend {
                PlaybackBackend::NetEase => (
                    true,
                    backends::BackendFetchContext {
                        cookie_or_token: non_empty_opt(&self.settings.netease_cookie),
                        uid: self.settings.netease_uid,
                        ..backends::BackendFetchContext::default()
                    },
                ),
                PlaybackBackend::QQMusic => (
                    true,
                    backends::BackendFetchContext {
                        cookie_or_token: non_empty_opt(&self.settings.qq_cookie),
                        history_limit: 50,
                        ..backends::BackendFetchContext::default()
                    },
                ),
                PlaybackBackend::KuGou => (
                    kugou_api::parse_kugou_cookie(&self.settings.kugou_cookie).has_auth(),
                    backends::BackendFetchContext {
                        cookie_or_token: non_empty_opt(&self.settings.kugou_cookie),
                        uid: self.settings.kugou_uid,
                        history_limit: 50,
                        ..backends::BackendFetchContext::default()
                    },
                ),
                PlaybackBackend::Bilibili => (
                    !self.settings.bili_cookie.trim().is_empty(),
                    backends::BackendFetchContext {
                        cookie_or_token: non_empty_opt(&self.settings.bili_cookie),
                        ..backends::BackendFetchContext::default()
                    },
                ),
                PlaybackBackend::Spotify => {
                    let tok = self.settings.spotify_token.trim().to_string();
                    let has_auth = !tok.is_empty() || spotify_api::has_saved_session();
                    (
                        has_auth,
                        backends::BackendFetchContext {
                            cookie_or_token: (!tok.is_empty()).then_some(tok),
                            ..backends::BackendFetchContext::default()
                        },
                    )
                }
                _ => unreachable!(),
            };
            let tx = self.tx.clone();
            let hwnd = self.wake_hwnd;
            self.rt.spawn(async move {
                let _guard = lib_guard;
                if should_fetch {
                    if let Ok(bundle) = backends::backend_for(backend).fetch_history(ctx).await {
                        let _ = tx.send(AsyncMsg::PlayHistoryLoaded { backend, bundle });
                    }
                }
                Self::post_ui_wake(hwnd);
            });
            return;
        }
        let sidebar_epoch = self.sidebar_epoch;
        match self.settings.playback_backend {
            PlaybackBackend::NetEase => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let ck = self.settings.netease_cookie.clone();
                let uid = self.settings.netease_uid;
                let r = route.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    let ck_opt = non_empty_opt(&ck);
                    let home_ctx = || backends::BackendFetchContext {
                        cookie_or_token: ck_opt.clone(),
                        uid,
                        ..backends::BackendFetchContext::default()
                    };
                    match r {
                        PageRoute::LibSongs => {
                            let mut songs = Vec::new();
                            if uid > 0 && !ck.trim().is_empty() {
                                songs = netease_api::fetch_liked_songs(uid, &ck)
                                    .await
                                    .unwrap_or_default();
                            }
                            if songs.is_empty() && !ck.trim().is_empty() {
                                songs = netease_api::fetch_daily_songs(&ck)
                                    .await
                                    .unwrap_or_default();
                            }
                            if songs.is_empty() {
                                songs = netease_api::fetch_container_detail(
                                    "ne-playlist",
                                    "3778678",
                                    "热歌榜",
                                    ck_opt.as_deref(),
                                )
                                .await
                                .map(|d| d.tracks)
                                .unwrap_or_default();
                            }
                            let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                                backend: PlaybackBackend::NetEase,
                                epoch: 0,
                                songs,
                            });
                        }
                        PageRoute::LibForYou => {
                            let mut cards: Vec<MediaCardItem> = Vec::new();
                            if !ck.trim().is_empty() {
                                let (daily_songs, daily_pls) = tokio::join!(
                                    netease_api::fetch_daily_songs_detailed(&ck),
                                    netease_api::fetch_daily_recommended_playlists(&ck),
                                );
                                let daily_art = daily_songs
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| v.first())
                                    .and_then(|s| s.track.artwork_url.clone());
                                let daily_sub = daily_songs
                                    .as_ref()
                                    .ok()
                                    .and_then(|v| v.first())
                                    .and_then(|s| s.reason.clone())
                                    .unwrap_or_else(|| "每日更新".to_string());
                                cards.push(MediaCardItem {
                                    id: "daily".to_string(),
                                    kind: "ne-daily".to_string(),
                                    title: "每日推荐歌曲".to_string(),
                                    subtitle: daily_sub,
                                    description: String::new(),
                                    artwork_url: daily_art,
                                    badge: Some("每日推荐".to_string()),
                                    track_input: None,
                                });
                                cards.push(MediaCardItem {
                                    id: "latest".to_string(),
                                    kind: "ne-daily-history".to_string(),
                                    title: "历史日推".to_string(),
                                    subtitle: "往期每日推荐".to_string(),
                                    description: String::new(),
                                    artwork_url: None,
                                    badge: Some("历史日推".to_string()),
                                    track_input: None,
                                });
                                cards.push(MediaCardItem {
                                    id: "week".to_string(),
                                    kind: "ne-ranking-week".to_string(),
                                    title: "听歌排行 · 周榜".to_string(),
                                    subtitle: "近 7 天播放最多的歌曲".to_string(),
                                    description: String::new(),
                                    artwork_url: None,
                                    badge: Some("周榜".to_string()),
                                    track_input: None,
                                });
                                if let Ok(pls) = daily_pls {
                                    cards.extend(pls.into_iter().map(platform_card_to_media_card));
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(hd) = backends::backend_for(PlaybackBackend::NetEase)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = hd
                                        .playlists
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::NetEase,
                                epoch: sidebar_epoch,
                                route_key: "foryou".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibPlaylists => {
                            let mut cards: Vec<MediaCardItem> = Vec::new();
                            if uid > 0 && !ck.trim().is_empty() {
                                if let Ok(cat) =
                                    netease_api::fetch_user_playlists_categorized(uid, &ck).await
                                {
                                    if let Some(liked) = cat.liked {
                                        cards.push(platform_card_to_media_card(liked));
                                    }
                                    cards.extend(
                                        cat.created.into_iter().map(platform_card_to_media_card),
                                    );
                                    cards.extend(
                                        cat.subscribed.into_iter().map(platform_card_to_media_card),
                                    );
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(hd) = backends::backend_for(PlaybackBackend::NetEase)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = hd
                                        .playlists
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::NetEase,
                                epoch: sidebar_epoch,
                                route_key: "playlists".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibAlbums => {
                            let mut cards: Vec<MediaCardItem> = Vec::new();
                            if !ck.trim().is_empty() {
                                if let Ok(albs) =
                                    netease_api::fetch_subscribed_albums(&ck).await
                                {
                                    cards = albs.into_iter().map(platform_card_to_media_card).collect();
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(hd) = backends::backend_for(PlaybackBackend::NetEase)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = hd
                                        .albums
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::NetEase,
                                epoch: sidebar_epoch,
                                route_key: "albums".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibArtists => {
                            let mut cards: Vec<MediaCardItem> = Vec::new();
                            if !ck.trim().is_empty() {
                                if let Ok(arts) =
                                    netease_api::fetch_subscribed_artists(&ck).await
                                {
                                    cards = arts.into_iter().map(platform_card_to_media_card).collect();
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(hd) = backends::backend_for(PlaybackBackend::NetEase)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    for sec in hd
                                        .home_sections
                                        .into_iter()
                                        .chain(hd.browse_sections.into_iter())
                                    {
                                        for it in sec.items {
                                            if it.kind == "ne-artist" {
                                                cards.push(platform_card_to_media_card(it));
                                            }
                                        }
                                    }
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::NetEase,
                                epoch: sidebar_epoch,
                                route_key: "artists".to_string(),
                                cards,
                            });
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::QQMusic => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let ck = self.settings.qq_cookie.clone();
                let r = route.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    let ck_opt = non_empty_opt(&ck);
                    let home_ctx = || backends::BackendFetchContext {
                        cookie_or_token: ck_opt.clone(),
                        ..backends::BackendFetchContext::default()
                    };
                    match r {
                        PageRoute::LibSongs => {
                            let mut songs = Vec::new();
                            if !ck.trim().is_empty() {
                                if let Ok(det) = qq_api::fetch_liked_songs(&ck).await {
                                    songs = det.tracks;
                                }
                            }
                            if songs.is_empty() {
                                if let Ok(det) = qq_api::fetch_container_detail(
                                    "qq-toplist",
                                    "26",
                                    "QQ 热歌榜",
                                    ck_opt.as_deref(),
                                )
                                .await
                                {
                                    songs = det.tracks;
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                                backend: PlaybackBackend::QQMusic,
                                epoch: 0,
                                songs,
                            });
                        }
                        PageRoute::LibForYou => {
                            let mut cards: Vec<MediaCardItem> = vec![
                                MediaCardItem {
                                    id: "daily".to_string(),
                                    kind: "qq-daily".to_string(),
                                    title: "每日 30 首".to_string(),
                                    subtitle: "每日更新".to_string(),
                                    description: String::new(),
                                    artwork_url: None,
                                    badge: Some("每日推荐".to_string()),
                                    track_input: None,
                                },
                                MediaCardItem {
                                    id: "radar".to_string(),
                                    kind: "qq-radar".to_string(),
                                    title: "猜你喜欢".to_string(),
                                    subtitle: "个性化推荐".to_string(),
                                    description: String::new(),
                                    artwork_url: None,
                                    badge: Some("雷达".to_string()),
                                    track_input: None,
                                },
                            ];
                            if let Ok(data) = backends::backend_for(PlaybackBackend::QQMusic)
                                .fetch_home(home_ctx())
                                .await
                            {
                                cards.extend(
                                    data.playlists.into_iter().map(platform_card_to_media_card),
                                );
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::QQMusic,
                                epoch: sidebar_epoch,
                                route_key: "foryou".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibPlaylists => {
                            let mut cards = Vec::new();
                            if !ck.trim().is_empty() {
                                if let Ok(pls) = qq_api::fetch_user_playlists(&ck).await {
                                    cards = pls
                                        .into_iter()
                                        .map(|c| platform_card_to_media_card(c.into_platform_card()))
                                        .collect();
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(data) = backends::backend_for(PlaybackBackend::QQMusic)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = data
                                        .playlists
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::QQMusic,
                                epoch: sidebar_epoch,
                                route_key: "playlists".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibAlbums => {
                            if let Ok(data) = backends::backend_for(PlaybackBackend::QQMusic)
                                .fetch_home(home_ctx())
                                .await
                            {
                                let cards: Vec<MediaCardItem> = data
                                    .albums
                                    .into_iter()
                                    .map(platform_card_to_media_card)
                                    .collect();
                                let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                    backend: PlaybackBackend::QQMusic,
                                    epoch: sidebar_epoch,
                                    route_key: "albums".to_string(),
                                    cards,
                                });
                            }
                        }
                        PageRoute::LibArtists => {
                            if let Ok(arts) =
                                qq_api::fetch_popular_artists(ck_opt.as_deref(), -100, 48).await
                            {
                                let cards: Vec<MediaCardItem> = arts
                                    .into_iter()
                                    .map(|c| platform_card_to_media_card(c.into_platform_card()))
                                    .collect();
                                let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                    backend: PlaybackBackend::QQMusic,
                                    epoch: sidebar_epoch,
                                    route_key: "artists".to_string(),
                                    cards,
                                });
                            }
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::KuGou => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let ck = self.settings.kugou_cookie.clone();
                let uid = self.settings.kugou_uid;
                let r = route.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    let ck_opt = non_empty_opt(&ck);
                    let home_ctx = || backends::BackendFetchContext {
                        cookie_or_token: ck_opt.clone(),
                        uid,
                        ..backends::BackendFetchContext::default()
                    };
                    let authed = kugou_api::parse_kugou_cookie(&ck).has_auth();
                    match r {
                        PageRoute::LibSongs => {
                            let mut songs = Vec::new();
                            if authed {
                                if let Ok(det) =
                                    kugou_api::fetch_platform_detail("kg-playlist", "listid:2", "我喜欢", Some(&ck)).await
                                {
                                    songs = det.tracks;
                                }
                            }
                            if songs.is_empty() {
                                if let Ok(det) = kugou_api::fetch_platform_detail(
                                    "kg-rank",
                                    "8888",
                                    "酷狗 TOP500",
                                    ck_opt.as_deref(),
                                )
                                .await
                                {
                                    songs = det.tracks;
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                                backend: PlaybackBackend::KuGou,
                                epoch: 0,
                                songs,
                            });
                        }
                        PageRoute::LibForYou => {
                            let mut cards: Vec<MediaCardItem> = vec![MediaCardItem {
                                id: "daily".to_string(),
                                kind: "kg-daily".to_string(),
                                title: "每日推荐".to_string(),
                                subtitle: "每日更新".to_string(),
                                description: String::new(),
                                artwork_url: None,
                                badge: Some("每日推荐".to_string()),
                                track_input: None,
                            }];
                            if let Ok(data) = backends::backend_for(PlaybackBackend::KuGou)
                                .fetch_home(home_ctx())
                                .await
                            {
                                cards.extend(
                                    data.playlists.into_iter().map(platform_card_to_media_card),
                                );
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::KuGou,
                                epoch: sidebar_epoch,
                                route_key: "foryou".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibPlaylists => {
                            let mut cards = Vec::new();
                            if authed {
                                if let Ok(pls) = kugou_api::fetch_user_playlists(&ck).await {
                                    cards = pls
                                        .into_iter()
                                        .map(|p| MediaCardItem {
                                            id: p.id,
                                            kind: "kg-playlist".to_string(),
                                            title: p.name,
                                            subtitle: format!("{} 首", p.count),
                                            description: String::new(),
                                            artwork_url: p.artwork_url,
                                            badge: None,
                                            track_input: None,
                                        })
                                        .collect();
                                }
                            }
                            if cards.is_empty() {
                                if let Ok(data) = backends::backend_for(PlaybackBackend::KuGou)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = data
                                        .playlists
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::KuGou,
                                epoch: sidebar_epoch,
                                route_key: "playlists".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibAlbums => {
                            let mut cards: Vec<MediaCardItem> =
                                kugou_api::fetch_library_albums(non_empty_opt(&ck).as_deref())
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(platform_card_to_media_card)
                                    .collect();
                            if cards.is_empty() {
                                if let Ok(data) = backends::backend_for(PlaybackBackend::KuGou)
                                    .fetch_home(home_ctx())
                                    .await
                                {
                                    cards = data
                                        .albums
                                        .into_iter()
                                        .map(platform_card_to_media_card)
                                        .collect();
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::KuGou,
                                epoch: sidebar_epoch,
                                route_key: "albums".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibArtists => {
                            let mut cards: Vec<MediaCardItem> = if authed {
                                kugou_api::fetch_user_followed_artists(&ck)
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(platform_card_to_media_card)
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            if cards.is_empty() {
                                cards = kugou_api::fetch_popular_artists(30, non_empty_opt(&ck).as_deref())
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(platform_card_to_media_card)
                                    .collect();
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::KuGou,
                                epoch: sidebar_epoch,
                                route_key: "artists".to_string(),
                                cards,
                            });
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::Local => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let sources = self.settings.local_sources.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    if let Ok(bundle) = local_media::scan_and_fetch_home(&sources, false).await {
                        let _ = tx.send(AsyncMsg::LocalHomeLoaded(bundle));
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::Bilibili => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let ck = self.settings.bili_cookie.clone();
                let r = route.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    let ck_opt = non_empty_opt(&ck);
                    match r {
                        PageRoute::LibSongs => {
                            let tracks = match bilibili_api::fetch_home_bundle(ck_opt.as_deref()).await {
                                Ok(b) if !b.tracks.is_empty() => b.tracks,
                                _ => bilibili_api::fetch_radio_tracks(ck_opt.as_deref(), None)
                                    .await
                                    .unwrap_or_default(),
                            };
                            let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                                backend: PlaybackBackend::Bilibili,
                                epoch: 0,
                                songs: tracks,
                            });
                        }
                        PageRoute::LibPlaylists => {
                            let cards = if !ck.trim().is_empty() {
                                let favs = bilibili_api::fetch_user_favorites(&ck)
                                    .await
                                    .unwrap_or_default();
                                build_bili_sidebar_playlists(favs)
                            } else {
                                Vec::new()
                            };
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::Bilibili,
                                epoch: sidebar_epoch,
                                route_key: "playlists".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibForYou => {
                            let cards = bilibili_api::fetch_sleep_picks(ck_opt.as_deref())
                                .await
                                .into_iter()
                                .map(bili_card_to_media_card)
                                .collect();
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::Bilibili,
                                epoch: sidebar_epoch,
                                route_key: "foryou".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibArtists => {
                            let cards = if !ck.trim().is_empty() {
                                bilibili_api::fetch_followed_ups(&ck, 1)
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(bili_card_to_media_card)
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::Bilibili,
                                epoch: sidebar_epoch,
                                route_key: "artists".to_string(),
                                cards,
                            });
                        }
                        PageRoute::LibAlbums => {
                            let cards = if !ck.trim().is_empty() {
                                bilibili_api::fetch_dynamic_cards(&ck)
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(bili_card_to_media_card)
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend: PlaybackBackend::Bilibili,
                                epoch: sidebar_epoch,
                                route_key: "albums".to_string(),
                                cards,
                            });
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::Spotify => {
                let tx = self.tx.clone();
                let hwnd = self.wake_hwnd;
                let tok = self.settings.spotify_token.trim().to_string();
                let has_auth = !tok.is_empty() || spotify_api::has_saved_session();
                let r = route.clone();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    match r {
                        PageRoute::LibSongs => {
                            if has_auth {
                                let _ = match spotify_api::fetch_user_saved_tracks(&tok).await {
                                    Ok(songs) => tx.send(AsyncMsg::LibrarySongsLoaded {
                                        backend: PlaybackBackend::Spotify,
                                        epoch: 0,
                                        songs,
                                    }),
                                    Err(e) => tx.send(AsyncMsg::BannerError(format!("无法加载内容：{e}"))),
                                };
                            }
                        }
                        PageRoute::LibPlaylists | PageRoute::LibAlbums | PageRoute::LibArtists => {
                            if has_auth {
                                let snap = spotify_api::fetch_user_library_full(&tok).await;
                                if let Err(e) = &snap {
                                    let _ = tx.send(AsyncMsg::BannerError(format!("无法加载内容：{e}")));
                                }
                                if let Ok(snap) = snap {
                                    let mut all_pls: Vec<MediaCardItem> = snap
                                        .made_playlists
                                        .into_iter()
                                        .chain(snap.saved_playlists.into_iter())
                                        .map(spotify_card_to_media_card)
                                        .collect();
                                    if all_pls.is_empty() {
                                        if let Ok(pls) =
                                            spotify_api::fetch_user_library_playlists(&tok).await
                                        {
                                            all_pls = pls
                                                .into_iter()
                                                .map(spotify_card_to_media_card)
                                                .collect();
                                        }
                                    }
                                    let albs: Vec<MediaCardItem> = snap
                                        .albums
                                        .into_iter()
                                        .map(spotify_card_to_media_card)
                                        .collect();
                                    let arts: Vec<MediaCardItem> = snap
                                        .artists
                                        .into_iter()
                                        .map(spotify_card_to_media_card)
                                        .collect();
                                    let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                        backend: PlaybackBackend::Spotify,
                                        epoch: sidebar_epoch,
                                        route_key: "playlists".to_string(),
                                        cards: all_pls,
                                    });
                                    let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                        backend: PlaybackBackend::Spotify,
                                        epoch: sidebar_epoch,
                                        route_key: "albums".to_string(),
                                        cards: albs,
                                    });
                                    let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                        backend: PlaybackBackend::Spotify,
                                        epoch: sidebar_epoch,
                                        route_key: "artists".to_string(),
                                        cards: arts,
                                    });
                                }
                            } else if matches!(r, PageRoute::LibPlaylists) {
                                // Guest fallback: Charts + Browse Categories
                                let (charts, cats) = tokio::join!(
                                    spotify_api::fetch_charts(&tok),
                                    spotify_api::fetch_browse_categories(&tok),
                                );
                                let mut cards: Vec<MediaCardItem> = Vec::new();
                                if let Ok(ch) = charts {
                                    cards.extend(ch.into_iter().map(platform_card_to_media_card));
                                }
                                if let Ok(ct) = cats {
                                    cards.extend(ct.into_iter().map(platform_card_to_media_card));
                                }
                                let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                    backend: PlaybackBackend::Spotify,
                                    epoch: sidebar_epoch,
                                    route_key: "playlists".to_string(),
                                    cards,
                                });
                            }
                        }
                        PageRoute::LibForYou => {
                            if let Ok(bundle) = spotify_api::fetch_home_bundle(&tok).await {
                                let mut cards: Vec<MediaCardItem> = bundle
                                    .playlists
                                    .into_iter()
                                    .map(spotify_card_to_media_card)
                                    .collect();
                                if cards.is_empty() {
                                    cards = extract_cards_from_shelves(&bundle.shelves, 24);
                                }
                                let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                    backend: PlaybackBackend::Spotify,
                                    epoch: sidebar_epoch,
                                    route_key: "foryou".to_string(),
                                    cards,
                                });
                            }
                        }
                        _ => {}
                    }
                    Self::post_ui_wake(hwnd);
                });
                return;
            }
            PlaybackBackend::CustomSource
            | PlaybackBackend::ApplePodcasts
            | PlaybackBackend::ExternalSmtc => return,
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {}
        }

        let Some(utok) = self.am_user_token_opt() else {
            return;
        };
        let backend = self.settings.playback_backend;
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let account_epoch = runtime_ctx::am_account_epoch();

        match route {
            PageRoute::LibSongs => {
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    if let Ok(items) = am_api::fetch_am_paginated_data(
                        "v1/me/library/songs?include=catalog&extend=audioTraits&limit=100&l=zh-Hans-CN",
                        Some(utok),
                        Some(sf),
                        50,
                        true,
                    )
                    .await
                    {
                        let songs = items
                            .iter()
                            .filter_map(|v| parse_track_from_am_json(v, None, None))
                            .collect();
                        let _ = tx.send(AsyncMsg::LibrarySongsLoaded {
                            backend,
                            epoch: account_epoch,
                            songs,
                        });
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            PageRoute::LibRecent
            | PageRoute::LibAlbums
            | PageRoute::LibArtists
            | PageRoute::LibPlaylists
            | PageRoute::LibForYou => {
                let (rkey, path, default_kind, max_pages) = match route {
                    PageRoute::LibRecent => (
                        "recent",
                        "v1/me/library/recently-added?limit=25&l=zh-Hans-CN",
                        "library-albums",
                        4usize,
                    ),
                    PageRoute::LibAlbums => (
                        "albums",
                        "v1/me/library/albums?limit=100&l=zh-Hans-CN",
                        "library-albums",
                        15usize,
                    ),
                    PageRoute::LibArtists => (
                        "artists",
                        AM_LIBRARY_ARTISTS_PATH,
                        "library-artists",
                        15usize,
                    ),
                    PageRoute::LibPlaylists => (
                        "playlists",
                        "v1/me/library/playlists?limit=100&l=zh-Hans-CN",
                        "library-playlists",
                        20usize,
                    ),
                    _ => (
                        "foryou",
                        "v1/me/recommendations?limit=12&l=zh-Hans-CN",
                        "playlists",
                        1usize,
                    ),
                };
                let rkey_s = rkey.to_string();
                let path_s = path.to_string();
                let dkind_s = default_kind.to_string();
                self.rt.spawn(async move {
                    let _guard = lib_guard;
                    if rkey_s == "foryou" {
                        if let Ok(json) = am_api::fetch_am_api(path_s, Some(utok), None, Some(sf)).await {
                            let mut acc = Vec::new();
                            if let Some(arr) = json.get("data").and_then(Value::as_array) {
                                for group in arr {
                                    let sub = parse_media_cards_array(
                                        group.pointer("/relationships/contents/data"),
                                        &dkind_s,
                                    );
                                    acc.extend(sub);
                                }
                            }
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                route_key: rkey_s,
                                cards: acc,
                            });
                            Self::post_ui_wake(hwnd);
                        }
                    } else if rkey_s == "artists" {
                        // Progressive first-page paint: show up to 100 artists after 1 RTT,
                        // then finish remaining pages silently in the background.
                        if let Ok(first_json) = am_api::fetch_am_api(
                            path_s.clone(),
                            Some(utok.clone()),
                            None,
                            Some(sf.clone()),
                        )
                        .await
                        {
                            let first_items = first_json
                                .get("data")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            let first_next = first_json
                                .get("next")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                                .filter(|s| !s.trim().is_empty());
                            let total_hint = first_json
                                .pointer("/meta/total")
                                .and_then(Value::as_u64)
                                .map(|n| n as usize);
                            let page1_cards = parse_media_cards_slice(&first_items, &dkind_s);
                            let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                backend,
                                epoch: sidebar_epoch,
                                route_key: rkey_s.clone(),
                                cards: page1_cards,
                            });
                            Self::post_ui_wake(hwnd);
                            if first_next.is_some() {
                                let all_items = am_api::fetch_am_remaining_pages(
                                    &path_s,
                                    first_items,
                                    first_next,
                                    total_hint,
                                    Some(utok),
                                    Some(sf),
                                    max_pages,
                                    true,
                                )
                                .await;
                                let cards = parse_media_cards_slice(&all_items, &dkind_s);
                                let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                                    backend,
                                    epoch: sidebar_epoch,
                                    route_key: rkey_s,
                                    cards,
                                });
                                Self::post_ui_wake(hwnd);
                            }
                        }
                    } else if let Ok(items) = am_api::fetch_am_paginated_data(
                        &path_s,
                        Some(utok),
                        Some(sf),
                        max_pages,
                        true,
                    )
                    .await
                    {
                        let cards = parse_media_cards_slice(&items, &dkind_s);
                        let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                            backend,
                            epoch: sidebar_epoch,
                            route_key: rkey_s,
                            cards,
                        });
                        Self::post_ui_wake(hwnd);
                    }
                });
            }
            _ => {}
        }
    }

    pub fn save_play_history_async(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        let Some(path) = PlayHistoryDiskStore::cache_path() else {
            return;
        };
        let gen = self
            .play_history_save_gen
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        if let Ok(mut guard) = self.pending_play_history_disk.lock() {
            *guard = Some(self.play_history_store.clone());
        }
        self.play_history_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        let gen_arc = std::sync::Arc::clone(&self.play_history_save_gen);
        let dirty_arc = std::sync::Arc::clone(&self.play_history_dirty);
        let snap_arc = std::sync::Arc::clone(&self.pending_play_history_disk);
        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            if gen_arc.load(std::sync::atomic::Ordering::Acquire) != gen {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                AppSettings::write_pending(&dirty_arc, &snap_arc, |store| store.save_to_path(&path));
            })
            .await;
        });
    }

    pub fn merged_recent_history_tracks(&self) -> Vec<PlayHistoryEntry> {
        let be = self.settings.playback_backend;
        merge_play_history_entries(
            self.recent_history_bundle.recent_tracks.clone(),
            self.play_history_store.entries_for(be),
            PLAY_HISTORY_MAX_PER_BACKEND,
        )
    }

    pub fn record_local_play_event(
        &mut self,
        backend: PlaybackBackend,
        track: AgentTrackInput,
        progress_sec: Option<f64>,
    ) {
        self.play_history_store
            .record_play(backend, track, current_unix_sec(), progress_sec);
        self.recent_history_rev = self.recent_history_rev.wrapping_add(1);
        self.save_play_history_async();
    }

    /// NetEase wants to know when a song starts and how long it was listened to in the end.
    fn netease_play_report(
        &self,
        ev: PlayReportEvent,
        stage: PlayReportStage,
    ) -> Option<impl std::future::Future<Output = ()> + Send + 'static> {
        let cookie = self.settings.netease_cookie.trim().to_string();
        let wanted = self.wake_hwnd != 0
            && ev.backend == PlaybackBackend::NetEase
            && self.settings.netease_scrobble
            && netease_api::has_music_u_cookie(&cookie);
        wanted.then(|| async move {
            if let Err(e) = netease_api::report_play(&ev, stage, &cookie).await {
                crate::logger::warn("netease", &format!("听歌记录上报失败（{stage:?}）：{e}"));
            }
        })
    }

    /// The song that is still playing when the program ends counts too.
    pub fn report_last_play(&mut self) {
        let Some(sess) = self.active_play_session.take() else {
            return;
        };
        if sess.reported_cloud || sess.accumulated_sec < PLAY_HISTORY_REPORT_MIN_SEC {
            return;
        }
        if let Some(report) = self.netease_play_report(sess.report(false), PlayReportStage::Finished) {
            self.rt.block_on(async {
                let _ = tokio::time::timeout(std::time::Duration::from_millis(500), report).await;
            });
        }
    }

    pub(in crate::app_ui) fn dispatch_play_report(&self, ev: PlayReportEvent) {
        if self.wake_hwnd == 0 {
            return;
        }
        match ev.backend {
            PlaybackBackend::NetEase => {
                if let Some(report) = self.netease_play_report(ev, PlayReportStage::Finished) {
                    self.rt.spawn(report);
                }
            }
            PlaybackBackend::Bilibili if self.settings.bili_report_history => {
                let ck = self.settings.bili_cookie.trim().to_string();
                if !ck.is_empty() {
                    self.rt.spawn(async move {
                        let _ = bilibili_api::report_playback_history(
                            &ev.track.id,
                            ev.played_sec,
                            &ck,
                        )
                        .await;
                    });
                }
            }
            _ => {}
        }
    }

    pub(in crate::app_ui) fn update_active_play_session(&mut self, active_be: PlaybackBackend) {
        let now = Instant::now();
        let title = self.smtc.title.trim().to_string();
        let cur_id = self
            .smtc
            .adam_id
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if title.is_empty() && cur_id.is_empty() {
            return;
        }
        let cur_key = if !cur_id.is_empty() {
            format!("{}:id:{cur_id}", active_be.mode_tag())
        } else {
            format!(
                "{}:meta:{}",
                active_be.mode_tag(),
                smtc_meta_key(&title, &self.smtc.artist)
            )
        };
        let is_playing = self.smtc.status == "Playing";
        let pos_sec = self.smtc.position_sec.max(0.0);
        let dur_sec = self.smtc.duration_sec.max(0.0);
        let threshold_sec = if dur_sec > 4.0 && dur_sec < 30.0 {
            (dur_sec * 0.5).max(5.0)
        } else {
            PLAY_HISTORY_REPORT_MIN_SEC
        };

        let same_session = self
            .active_play_session
            .as_ref()
            .is_some_and(|s| {
                // Repeated: from the end straight back to the start is another play.
                let replayed = s.accumulated_sec >= threshold_sec
                    && dur_sec > 4.0
                    && s.last_pos_sec >= dur_sec - 3.5
                    && pos_sec < 3.0;
                s.track_key == cur_key && !replayed
            });

        if !same_session {
            if let Some(prev) = self.active_play_session.take() {
                if !prev.reported_cloud && prev.accumulated_sec >= PLAY_HISTORY_REPORT_MIN_SEC {
                    let prev_dur = prev.track.duration_sec;
                    let completed =
                        prev_dur > 4.0 && prev.last_pos_sec >= prev_dur - 4.0;
                    if !prev.reported_local {
                        self.record_local_play_event(
                            prev.backend,
                            prev.track.clone(),
                            Some(prev.last_pos_sec),
                        );
                    }
                    self.dispatch_play_report(prev.report(completed));
                }
            }
            let track = AgentTrackInput {
                id: cur_id,
                catalog_id: None,
                kind: None,
                name: self.smtc.title.clone(),
                artist_name: self.smtc.artist.clone(),
                album_name: self.smtc.album.clone(),
                duration_sec: dur_sec,
                artwork_url: self.smtc.artwork_url.clone(),
                audio_traits: Vec::new(),
            };
            self.active_play_session = Some(ActivePlaySession {
                backend: active_be,
                track_key: cur_key,
                track,
                accumulated_sec: 0.0,
                last_pos_sec: pos_sec,
                last_tick: now,
                was_playing: is_playing,
                reported_start: false,
                reported_local: false,
                reported_cloud: false,
                source_kind: None,
                source_id: None,
            });
            return;
        }

        let mut report_local_payload: Option<(PlaybackBackend, AgentTrackInput, f64)> = None;
        let mut report_cloud_payload: Option<PlayReportEvent> = None;
        let mut started: Option<PlayReportEvent> = None;

        if let Some(ref mut sess) = self.active_play_session {
            // Nothing is sent while a song is paused: the time until now belongs to the state
            // before.
            if sess.was_playing {
                let dt = now
                    .saturating_duration_since(sess.last_tick)
                    .as_secs_f64()
                    .clamp(0.0, 5.0);
                sess.accumulated_sec += dt;
            }
            sess.last_tick = now;
            sess.was_playing = is_playing;
            sess.last_pos_sec = pos_sec;
            if sess.track.duration_sec <= 0.5 && dur_sec > 0.5 {
                sess.track.duration_sec = dur_sec;
            }
            if sess.track.artwork_url.is_none() && self.smtc.artwork_url.is_some() {
                sess.track.artwork_url = self.smtc.artwork_url.clone();
            }
            if !sess.reported_local && sess.accumulated_sec >= threshold_sec {
                sess.reported_local = true;
                report_local_payload = Some((sess.backend, sess.track.clone(), pos_sec));
            }
            if !sess.reported_start && sess.accumulated_sec >= PLAY_REPORT_START_SEC {
                sess.reported_start = true;
                started = Some(sess.report(false));
            }
            let near_eof = dur_sec > 4.0 && pos_sec >= dur_sec - 3.5;
            let long_enough = sess.accumulated_sec >= threshold_sec;
            // NetEase counts the time listened to, which is known only at the end.
            let due = if sess.backend == PlaybackBackend::NetEase {
                long_enough && near_eof
            } else {
                long_enough || near_eof
            };
            if !sess.reported_cloud && due {
                sess.reported_cloud = true;
                report_cloud_payload = Some(sess.report(near_eof));
            }
        }
        if let Some(report) =
            started.and_then(|ev| self.netease_play_report(ev, PlayReportStage::Started))
        {
            self.rt.spawn(report);
        }
        if let Some((be, tr, pos)) = report_local_payload {
            self.record_local_play_event(be, tr, Some(pos));
        }
        if let Some(ev) = report_cloud_payload {
            self.dispatch_play_report(ev);
        }
    }

    /// Coalesces `PlaylistDiskCache` disk persistence over a 1,200ms debounce window so startup sync
    /// writes once instead of 17x full 1.46 MB atomic rewrites (24.9 MB + 17x FlushFileBuffers!).
    pub fn save_playlist_cache_async(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        let Some(path) = PlaylistDiskCache::cache_path() else {
            return;
        };
        let gen = self
            .playlist_cache_save_gen
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        if let Ok(mut guard) = self.pending_playlist_cache_disk.lock() {
            *guard = Some(self.playlist_cache.clone());
        }
        self.playlist_cache_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        let gen_arc = std::sync::Arc::clone(&self.playlist_cache_save_gen);
        let dirty_arc = std::sync::Arc::clone(&self.playlist_cache_dirty);
        let snap_arc = std::sync::Arc::clone(&self.pending_playlist_cache_disk);
        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            if gen_arc.load(std::sync::atomic::Ordering::Acquire) != gen {
                return;
            }
            let _ = tokio::task::spawn_blocking(move || {
                AppSettings::write_pending(&dirty_arc, &snap_arc, |cache| cache.save_to_path(&path));
            })
            .await;
        });
    }

    /// Refreshes Apple Music's sidebar playlist cache even when the user is currently browsing
    /// another backend (e.g. immediately after transferring a NetEase/QQ playlist into Apple Music).
    pub fn refresh_am_sidebar_playlists_cache_async(&self) {
        if self.wake_hwnd == 0 {
            return;
        }
        let Some(utok) = self.am_user_token_opt() else {
            return;
        };
        let sf = self.settings.storefront.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let account_epoch = runtime_ctx::am_account_epoch();
        self.rt.spawn(async move {
            if let Ok(items) = am_api::fetch_am_paginated_data(
                "v1/me/library/playlists?limit=100&l=zh-Hans-CN",
                Some(utok),
                Some(sf),
                20,
                true,
            )
            .await
            {
                if runtime_ctx::am_account_epoch() != account_epoch {
                    return;
                }
                let cards = parse_media_cards_slice(&items, "library-playlists");
                let _ = tx.send(AsyncMsg::AmSidebarPlaylistsCacheRefreshed {
                    epoch: account_epoch,
                    cards,
                });
                Self::post_ui_wake(hwnd);
            }
        });
    }

    /// Returns `sidebar_playlists` merged with any pure local Apple Music virtual playlists
    /// (created when transferring/adding tracks without `user_token` or when AM cloud creation failed).
    pub fn sidebar_playlists_with_virtual(&self) -> Vec<MediaCardItem> {
        let mut out = self.sidebar_playlists.clone();
        if self.settings.playback_backend.is_apple_music() && !self.am_virtual_playlists.is_empty() {
            for vp in &self.am_virtual_playlists {
                if !out.iter().any(|p| p.id == vp.id) {
                    let cnt = self.pending_sync_count_for_playlist(&vp.id);
                    out.push(MediaCardItem {
                        id: vp.id.clone(),
                        kind: "am-virtual-playlist".to_string(),
                        title: vp.name.clone(),
                        subtitle: if cnt > 0 {
                            format!("本地播放列表 · {cnt} 首")
                        } else {
                            "本地播放列表".to_string()
                        },
                        description: String::new(),
                        artwork_url: None,
                        badge: None,
                        track_input: None,
                    });
                }
            }
        }
        out
    }

    /// Invalidates SWR memory cache, disk playlist cache, and library route timestamps for affected
    /// Apple Music playlists & library songs so newly synced/added tracks never disappear for 120s!
    pub fn invalidate_am_library_caches(
        &mut self,
        affected_playlist_ids: &[String],
        invalidate_songs: bool,
    ) {
        let mut disk_dirty = false;
        for pid in affected_playlist_ids {
            if pid.is_empty() {
                continue;
            }
            for be in [PlaybackBackend::AppleMusicNative, PlaybackBackend::AppleMusicWeb] {
                for kind in ["library-playlists", "playlists", "am-virtual-playlist"] {
                    let k = Self::detail_cache_key(be, kind, pid);
                    self.detail_mem_cache.remove(&k);
                    self.detail_mem_meta_cache.remove(&k);
                    self.detail_mem_lru.remove(&k);
                }
            }
            if self.playlist_cache.details.remove(pid).is_some() {
                disk_dirty = true;
            }
        }
        if disk_dirty {
            self.save_playlist_cache_async();
        }
        if invalidate_songs {
            for be in [PlaybackBackend::AppleMusicNative, PlaybackBackend::AppleMusicWeb] {
                self.lib_route_fetched_at
                    .remove(&Self::lib_route_cache_key(be, "songs"));
                self.lib_route_fetched_at
                    .remove(&Self::lib_route_cache_key(be, "recent"));
            }
        }
        if !affected_playlist_ids.is_empty() {
            for be in [PlaybackBackend::AppleMusicNative, PlaybackBackend::AppleMusicWeb] {
                self.lib_route_fetched_at
                    .remove(&Self::lib_route_cache_key(be, "playlists"));
            }
        }
    }

    pub fn apply_loaded_container_detail(&mut self, mut data: ContainerDetailData) {
        if self.settings.playback_backend.is_apple_music() {
            self.fetch_am_favorites_for_tracks(&data.tracks);
        }
        if self.settings.playback_backend.is_apple_music()
            && data.kind.contains("playlist")
            && !am_import::is_virtual_playlist_id(&data.id)
            && !self.am_pending_sync.is_empty()
        {
            let reconciled = am_import::reconcile_pending_entries_with_cloud_tracks(
                &mut self.am_pending_sync,
                Some(&data.id),
                &data.tracks,
            );
            if reconciled > 0 {
                sync_am_pending_runtime_paths(&self.am_pending_sync);
                self.save_pending_sync_if_live();
                self.lib_songs_rev = self.lib_songs_rev.wrapping_add(1);
                self.downloads_rev = self.downloads_rev.wrapping_add(1);
            }
        }
        if data.motion_video_url.is_none()
            && self.pending_detail_id == data.id
            && self.pending_detail_motion_url.is_some()
        {
            data.motion_video_url = self.pending_detail_motion_url.clone();
        }
        if data.artwork_url.is_none()
            && self.pending_detail_id == data.id
            && self.pending_detail_artwork.is_some()
        {
            data.artwork_url = self.pending_detail_artwork.clone();
        }
        if is_artist_media_kind(&data.kind)
            && !data.id.is_empty()
            && !data.id.starts_with("resolving:")
            && !data.title.trim().is_empty()
        {
            if self.artist_name_id_cache.len() > 512 {
                self.artist_name_id_cache.clear();
            }
            self.artist_name_id_cache.insert(
                (
                    self.settings.playback_backend,
                    data.title.trim().to_lowercase(),
                ),
                (
                    data.kind.clone(),
                    data.id.clone(),
                    data.title.clone(),
                    data.artwork_url.clone(),
                ),
            );
        }
        if data.kind.contains("playlist") {
            self.playlist_cache
                .upsert_detail(&data, current_unix_sec());
            self.save_playlist_cache_async();
        }
        // Strict route guard: never overwrite currently open playlist/album with an out-of-order response!
        let matches_active_route = matches!(
            &self.route,
            PageRoute::ContainerDetail { id, .. } if id == &data.id
        );
        if !matches_active_route {
            return;
        }
        // Preserve already-known track artwork URLs across SWR background revalidations so an
        // already-displayed track cover never dips to `None` / black while metadata updates.
        if let Some(ref prev) = self.detail_data {
            if prev.id == data.id && data.tracks.iter().any(|t| t.artwork_url.is_none()) {
                let mut known: HashMap<&str, &String> = HashMap::new();
                for pt in &prev.tracks {
                    if let Some(art) = &pt.artwork_url {
                        for id in [pt.effective_adam_id_str(), pt.id.as_str()] {
                            if !id.is_empty() {
                                known.entry(id).or_insert(art);
                            }
                        }
                    }
                }
                for tr in &mut data.tracks {
                    if tr.artwork_url.is_none() {
                        tr.artwork_url = known
                            .get(tr.effective_adam_id_str())
                            .or_else(|| known.get(tr.id.as_str()))
                            .map(|art| art.to_string());
                    }
                }
            }
        }
        let same_open_playlist = data.kind.contains("playlist");
        if same_open_playlist && !self.settings.reduce_motion {
            if let Some(ref prev) = self.detail_data {
                if prev.id == data.id && prev.tracks != data.tracks {
                    if let Some(entries) = compute_playlist_diff(&prev.tracks, &data.tracks) {
                        self.playlist_diff_anim = Some(PlaylistDiffAnimState {
                            container_id: data.id.clone(),
                            started_at: Instant::now(),
                            duration_sec: 0.58,
                            old_tracks: prev.tracks.clone(),
                            new_tracks: data.tracks.clone(),
                            entries,
                            bake_slots: HashMap::with_capacity(24),
                        });
                    }
                }
            }
        }
        if self
            .detail_data
            .as_ref()
            .map_or(true, |prev| prev.id != data.id || prev.kind != data.kind)
        {
            self.artist_release_tab = 0;
            self.sync_detail_sort_for_container(&data.kind, &data.id);
            self.detail_desc_scroll_y = 0.0;
            self.detail_desc_scroll_target_y = 0.0;
            self.detail_desc_scroll_vel_y = 0.0;
            self.detail_desc_max_scroll_y = 0.0;
        } else {
            self.artist_release_tab = self.artist_release_tab.min(data.release_sections.len());
        }
        self.detail_data = Some(data);
        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
        self.cache_current_detail_for_history();
    }

    pub fn dispatch_background_playlist_sync(&mut self) {
        if !self.settings.playback_backend.is_apple_music() {
            return;
        }
        let Some(utok) = self.am_user_token_opt() else {
            return;
        };
        if self
            .playlist_sync_in_flight
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            // Properly coalesce overlapping startup / periodic playlist sync requests!
            return;
        }
        let in_flight_flag = std::sync::Arc::clone(&self.playlist_sync_in_flight);
        let backend = self.settings.playback_backend;
        *ACTIVE_PLAYLIST_SYNC_BACKEND
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(backend);
        let sf = self.settings.storefront.clone();
        let sidebar_epoch = self.sidebar_epoch;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;

        let mut targets: Vec<(String, String, String)> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        if let PageRoute::ContainerDetail {
            ref kind,
            ref id,
            ref title_hint,
        } = self.route
        {
            if kind.contains("playlist")
                && is_sidebar_playlist_kind_for_backend(kind, backend)
                && seen_ids.insert(id.clone())
            {
                targets.push((kind.clone(), id.clone(), title_hint.clone()));
            }
        }
        for det in self.playlist_cache.details.values() {
            if det.kind.contains("playlist")
                && is_sidebar_playlist_kind_for_backend(&det.kind, backend)
                && seen_ids.insert(det.id.clone())
            {
                targets.push((det.kind.clone(), det.id.clone(), det.title.clone()));
            }
        }
        for pl in &self.sidebar_playlists {
            if pl.kind.contains("playlist")
                && is_sidebar_playlist_kind_for_backend(&pl.kind, backend)
                && seen_ids.insert(pl.id.clone())
            {
                targets.push((pl.kind.clone(), pl.id.clone(), pl.title.clone()));
            }
        }

        // Snapshot of what is already cached so the async task can skip unchanged playlists.
        let cached_state = Self::snapshot_cached_playlist_sync_state(
            &self.playlist_cache,
            &self.detail_mem_cache,
            backend,
        );
        // The open detail view keeps its catalog `editorialVideo` probe; everything else skips it.
        let open_route_id = match self.route {
            PageRoute::ContainerDetail { ref id, .. } => Some(id.clone()),
            _ => None,
        };
        // `schedule_background_prewarm` skips its own `v1/me/library/playlists` request while this
        // sync is in flight, so publish the result to the Library route cache as well.
        let publish_library_route = self.settings.page_cache_enabled;
        let account_epoch = runtime_ctx::am_account_epoch();

        self.rt.spawn(async move {
            struct SyncInFlightGuard(
                std::sync::Arc<std::sync::atomic::AtomicBool>,
                PlaybackBackend,
            );
            impl Drop for SyncInFlightGuard {
                fn drop(&mut self) {
                    {
                        let mut g = ACTIVE_PLAYLIST_SYNC_BACKEND
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if *g == Some(self.1) {
                            *g = None;
                        }
                    }
                    self.0.store(false, std::sync::atomic::Ordering::Release);
                }
            }
            let _sync_guard = SyncInFlightGuard(in_flight_flag, backend);

            let mut remote_lmd: HashMap<String, String> = HashMap::new();
            if let Ok(items) = am_api::fetch_am_paginated_data(
                "v1/me/library/playlists?limit=100&l=zh-Hans-CN",
                Some(utok.clone()),
                Some(sf.clone()),
                20,
                true,
            )
            .await
            {
                remote_lmd = extract_playlist_last_modified_map(&items);
                let cards = parse_media_cards_slice(&items, "library-playlists");
                drop(items);
                for c in &cards {
                    if c.kind.contains("playlist") && seen_ids.insert(c.id.clone()) {
                        targets.push((c.kind.clone(), c.id.clone(), c.title.clone()));
                    }
                }
                if get_active_playback_backend() != backend {
                    return;
                }
                if publish_library_route {
                    let _ = tx.send(AsyncMsg::LibraryCardsLoaded {
                        backend,
                        epoch: sidebar_epoch,
                        route_key: "playlists".to_string(),
                        cards: cards.clone(),
                    });
                }
                let _ = tx.send(AsyncMsg::SidebarPlaylistsLoaded {
                    backend,
                    epoch: sidebar_epoch,
                    playlists: cards,
                });
                Self::post_ui_wake(hwnd);
            }

            let mut to_fetch = select_playlists_needing_sync(targets, &remote_lmd, &cached_state);
            to_fetch.truncate(64);
            if to_fetch.is_empty() {
                return;
            }

            // Bounded concurrency (no artificial inter-request sleep).
            let mut queue = to_fetch.into_iter();
            let mut set: tokio::task::JoinSet<Option<(ContainerDetailData, Option<String>)>> =
                tokio::task::JoinSet::new();
            loop {
                while set.len() < PLAYLIST_SYNC_CONCURRENCY {
                    let Some(target) = queue.next() else {
                        break;
                    };
                    if get_active_playback_backend() != backend {
                        set.abort_all();
                        return;
                    }
                    let skip_editorial_video = open_route_id.as_deref() != Some(target.id.as_str());
                    let sf_t = sf.clone();
                    let utok_t = utok.clone();
                    set.spawn(async move {
                        if get_active_playback_backend() != backend {
                            return None;
                        }
                        Self::fetch_container_detail_api_ex(
                            sf_t,
                            Some(utok_t),
                            target.kind,
                            target.id,
                            target.title_hint,
                            skip_editorial_video,
                        )
                        .await
                        .ok()
                        .map(|d| (d, target.remote_lmd))
                    });
                }
                let Some(joined) = set.join_next().await else {
                    break;
                };
                if get_active_playback_backend() != backend {
                    set.abort_all();
                    return;
                }
                if let Ok(Some((detail, lmd))) = joined {
                    if let Some(ts) = lmd.as_deref() {
                        note_playlist_last_modified(&detail.id, ts);
                    }
                    if backend.is_apple_music()
                        && runtime_ctx::am_account_epoch() != account_epoch
                    {
                        set.abort_all();
                        return;
                    }
                    let _ = tx.send(AsyncMsg::PlaylistBackgroundUpdated {
                        backend,
                        epoch: account_epoch,
                        data: detail,
                    });
                    Self::post_ui_wake(hwnd);
                }
            }
        });
    }

    /// Builds `playlist_id -> (cached lastModifiedDate, cached tracks non-empty)` from the disk
    /// playlist cache, also counting tracks found in the in-memory detail cache.
    pub(in crate::app_ui) fn snapshot_cached_playlist_sync_state(
        disk: &PlaylistDiskCache,
        mem: &HashMap<String, (std::sync::Arc<ContainerDetailData>, Instant)>,
        backend: PlaybackBackend,
    ) -> HashMap<String, (Option<String>, bool)> {
        let mut out: HashMap<String, (Option<String>, bool)> =
            HashMap::with_capacity(disk.details.len());
        for (id, det) in &disk.details {
            if !is_sidebar_playlist_kind_for_backend(&det.kind, backend) {
                continue;
            }
            let mut has_tracks = !det.tracks.is_empty();
            if !has_tracks {
                let k = Self::detail_cache_key(backend, &det.kind, id);
                has_tracks = mem.get(&k).is_some_and(|(d, _)| !d.tracks.is_empty());
            }
            out.insert(id.clone(), (det.last_modified_date.clone(), has_tracks));
        }
        out
    }

    pub fn fetch_container_detail(&mut self, kind: String, id: String, title_hint: String) {
        self.fetch_container_detail_ex(kind, id, title_hint, false);
    }

    pub fn fetch_container_detail_ex(
        &mut self,
        kind: String,
        id: String,
        title_hint: String,
        force_refresh: bool,
    ) {
        self.abort_pending_detail_fetch();
        self.detail_req_seq = self.detail_req_seq.wrapping_add(1);
        let req_seq = self.detail_req_seq;
        let expected_id = id.clone();
        let backend = self.settings.playback_backend;
        self.playlist_diff_anim = None;
        self.detail_error = None;
        if self
            .detail_data
            .as_ref()
            .map_or(true, |d| d.id != id || d.kind != kind)
        {
            self.detail_load_fx.reset();
            self.detail_ui.about = DetailAbout::default();
            self.artist_release_tab = 0;
            self.sync_detail_sort_for_container(&kind, &id);
            self.detail_desc_scroll_y = 0.0;
            self.detail_desc_scroll_target_y = 0.0;
            self.detail_desc_scroll_vel_y = 0.0;
            self.detail_desc_max_scroll_y = 0.0;
            self.detail_creator = None;
            self.detail_extra_tags.clear();
            self.detail_initial_track_index = None;
            self.detail_is_subscribed = None;
        }

        // Temporary placeholder route while resolving an artist name -> ID in the background.
        if id.starts_with("resolving:") {
            self.detail_loading = true;
            self.detail_data = None;
            self.detail_error = None;
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            return;
        }

        // Pure local Apple Music virtual playlist: load instantaneously from local ledger with 0 network calls!
        if kind == "am-virtual-playlist" || am_import::is_virtual_playlist_id(&id) {
            let vp_name = self
                .am_virtual_playlists
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if !title_hint.is_empty() {
                        title_hint.clone()
                    } else {
                        "本地播放列表".to_string()
                    }
                });
            let first_art = self
                .am_pending_sync
                .iter()
                .find(|e| e.targets_playlist(&id) && e.artwork_url.is_some())
                .and_then(|e| e.artwork_url.clone());
            self.detail_loading = false;
            self.detail_data = Some(ContainerDetailData {
                kind: "am-virtual-playlist".to_string(),
                id,
                title: vp_name,
                subtitle: "本地播放列表 · 未同步".to_string(),
                description: "保存在本机。配置个人资料库授权后可同步到 Apple Music。".to_string(),
                artwork_url: first_art,
                motion_video_url: None,
                tracks: Vec::new(),
                related_albums: Vec::new(),
                release_sections: Vec::new(),
            });
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            self.cache_current_detail_for_history();
            return;
        }

        // Playlists made from local songs are already in memory.
        if let Some(detail) = local_media::user_playlist_detail(&id) {
            self.show_user_playlist(detail);
            self.cache_current_detail_for_history();
            return;
        }

        // Stale-While-Revalidate (SWR): display cached details in 0ms and skip redundant network calls
        // if fresh (<120s); revalidate silently in the background if stale (>=120s)!
        if self.settings.page_cache_enabled && !force_refresh {
            if let Some((cached, cached_meta, fetched_at)) =
                self.get_detail_mem_cache_with_meta(&kind, &id)
            {
                self.artist_release_tab = self.artist_release_tab.min(cached.release_sections.len());
                self.detail_data = Some(cached);
                self.apply_detail_extra_meta(cached_meta);
                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                self.detail_loading = false;
                if fetched_at.elapsed().as_secs() < Self::SWR_FRESH_TTL_SECS {
                    return;
                }
            } else if kind.contains("playlist") {
                if let Some(cached) = self
                    .playlist_cache
                    .details
                    .get(&id)
                    .filter(|c| c.kind == kind)
                    .cloned()
                {
                    let det = cached.to_detail();
                    let hist_key = Self::detail_cache_key(backend, &kind, &id);
                    let cached_meta = self
                        .detail_mem_meta_cache
                        .get(&hist_key)
                        .cloned()
                        .or_else(|| {
                            self.detail_history_cache
                                .iter()
                                .find(|(k, _, _)| k == &hist_key)
                                .and_then(|(_, _, m)| m.clone())
                        });
                    self.detail_data = Some(det.clone());
                    self.apply_detail_extra_meta(cached_meta.clone());
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                    self.detail_loading = false;
                    let disk_age = current_unix_sec().saturating_sub(cached.updated_unix_sec);
                    // Only treat disk cache as fresh when written with paginated schema v2+
                    // (v0/v1 caches could hold truncated 100-track playlists and must revalidate!)
                    if self.playlist_cache.schema_version >= PLAYLIST_CACHE_SCHEMA_VERSION
                        && disk_age < Self::SWR_FRESH_TTL_SECS
                    {
                        self.put_detail_mem_cache_arc_with_meta(
                            backend,
                            &kind,
                            &id,
                            std::sync::Arc::new(det),
                            cached_meta,
                        );
                        return;
                    }
                } else {
                    self.detail_loading = true;
                    self.detail_data = None;
                    self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
                }
            } else {
                self.detail_loading = true;
                self.detail_data = None;
                self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            }
        } else if force_refresh && self.detail_data.as_ref().is_some_and(|d| d.id == id) {
            self.detail_loading = false;
        } else {
            self.detail_loading = true;
            self.detail_data = None;
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
        }

        // Reuse an already in-flight hover prefetch for this exact container instead of
        // aborting it and restarting the network round-trip from zero.
        let req_cache_key = Self::detail_cache_key(backend, &kind, &id);
        if !force_refresh
            && self
                .hover_prefetch_in_flight
                .as_ref()
                .is_some_and(|(k, _)| k == &req_cache_key)
        {
            self.detail_loading = true;
            self.detail_data = None;
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            return;
        }

        let sf = self.settings.storefront.clone();
        let utok = self.am_user_token_opt();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let req_kind = kind.clone();

        let handle = self.rt.spawn(async move {
            if backend.is_apple_music()
                && (kind == "artists" || kind == "artist" || kind == "library-artists")
            {
                let am_locale = i18n::am_api_locale();
                if let Some((initial_res, pending_expand)) =
                    Self::fetch_am_artist_fast_with_pending(
                        sf.clone(),
                        utok.clone(),
                        kind.clone(),
                        id.clone(),
                        title_hint.clone(),
                        am_locale,
                    )
                    .await
                {
                    let _ = tx.send(AsyncMsg::ContainerLoaded {
                        seq: req_seq,
                        backend,
                        req_kind: req_kind.clone(),
                        expected_id: expected_id.clone(),
                        res: initial_res.clone(),
                        extra_meta: None,
                    });
                    Self::post_ui_wake(hwnd);
                    if let (Ok(base_detail), Some(expand_job)) = (initial_res, pending_expand) {
                        let tx_bg = tx.clone();
                        let sf_bg = sf;
                        let utok_bg = utok;
                        let req_kind_bg = req_kind;
                        let expected_id_bg = expected_id;
                        tokio::spawn(async move {
                            if get_active_playback_backend() != backend {
                                return;
                            }
                            let expanded = Self::expand_catalog_artist_views(
                                sf_bg,
                                utok_bg,
                                am_locale,
                                base_detail,
                                expand_job,
                            )
                            .await;
                            let _ = tx_bg.send(AsyncMsg::ArtistViewsExpanded {
                                seq: req_seq,
                                backend,
                                req_kind: req_kind_bg,
                                expected_id: expected_id_bg,
                                data: expanded,
                            });
                            Self::post_ui_wake(hwnd);
                        });
                    }
                    return;
                }
            }
            let (res, extra_meta) =
                match Self::fetch_container_detail_with_meta(sf, utok, kind, id, title_hint).await {
                    Ok((det, meta)) => (Ok(det), meta),
                    Err(e) => (Err(e), None),
                };
            let _ = tx.send(AsyncMsg::ContainerLoaded {
                seq: req_seq,
                backend,
                req_kind,
                expected_id,
                res,
                extra_meta,
            });
            Self::post_ui_wake(hwnd);
        });
        self.detail_task_abort = Some(handle.abort_handle());
    }

    pub(in crate::app_ui) async fn fetch_am_artist_fast_with_pending(
        sf: String,
        utok: Option<String>,
        kind: String,
        id: String,
        title_hint: String,
        am_locale: &str,
    ) -> Option<(
        Result<ContainerDetailData, String>,
        Option<PendingArtistExpandJob>,
    )> {
        let (catalog_artist_id, resolved_name, meta_item) = if kind == "library-artists" {
            let meta_p = format!("v1/me/library/artists/{id}?include=catalog&l={am_locale}");
            let meta_json = am_api::fetch_am_api(meta_p, utok.clone(), None, Some(sf.clone()))
                .await
                .ok();
            let resolved_name = meta_json
                .as_ref()
                .and_then(|j| {
                    j.pointer("/data/0/attributes/name")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| title_hint.clone());
            let mut cat_id = meta_json.as_ref().and_then(|j| {
                j.pointer("/data/0/relationships/catalog/data/0/id")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });
            if cat_id.is_none() && !resolved_name.trim().is_empty() {
                if let Some((cid, _)) =
                    am_api::resolve_artist_by_name(resolved_name.trim(), &sf, utok.clone()).await
                {
                    if !cid.trim().is_empty() {
                        cat_id = Some(cid);
                    }
                }
            }
            let meta_item = meta_json.and_then(|j| j.pointer("/data/0").cloned());
            let Some(cid) = cat_id else {
                // Fall back to standard search path when no catalog artist ID exists.
                return None;
            };
            (cid, resolved_name, meta_item)
        } else {
            (id.clone(), title_hint, None)
        };

        let path = am_api::build_catalog_artist_fast_views_path(&sf, &catalog_artist_id, am_locale);
        let json = match am_api::fetch_am_api(path, utok, None, Some(sf)).await {
            Ok(j) => j,
            Err(e) => return Some((Err(e), None)),
        };
        let Some(root) = json.pointer("/data/0") else {
            return Some((Err("未找到艺人".to_string()), None));
        };
        let mut view_rows: Vec<(&'static str, &'static str, Vec<Value>)> =
            Vec::with_capacity(am_api::ARTIST_RELEASE_VIEWS.len());
        let mut pending_views: Vec<PendingArtistViewSlice> =
            Vec::with_capacity(am_api::ARTIST_RELEASE_VIEWS.len());
        let mut has_next = false;

        for (idx, &(vk, vtitle)) in am_api::ARTIST_RELEASE_VIEWS.iter().enumerate() {
            let view_node = root.pointer(&format!("/views/{vk}"));
            let first_items = view_node
                .and_then(|v| v.get("data"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let next_href = view_node
                .and_then(|v| v.get("next"))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let total_hint = view_node
                .and_then(|v| v.pointer("/meta/total"))
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            if next_href.is_some() {
                has_next = true;
            }
            view_rows.push((vk, vtitle, first_items.clone()));
            pending_views.push(PendingArtistViewSlice {
                idx,
                key: vk,
                title: vtitle,
                first_items,
                next_href,
                total_hint,
            });
        }

        let mut detail = Self::assemble_catalog_artist_detail(
            root,
            view_rows,
            id,
            kind,
            &resolved_name,
        );
        if detail.artwork_url.is_none() {
            let first_album_art = detail
                .related_albums
                .iter()
                .find_map(|a| a.artwork_url.clone())
                .or_else(|| detail.tracks.iter().find_map(|t| t.artwork_url.clone()));
            if let Some(ref item) = meta_item {
                detail.artwork_url =
                    am_api::extract_artist_avatar_url(item, first_album_art.as_deref(), 600);
            }
        }
        let expand_job = has_next.then_some(PendingArtistExpandJob {
            catalog_artist_id,
            views: pending_views,
        });
        Some((Ok(detail), expand_job))
    }

    pub(in crate::app_ui) async fn expand_catalog_artist_views(
        sf: String,
        utok: Option<String>,
        am_locale: &str,
        mut base: ContainerDetailData,
        job: PendingArtistExpandJob,
    ) -> ContainerDetailData {
        let mut view_results: Vec<(&'static str, &'static str, Vec<Value>)> = job
            .views
            .iter()
            .map(|v| (v.key, v.title, v.first_items.clone()))
            .collect();
        let mut pending_pages: tokio::task::JoinSet<(usize, Vec<Value>)> =
            tokio::task::JoinSet::new();
        for v in job.views {
            if let Some(next_href) = v.next_href {
                let page_path = am_api::build_catalog_artist_view_page_path(
                    &sf,
                    &job.catalog_artist_id,
                    v.key,
                    am_locale,
                );
                let utok_c = utok.clone();
                let sf_c = sf.clone();
                let idx = v.idx;
                pending_pages.spawn(async move {
                    let merged = am_api::fetch_am_remaining_pages(
                        &page_path,
                        v.first_items,
                        Some(next_href),
                        v.total_hint,
                        utok_c,
                        Some(sf_c),
                        5,
                        true,
                    )
                    .await;
                    (idx, merged)
                });
            }
        }
        while let Some(joined) = pending_pages.join_next().await {
            if let Ok((idx, merged)) = joined {
                if let Some(slot) = view_results.get_mut(idx) {
                    slot.2 = merged;
                }
            }
        }
        let (release_sections, related_albums) = Self::build_artist_release_sections(view_results);
        base.release_sections = release_sections;
        base.related_albums = related_albums;
        base
    }

    fn build_artist_release_sections(
        view_results: Vec<(&'static str, &'static str, Vec<Value>)>,
    ) -> (Vec<ArtistReleaseSection>, Vec<MediaCardItem>) {
        let mut release_sections = Vec::new();
        let mut related_albums = Vec::new();
        let mut seen_union_ids: HashSet<String> = HashSet::new();
        for (vk, vtitle, raw_items) in view_results {
            let cards = parse_artist_release_cards_slice(&raw_items);
            if cards.is_empty() {
                continue;
            }
            for card in &cards {
                if seen_union_ids.insert(card.id.clone()) {
                    related_albums.push(card.clone());
                }
            }
            release_sections.push(ArtistReleaseSection {
                key: vk.to_string(),
                title: vtitle.to_string(),
                items: cards,
            });
        }
        (release_sections, related_albums)
    }

    fn assemble_catalog_artist_detail(
        root: &Value,
        view_results: Vec<(&'static str, &'static str, Vec<Value>)>,
        route_id: String,
        route_kind: String,
        title_hint: &str,
    ) -> ContainerDetailData {
        let title = root
            .pointer("/attributes/name")
            .and_then(Value::as_str)
            .unwrap_or(title_hint)
            .to_string();
        let subtitle = root
            .pointer("/attributes/genreNames/0")
            .and_then(Value::as_str)
            .map(|g| format!("艺人 · {g}"))
            .unwrap_or_else(|| "Apple Music 艺人".to_string());
        let description = root
            .pointer("/attributes/editorialNotes/short")
            .or_else(|| root.pointer("/attributes/editorialNotes/standard"))
            .and_then(Value::as_str)
            .map(strip_html_tags)
            .unwrap_or_default();
        let tracks = root
            .pointer("/views/top-songs/data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        Some(with_am_marks(
                            parse_track_from_am_json(t, None, None)?,
                            t,
                            false,
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let (release_sections, related_albums) = Self::build_artist_release_sections(view_results);
        let first_album_art = related_albums
            .iter()
            .find_map(|a| a.artwork_url.clone())
            .or_else(|| tracks.iter().find_map(|t| t.artwork_url.clone()));
        let artwork_url = am_api::extract_artist_avatar_url(root, first_album_art.as_deref(), 600);
        ContainerDetailData {
            id: route_id,
            kind: route_kind,
            title,
            subtitle,
            description,
            artwork_url,
            motion_video_url: None,
            tracks,
            related_albums,
            release_sections,
        }
    }

    pub(in crate::app_ui) async fn fetch_catalog_artist_detail(
        sf: &str,
        catalog_artist_id: &str,
        route_id: String,
        route_kind: String,
        title_hint: &str,
        utok: Option<String>,
        am_locale: &str,
    ) -> Result<ContainerDetailData, String> {
        let path = am_api::build_catalog_artist_views_path(sf, catalog_artist_id, am_locale);
        let json = am_api::fetch_am_api(path, utok.clone(), None, Some(sf.to_string())).await?;
        let root = json
            .pointer("/data/0")
            .ok_or_else(|| "未找到艺人".to_string())?;
        let title = root
            .pointer("/attributes/name")
            .and_then(Value::as_str)
            .unwrap_or(title_hint)
            .to_string();
        let subtitle = root
            .pointer("/attributes/genreNames/0")
            .and_then(Value::as_str)
            .map(|g| format!("艺人 · {g}"))
            .unwrap_or_else(|| "Apple Music 艺人".to_string());
        let description = root
            .pointer("/attributes/editorialNotes/short")
            .or_else(|| root.pointer("/attributes/editorialNotes/standard"))
            .and_then(Value::as_str)
            .map(strip_html_tags)
            .unwrap_or_default();
        let tracks = root
            .pointer("/views/top-songs/data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| Some(with_am_marks(parse_track_from_am_json(t, None, None)?, t, false)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let mut view_results: Vec<(&'static str, &'static str, Vec<Value>)> =
            Vec::with_capacity(am_api::ARTIST_RELEASE_VIEWS.len());
        let mut pending_pages: tokio::task::JoinSet<(usize, Vec<Value>)> =
            tokio::task::JoinSet::new();

        for (idx, &(vk, vtitle)) in am_api::ARTIST_RELEASE_VIEWS.iter().enumerate() {
            let view_node = root.pointer(&format!("/views/{vk}"));
            let first_items = view_node
                .and_then(|v| v.get("data"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let next_href = view_node
                .and_then(|v| v.get("next"))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let total_hint = view_node
                .and_then(|v| v.pointer("/meta/total"))
                .and_then(Value::as_u64)
                .map(|n| n as usize);

            if let Some(next_href) = next_href {
                view_results.push((vk, vtitle, Vec::new()));
                let page_path = am_api::build_catalog_artist_view_page_path(
                    sf,
                    catalog_artist_id,
                    vk,
                    am_locale,
                );
                let utok_c = utok.clone();
                let sf_c = sf.to_string();
                pending_pages.spawn(async move {
                    let merged = am_api::fetch_am_remaining_pages(
                        &page_path,
                        first_items,
                        Some(next_href),
                        total_hint,
                        utok_c,
                        Some(sf_c),
                        5,
                        true,
                    )
                    .await;
                    (idx, merged)
                });
            } else {
                view_results.push((vk, vtitle, first_items));
            }
        }

        while let Some(joined) = pending_pages.join_next().await {
            if let Ok((idx, merged)) = joined {
                if let Some(slot) = view_results.get_mut(idx) {
                    slot.2 = merged;
                }
            }
        }

        let mut release_sections = Vec::new();
        let mut related_albums = Vec::new();
        let mut seen_union_ids: HashSet<String> = HashSet::new();

        for (vk, vtitle, raw_items) in view_results {
            let cards = parse_artist_release_cards_slice(&raw_items);
            if cards.is_empty() {
                continue;
            }
            for card in &cards {
                if seen_union_ids.insert(card.id.clone()) {
                    related_albums.push(card.clone());
                }
            }
            release_sections.push(ArtistReleaseSection {
                key: vk.to_string(),
                title: vtitle.to_string(),
                items: cards,
            });
        }

        let first_album_art = related_albums
            .iter()
            .find_map(|a| a.artwork_url.clone())
            .or_else(|| tracks.iter().find_map(|t| t.artwork_url.clone()));
        let artwork_url = am_api::extract_artist_avatar_url(root, first_album_art.as_deref(), 600);

        Ok(ContainerDetailData {
            id: route_id,
            kind: route_kind,
            title,
            subtitle,
            description,
            artwork_url,
            motion_video_url: None,
            tracks,
            related_albums,
            release_sections,
        })
    }

    fn platform_detail_backend_for_kind(kind: &str) -> Option<PlaybackBackend> {
        if kind.starts_with("ne-") {
            Some(PlaybackBackend::NetEase)
        } else if kind.starts_with("qq-") {
            Some(PlaybackBackend::QQMusic)
        } else if kind.starts_with("kg-") {
            Some(PlaybackBackend::KuGou)
        } else if kind == "podcast-show" || kind == "podcast-episode" {
            Some(PlaybackBackend::ApplePodcasts)
        } else if kind.starts_with("bili-")
            || kind == bilibili_api::BILI_HIRES_KIND
            || kind.eq_ignore_ascii_case("hires")
        {
            Some(PlaybackBackend::Bilibili)
        } else if kind.starts_with("sp-") {
            Some(PlaybackBackend::Spotify)
        } else {
            None
        }
    }

    pub(in crate::app_ui) async fn fetch_container_detail_with_meta(
        sf: String,
        utok: Option<String>,
        kind: String,
        id: String,
        title_hint: String,
    ) -> Result<(ContainerDetailData, Option<DetailExtraMeta>), String> {
        if let Some(be) = Self::platform_detail_backend_for_kind(&kind) {
            let ctx = runtime_ctx::fetch_context_for(be);
            let det = backends::backend_for(be)
                .fetch_detail(kind, id, title_hint, ctx)
                .await?;
            let meta = DetailExtraMeta::from_platform_detail(&det);
            return Ok((platform_detail_to_container(det), Some(meta)));
        }
        let mut about = DetailAbout::default();
        let det =
            Self::fetch_am_container(sf, utok, kind, id, title_hint, false, &mut about).await?;
        let meta = (!about.is_empty()).then(|| DetailExtraMeta { about, ..Default::default() });
        Ok((det, meta))
    }

    pub async fn fetch_container_detail_api(
        sf: String,
        utok: Option<String>,
        kind: String,
        id: String,
        title_hint: String,
    ) -> Result<ContainerDetailData, String> {
        Self::fetch_container_detail_api_ex(sf, utok, kind, id, title_hint, false).await
    }

    /// Same as `fetch_container_detail_api`; `skip_editorial_video` skips the extra catalog
    /// `editorialVideo` probe for library containers (background sync never shows motion covers).
    pub async fn fetch_container_detail_api_ex(
        sf: String,
        utok: Option<String>,
        kind: String,
        id: String,
        title_hint: String,
        skip_editorial_video: bool,
    ) -> Result<ContainerDetailData, String> {
        let mut about = DetailAbout::default();
        Self::fetch_am_container(sf, utok, kind, id, title_hint, skip_editorial_video, &mut about)
            .await
    }

    /// Fills `about` along the way when the container is an Apple Music album.
    async fn fetch_am_container(
        sf: String,
        utok: Option<String>,
        kind: String,
        id: String,
        title_hint: String,
        skip_editorial_video: bool,
        about: &mut DetailAbout,
    ) -> Result<ContainerDetailData, String> {
                if let Some(be) = Self::platform_detail_backend_for_kind(&kind) {
                    let ctx = runtime_ctx::fetch_context_for(be);
                    let det = backends::backend_for(be)
                        .fetch_detail(kind, id, title_hint, ctx)
                        .await?;
                    return Ok(platform_detail_to_container(det));
                }
                if kind.starts_with("local-")
                    || kind.starts_with("subsonic-")
                    || kind.starts_with("webdav-")
                {
                    let sources = runtime_ctx::local_sources_snapshot();
                    let det = local_media::fetch_detail(&sources, &kind, &id).await?;
                    return Ok(local_detail_to_container(det));
                }
                if kind == "library-artists" || kind == "artists" || kind == "artist" {
                    let am_locale = i18n::am_api_locale();
                    if kind == "artists" || kind == "artist" {
                        return Self::fetch_catalog_artist_detail(
                            &sf,
                            &id,
                            id.clone(),
                            kind,
                            &title_hint,
                            utok,
                            am_locale,
                        )
                        .await;
                    }

                    // Library artist -> query `?include=catalog` first to extract the authoritative catalog artist ID
                    // and load the full multi-view catalog discography; keep search fallback only when unresolved.
                    let meta_p = format!("v1/me/library/artists/{id}?include=catalog&l={am_locale}");
                    let meta_json = am_api::fetch_am_api(meta_p, utok.clone(), None, Some(sf.clone()))
                        .await
                        .ok();
                    let resolved_name = meta_json
                        .as_ref()
                        .and_then(|j| {
                            j.pointer("/data/0/attributes/name")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                        })
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| title_hint.clone());
                    let mut catalog_artist_id = meta_json.as_ref().and_then(|j| {
                        j.pointer("/data/0/relationships/catalog/data/0/id")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                    });
                    if catalog_artist_id.is_none() && !resolved_name.trim().is_empty() {
                        if let Some((cid, _)) =
                            am_api::resolve_artist_by_name(resolved_name.trim(), &sf, utok.clone())
                                .await
                        {
                            if !cid.trim().is_empty() {
                                catalog_artist_id = Some(cid);
                            }
                        }
                    }
                    if let Some(cat_id) = catalog_artist_id {
                        if let Ok(mut detail) = Self::fetch_catalog_artist_detail(
                            &sf,
                            &cat_id,
                            id.clone(),
                            kind.clone(),
                            &resolved_name,
                            utok.clone(),
                            am_locale,
                        )
                        .await
                        {
                            if detail.artwork_url.is_none() {
                                let first_album_art = detail
                                    .related_albums
                                    .iter()
                                    .find_map(|a| a.artwork_url.clone())
                                    .or_else(|| detail.tracks.iter().find_map(|t| t.artwork_url.clone()));
                                if let Some(meta_item) =
                                    meta_json.as_ref().and_then(|j| j.pointer("/data/0"))
                                {
                                    detail.artwork_url = am_api::extract_artist_avatar_url(
                                        meta_item,
                                        first_album_art.as_deref(),
                                        600,
                                    );
                                }
                            }
                            return Ok(detail);
                        }
                    }

                    let enc: String =
                        url::form_urlencoded::byte_serialize(resolved_name.trim().as_bytes())
                            .collect();
                    let sp = format!(
                        "v1/catalog/{sf}/search?term={enc}&types=artists,albums,songs&extend=audioTraits&limit=25&l={am_locale}"
                    );
                    let json = am_api::fetch_am_api(sp, utok, None, Some(sf)).await?;
                    let art_node = json.pointer("/results/artists/data/0");
                    let tracks = json
                        .pointer("/results/songs/data")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| parse_track_from_am_json(t, None, None))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let related_albums =
                        parse_media_cards_array(json.pointer("/results/albums/data"), "albums");
                    let first_album_art = related_albums
                        .iter()
                        .find_map(|a| a.artwork_url.clone())
                        .or_else(|| tracks.iter().find_map(|t| t.artwork_url.clone()));
                    let artwork_url = art_node
                        .and_then(|n| {
                            am_api::extract_artist_avatar_url(n, first_album_art.as_deref(), 600)
                        })
                        .or_else(|| {
                            meta_json
                                .as_ref()
                                .and_then(|j| j.pointer("/data/0"))
                                .and_then(|n| {
                                    am_api::extract_artist_avatar_url(
                                        n,
                                        first_album_art.as_deref(),
                                        600,
                                    )
                                })
                        })
                        .or(first_album_art);
                    Ok(ContainerDetailData {
                        id,
                        kind,
                        title: resolved_name,
                        subtitle: "热门歌曲与专辑".to_string(),
                        description: String::new(),
                        artwork_url,
                        motion_video_url: None,
                        tracks,
                        related_albums,
                        release_sections: Vec::new(),
                    })
                } else if kind == "library-albums" || kind == "library-playlists" {
                    let sub = if kind == "library-albums" {
                        "albums"
                    } else {
                        "playlists"
                    };
                    let max_track_pages = if kind == "library-playlists" {
                        am_api::DEFAULT_PLAYLIST_MAX_PAGES
                    } else {
                        20
                    };
                    let meta_path = if skip_editorial_video {
                        format!("v1/me/library/{sub}/{id}?include=catalog&l=zh-Hans-CN")
                    } else {
                        format!(
                            "v1/me/library/{sub}/{id}?include=catalog&extend=editorialVideo&extend%5Balbums%5D=editorialVideo&extend%5Bplaylists%5D=editorialVideo&l=zh-Hans-CN"
                        )
                    };
                    let tracks_path = format!(
                        "v1/me/library/{sub}/{id}/tracks?include=catalog&extend=audioTraits&limit=100&l=zh-Hans-CN"
                    );
                    let sf_m = sf.clone();
                    let utok_m = utok.clone();
                    let id_m = id.clone();
                    let meta_and_motion_fut = async move {
                        let meta_json =
                            am_api::fetch_am_api(meta_path, utok_m.clone(), None, Some(sf_m.clone()))
                                .await
                                .ok();
                        let root = meta_json.as_ref().and_then(|j| j.pointer("/data/0"));
                        if sub == "playlists" {
                            if let Some(lmd) = root
                                .and_then(|r| r.pointer("/attributes/lastModifiedDate"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                note_playlist_last_modified(&id_m, lmd);
                            }
                        }
                        let cat_id = root.and_then(|r| {
                            r.pointer("/relationships/catalog/data/0/id")
                                .or_else(|| r.pointer("/attributes/playParams/globalId"))
                                .or_else(|| r.pointer("/attributes/playParams/catalogId"))
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                                .filter(|s| !s.is_empty())
                        });
                        let mut motion_video_url = root
                            .and_then(|r| r.pointer("/relationships/catalog/data/0/attributes"))
                            .and_then(am_api::extract_editorial_motion_video_from_attrs)
                            .or_else(|| {
                                root.and_then(|r| r.get("attributes"))
                                    .and_then(am_api::extract_editorial_motion_video_from_attrs)
                            });
                        if motion_video_url.is_none() && !skip_editorial_video {
                            if let Some(ref cid) = cat_id {
                                let cat_path = format!(
                                    "v1/catalog/{sf_m}/{sub}/{cid}?extend=editorialVideo&l=zh-Hans-CN"
                                );
                                if let Ok(cj) =
                                    am_api::fetch_am_api(cat_path, utok_m, None, Some(sf_m)).await
                                {
                                    if let Some(attrs) = cj.pointer("/data/0/attributes") {
                                        motion_video_url =
                                            am_api::extract_editorial_motion_video_from_attrs(attrs);
                                    }
                                }
                            }
                        }
                        (meta_json, motion_video_url, cat_id)
                    };
                    let tracks_fut = am_api::fetch_am_paginated_data(
                        &tracks_path,
                        utok.clone(),
                        Some(sf.clone()),
                        max_track_pages,
                        false,
                    );
                    let ((meta_json, motion_video_url, cat_id), tr_res) =
                        tokio::join!(meta_and_motion_fut, tracks_fut);

                    // Apple Music returns HTTP 404 on `/tracks` for empty library playlists and some
                    // subscribed catalog playlists whose tracks live under their catalog globalId!
                    let mut raw_track_items = match tr_res {
                        Ok(items) => items,
                        Err(err) => {
                            let is_404 = err.contains("404");
                            if let Some(ref cid) = cat_id {
                                let cat_tracks_path = format!(
                                    "v1/catalog/{sf}/{sub}/{cid}/tracks?extend=audioTraits&limit=100&l=zh-Hans-CN"
                                );
                                match am_api::fetch_am_paginated_data(
                                    &cat_tracks_path,
                                    utok.clone(),
                                    Some(sf.clone()),
                                    max_track_pages,
                                    false,
                                )
                                .await
                                {
                                    Ok(items) => items,
                                    Err(_) if is_404 && meta_json.is_some() => Vec::new(),
                                    Err(_) => return Err(err),
                                }
                            } else if is_404 && meta_json.is_some() {
                                Vec::new()
                            } else {
                                return Err(err);
                            }
                        }
                    };
                    if raw_track_items.is_empty()
                        || (sub == "playlists" && raw_track_items.len() == 100)
                    {
                        if let Some(ref cid) = cat_id {
                            let cat_tracks_path = format!(
                                "v1/catalog/{sf}/{sub}/{cid}/tracks?extend=audioTraits&limit=100&l=zh-Hans-CN"
                            );
                            if let Ok(cat_items) = am_api::fetch_am_paginated_data(
                                &cat_tracks_path,
                                utok.clone(),
                                Some(sf.clone()),
                                max_track_pages,
                                false,
                            )
                            .await
                            {
                                if cat_items.len() > raw_track_items.len() {
                                    raw_track_items = cat_items;
                                }
                            }
                        }
                    }

                    let root = meta_json.as_ref().and_then(|j| j.pointer("/data/0"));
                    let title = root
                        .and_then(|r| {
                            r.pointer("/attributes/name")
                                .or_else(|| r.pointer("/relationships/catalog/data/0/attributes/name"))
                        })
                        .and_then(Value::as_str)
                        .unwrap_or(&title_hint)
                        .to_string();
                    let subtitle = root
                        .and_then(|r| {
                            r.pointer("/attributes/artistName")
                                .or_else(|| r.pointer("/attributes/curatorName"))
                                .or_else(|| {
                                    r.pointer("/relationships/catalog/data/0/attributes/curatorName")
                                })
                                .or_else(|| {
                                    r.pointer("/relationships/catalog/data/0/attributes/artistName")
                                })
                        })
                        .and_then(Value::as_str)
                        .unwrap_or("资料库")
                        .to_string();
                    let description = root
                        .and_then(|r| {
                            r.pointer("/attributes/description/standard")
                                .or_else(|| {
                                    r.pointer("/relationships/catalog/data/0/attributes/description/standard")
                                })
                        })
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let artwork_url = root
                        .and_then(|r| {
                            r.pointer("/attributes/artwork/url")
                                .or_else(|| {
                                    r.pointer("/relationships/catalog/data/0/attributes/artwork/url")
                                })
                        })
                        .and_then(Value::as_str)
                        .map(|u| format_artwork_template(u, 600));

                    let is_album = kind == "library-albums";
                    if let Some(root) = root.filter(|_| is_album) {
                        *about = DetailAbout::from_am_album(root);
                    }
                    let fb_album = is_album.then_some(title.as_str());
                    let fb_art = if is_album { artwork_url.as_deref() } else { None };
                    let tracks: Vec<AgentTrackInput> = raw_track_items
                        .iter()
                        .filter_map(|t| {
                            let tr = parse_track_from_am_json(t, fb_album, fb_art)?;
                            Some(with_am_marks(tr, t, is_album))
                        })
                        .collect();

                    Ok(ContainerDetailData {
                        id,
                        kind,
                        title,
                        subtitle,
                        description,
                        artwork_url,
                        motion_video_url,
                        tracks,
                        related_albums: Vec::new(),
                        release_sections: Vec::new(),
                    })
                } else {
                    let path = format!(
                        "v1/catalog/{sf}/{kind}/{id}?include=tracks&extend=audioTraits,editorialVideo&l=zh-Hans-CN"
                    );
                    let json = am_api::fetch_am_api(path, utok.clone(), None, Some(sf.clone())).await?;
                    let root = json
                        .pointer("/data/0")
                        .ok_or_else(|| "未找到专辑或播放列表".to_string())?;
                    let title = root
                        .pointer("/attributes/name")
                        .and_then(Value::as_str)
                        .unwrap_or(&title_hint)
                        .to_string();
                    let subtitle = root
                        .pointer("/attributes/artistName")
                        .or_else(|| root.pointer("/attributes/curatorName"))
                        .and_then(Value::as_str)
                        .unwrap_or("Apple Music")
                        .to_string();
                    let description = root
                        .pointer("/attributes/editorialNotes/short")
                        .or_else(|| root.pointer("/attributes/editorialNotes/standard"))
                        .or_else(|| root.pointer("/attributes/description/short"))
                        .or_else(|| root.pointer("/attributes/description/standard"))
                        .and_then(Value::as_str)
                        .map(strip_html_tags)
                        .unwrap_or_default();
                    let artwork_url = root
                        .pointer("/attributes/artwork/url")
                        .and_then(Value::as_str)
                        .map(|u| format_artwork_template(u, 600));
                    let motion_video_url = root
                        .get("attributes")
                        .and_then(am_api::extract_editorial_motion_video_from_attrs);

                    let max_track_pages = if kind.contains("playlist") {
                        am_api::DEFAULT_PLAYLIST_MAX_PAGES
                    } else {
                        20
                    };
                    let all_track_items = am_api::fetch_catalog_container_remaining_tracks(
                        &sf,
                        &kind,
                        &id,
                        root,
                        utok,
                        max_track_pages,
                    )
                    .await;
                    let is_album = kind.contains("album");
                    if is_album {
                        *about = DetailAbout::from_am_album(root);
                    }
                    let fb_album = is_album.then_some(title.as_str());
                    let fb_art = if is_album { artwork_url.as_deref() } else { None };
                    let tracks: Vec<AgentTrackInput> = all_track_items
                        .iter()
                        .filter_map(|t| {
                            let tr = parse_track_from_am_json(t, fb_album, fb_art)?;
                            Some(with_am_marks(tr, t, is_album))
                        })
                        .collect();

                    Ok(ContainerDetailData {
                        id,
                        kind,
                        title,
                        subtitle,
                        description,
                        artwork_url,
                        motion_video_url,
                        tracks,
                        related_albums: Vec::new(),
                        release_sections: Vec::new(),
                    })
                }
    }

    /// Lists the output devices again unless that was done a moment ago.
    pub(in crate::app_ui) fn refresh_output_devices_if_stale(&self) {
        let fresh = !self.devices.is_empty()
            && self
                .last_devices_refreshed_at
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(4));
        if fresh || self.wake_hwnd == 0 {
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            if let Ok(Ok(devs)) = tokio::task::spawn_blocking(audio_viz::list_output_devices).await {
                let _ = tx.send(AsyncMsg::DevicesLoaded(devs));
                Self::post_ui_wake(hwnd);
            }
        });
    }

    pub fn refresh_devices_and_prefs(&self, connect_agent: bool) {
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let fetch_agent_prefs =
            self.settings.playback_backend != PlaybackBackend::AppleMusicWeb;
        self.rt.spawn(async move {
            if let Ok(Ok(devs)) = tokio::task::spawn_blocking(audio_viz::list_output_devices).await {
                let _ = tx.send(AsyncMsg::DevicesLoaded(devs));
            }
            if let Ok(st) = tokio::task::spawn_blocking(am_agent::get_agent_status).await {
                let _ = tx.send(AsyncMsg::AgentStatusUpdated(st));
            }
            if fetch_agent_prefs && (connect_agent || am_agent::is_agent_connected())
            {
                if let Ok(Ok(p)) = tokio::task::spawn_blocking(move || {
                    am_agent::get_audio_prefs(connect_agent)
                })
                .await
                {
                    let _ = tx.send(AsyncMsg::AudioPrefsLoaded(p));
                }
            }
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn refresh_drm_health_async(&self, show_banner: bool) {
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let report = tokio::task::spawn_blocking(drm_fix::check_apple_music_drm_health)
                .await
                .unwrap_or_default();
            let banner = if show_banner {
                Some((report.summary.clone(), !report.healthy))
            } else {
                None
            };
            let _ = tx.send(AsyncMsg::DrmDiagUpdated { report, banner });
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn refresh_amp_compat_async(&self, show_banner: bool) {
        if self.wake_hwnd == 0 {
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let report = tokio::task::spawn_blocking(|| {
                if am_agent::is_agent_connected() {
                    am_agent::get_compat_report()
                } else {
                    amp_compat::detect_and_resolve_offline()
                }
            })
            .await
            .unwrap_or_else(|_| amp_compat::detect_and_resolve_offline());
            let banner = if show_banner {
                Some(Self::format_amp_compat_verify_banner(&report))
            } else {
                None
            };
            let _ = tx.send(AsyncMsg::AmpCompatUpdated { report, banner });
            Self::post_ui_wake(hwnd);
        });
    }

    pub fn navigate_to(&mut self, next: PageRoute) {
        self.navigate_to_internal(next, true);
    }

    pub(in crate::app_ui) fn navigate_to_internal(&mut self, mut next: PageRoute, record_history: bool) {
        self.narrow_sidebar_overlay_open = false;
        self.show_sidebar_footer_popover = false;
        if next == PageRoute::LibDownloads {
            next = PageRoute::LocalMusic;
            self.local_music_subtab = LocalMusicSubTab::Downloads;
            self.local_more_menu_open = false;
            self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
            self.fetch_library_route(&PageRoute::LibDownloads);
            self.refresh_am_auto_add_pending_count_async();
        }
        if next == PageRoute::Settings && self.request_settings_window(None) {
            return;
        }
        if self.route == next {
            // Clicking sidebar `设置` while inside a Settings sub-page cleanly pops back to Settings Home.
            if record_history && !self.minimal_mode && next == PageRoute::Settings {
                if self.settings_nav.navigate_root(
                    &mut self.scroll_y,
                    &mut self.scroll_target_y,
                    &mut self.scroll_vel_y,
                    self.settings.reduce_motion,
                ) {
                    self.backdrop_fp.valid = false;
                }
                return;
            }
            // Clicking sidebar `专辑` again while already on Albums toggles Cover Flow.
            // (On Bilibili, `LibAlbums` displays the chronological `动态` feed, not albums.)
            if record_history
                && !self.minimal_mode
                && next == PageRoute::LibAlbums
                && self.settings.playback_backend != PlaybackBackend::Bilibili
            {
                self.albums_cover_flow = !self.albums_cover_flow;
                if self.albums_cover_flow {
                    let count = self.lib_cards.get("albums").map(|v| v.len()).unwrap_or(0);
                    let max_i = count.saturating_sub(1) as i32;
                    self.cover_flow_target = self.cover_flow_target.clamp(0, max_i);
                    self.cover_flow_index = self.cover_flow_target as f32;
                }
            }
            // Clicking / double-clicking sidebar `所有播放列表` while on All Playlists toggles Playlists Cover Flow.
            if record_history && !self.minimal_mode && next == PageRoute::LibPlaylists {
                self.playlists_cover_flow = !self.playlists_cover_flow;
                if self.playlists_cover_flow {
                    let count = self.playlist_cover_flow_count();
                    let max_i = count.saturating_sub(1) as i32;
                    self.playlists_cover_flow_target =
                        self.playlists_cover_flow_target.clamp(0, max_i);
                    self.playlists_cover_flow_index = self.playlists_cover_flow_target as f32;
                }
            }
            return;
        }
        let was_on_detail = matches!(self.route, PageRoute::ContainerDetail { .. });
        self.cache_current_detail_for_history();
        let keep_prefetch_key = match &next {
            PageRoute::ContainerDetail { kind, id, .. } => {
                Some(Self::detail_cache_key(self.settings.playback_backend, kind, id))
            }
            _ => None,
        };
        if keep_prefetch_key.as_deref()
            != self
                .hover_prefetch_in_flight
                .as_ref()
                .map(|(k, _)| k.as_str())
        {
            self.abort_hover_detail_prefetch();
        }
        if !matches!(&next, PageRoute::ContainerDetail { .. }) {
            self.abort_pending_detail_fetch();
            self.detail_req_seq = self.detail_req_seq.wrapping_add(1);
            self.cover_launch_anim = None;
            self.cover_return_anim = None;
            self.artist_release_tab = 0;
            self.detail_sort_mode = DetailSortMode::default();
            self.detail_desc_scroll_y = 0.0;
            self.detail_desc_scroll_target_y = 0.0;
            self.detail_desc_scroll_vel_y = 0.0;
            self.detail_desc_max_scroll_y = 0.0;
            if let Some(ref mut ab) = self.album_bg_expand {
                if !self.settings.reduce_motion && self.album_bg_expand_spring.value > 0.02 {
                    ab.is_closing = true;
                    // The card it came from is not on the next page.
                    ab.origin_from_card = false;
                    ab.underlay_palette = None;
                    ab.palette_transitioning = false;
                    self.album_bg_expand_spring.aim(0.0, pace::PANEL);
                } else {
                    self.album_bg_expand = None;
                    self.album_bg_expand_spring.snap(0.0);
                }
            }
        } else if let PageRoute::ContainerDetail { ref kind, ref id, .. } = next {
            self.artist_release_tab = 0;
            self.sync_detail_sort_for_container(kind, id);
            self.cover_return_anim = None;
            if self
                .cover_launch_anim
                .as_ref()
                .is_some_and(|a| &a.target_id != id)
            {
                self.cover_launch_anim = None;
            }
            if self
                .album_bg_expand
                .as_ref()
                .is_none_or(|a| &a.target_id != id || a.is_closing)
            {
                let sb_w = if self.settings.sidebar_collapsed
                    || self.last_win_w < Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH
                {
                    0.0
                } else {
                    Theme::SIDEBAR_WIDTH
                };
                let prev_pal = if was_on_detail {
                    self.album_bg_expand
                        .as_ref()
                        .filter(|a| !a.is_closing && a.palette_resolved)
                        .map(|a| a.palette)
                } else {
                    None
                };
                let art_hint = if self.pending_detail_id == *id {
                    self.pending_detail_artwork.clone()
                } else {
                    self.sidebar_playlists
                        .iter()
                        .find(|p| p.id == *id)
                        .and_then(|p| p.artwork_url.clone())
                };
                let default_pal = [
                    Color::rgb(44, 34, 54),
                    Color::rgb(64, 44, 78),
                    Color::rgb(30, 26, 40),
                    Color::rgb(82, 54, 96),
                ];
                let prev_derived = self
                    .album_bg_expand
                    .as_ref()
                    .filter(|a| !a.is_closing)
                    .map(|a| a.derived);
                let init_pal = prev_pal.unwrap_or(default_pal);
                let init_derived =
                    prev_derived.unwrap_or_else(|| DerivedAlbumBackdrop::from_palette(&init_pal));
                self.album_bg_expand = Some(AlbumBgExpandState {
                    target_id: id.clone(),
                    artwork_url: art_hint,
                    origin_rect: RectF::new(sb_w + 32.0, 62.0, 228.0, 228.0),
                    origin_radius: if is_artist_media_kind(kind) {
                        114.0
                    } else {
                        14.0
                    },
                    origin_from_card: false,
                    palette: init_pal,
                    derived: init_derived,
                    derived_palette_tag: init_pal,
                    palette_resolved: prev_pal.is_some(),
                    strength: prev_pal.and(self.album_bg_expand.as_ref()).map_or(0.0, |a| a.strength),
                    underlay_palette: None,
                    underlay_derived: None,
                    palette_transitioning: false,
                    is_closing: false,
                });
                // No cover flies here: the colour only fades, and between two such pages one turns
                // into the other.
                self.album_bg_expand_spring.snap(1.0);
            }
        }
        if next != PageRoute::LibAlbums {
            self.albums_cover_flow = false;
        }
        if next != PageRoute::LibPlaylists {
            self.playlists_cover_flow = false;
        }
        if next != PageRoute::Settings && self.settings_hwnd == 0 {
            self.settings_scroll_to_local_nas = false;
            if self.recording_global_hotkey.take().is_some() && self.wake_hwnd != 0 {
                Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
            }
            self.settings_nav.on_leave_settings();
        } else if record_history && next == PageRoute::Settings {
            self.settings_nav.reset_to_root_instant();
        }
        if next != PageRoute::LocalMusic {
            self.local_filter_focused = false;
            self.local_more_menu_open = false;
            self.local_batch.active = false;
            self.local_batch.selected_ids.clear();
            self.local_batch.playlist_menu_open = false;
            self.local_anim.batch_t = 0.0;
            self.local_anim.more_popover_t = 0.0;
            self.local_anim.playlist_popover_t = 0.0;
            self.local_anim.search_focus_t = 0.0;
            self.local_anim.search_w_init = false;
        }
        if self.is_aggressive_memory_trim_enabled() {
            self.pending_route_mem_trim = true;
        }
        // Covers that failed while the network was down get another chance on the next page.
        self.failed_art.retain(|key| key.contains("local-art://"));
        let new_art_epoch = self
            .art_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1);
        let keep_stem = self
            .pending_detail_artwork
            .as_deref()
            .filter(|u| !u.is_empty())
            .map(|u| am_api::artwork_canonical_stem_ref(u).to_string());
        // Drop stale off-route non-hero decodes immediately, while preserving clicked-card artwork
        // across route switches so non-AM album/playlist transitions never flash blank!
        self.pending_art_uploads.retain_mut(|(_, u, hero, ep, _)| {
            if *hero {
                true
            } else if keep_stem
                .as_deref()
                .is_some_and(|ks| am_api::artwork_canonical_stem_ref(u) == ks)
            {
                *ep = new_art_epoch;
                true
            } else {
                false
            }
        });
        self.pending_art_bytes.retain(|(u, hero, _)| {
            *hero
                || keep_stem
                    .as_deref()
                    .is_some_and(|ks| am_api::artwork_canonical_stem_ref(u) == ks)
        });
        self.last_visible_playing_row_rect = None;
        self.last_detail_hero_rect = None;
        let prev_scroll_y = self.scroll_y.max(0.0);
        let prev = std::mem::replace(&mut self.route, next.clone());
        if record_history {
            let prev_entry = NavHistoryEntry {
                route: prev,
                scroll_y: prev_scroll_y,
            };
            if let Some(last) = self.nav_history.last_mut() {
                if last.route == prev_entry.route {
                    last.scroll_y = prev_entry.scroll_y;
                } else {
                    self.nav_history.push(prev_entry);
                }
            } else {
                self.nav_history.push(prev_entry);
            }
            self.nav_forward.clear();
            while self.nav_history.len() > 24 {
                self.nav_history.remove(0);
            }
            self.scroll_y = 0.0;
            self.scroll_target_y = 0.0;
            self.scroll_vel_y = 0.0;
            self.shelves.forget(&next);
        }
        self.scroll_restore = None;
        self.begin_route_transition(1.0);
        self.page_scrollbar.reset_for_route(self.scroll_y);
        self.alpha_index.reset_for_route();
        self.detail_load_fx.reset();
        self.show_lyrics_overlay = false;
        if self.bili_video_stage.open {
            // Navigating to another route (such as clicking an UP主 profile from the video stage)
            // must immediately close the video overlay, halt high-res video decoding, and release
            // its GPU texture so the destination page renders at full frame rate!
            self.close_bili_video_stage_ex(false);
        }
        self.show_queue_popover = false;
        self.show_more_popover = false;
        self.show_output_device_popover = false;
        self.context_menu = None;
        if let Some(ap) = self.artist_picker_modal.take() {
            self.closing_artist_picker_modal = Some(ap);
        }
        self.sync_fullscreen_eligibility();
        if self.transfer_modal.as_ref().is_some_and(|m| !m.running) {
            self.closing_transfer_modal = self.transfer_modal.take();
        }
        if let PageRoute::ContainerDetail {
            ref id,
            ref title_hint,
            ..
        } = next
        {
            if self.pending_detail_id != *id {
                self.pending_detail_id = id.clone();
                self.pending_detail_title = title_hint.clone();
                self.pending_detail_artwork = self
                    .sidebar_playlists
                    .iter()
                    .find(|p| p.id == *id)
                    .and_then(|p| p.artwork_url.clone());
                self.pending_detail_motion_url = None;
            }
        }
        self.update_viz_subscription();

        let be = self.settings.playback_backend;
        let cache_on = self.settings.page_cache_enabled;
        match &next {
            PageRoute::Home | PageRoute::Browse => {
                let rkey = if next == PageRoute::Browse { "browse" } else { "home" };
                let has_data = if next == PageRoute::Browse {
                    !self.browse_shelves.is_empty() || !self.home_albums.is_empty()
                } else {
                    !self.home_shelves.is_empty() || !self.home_albums.is_empty()
                };
                let is_fresh = cache_on
                    && has_data
                    && self
                        .lib_route_fetched_at
                        .get(&Self::lib_route_cache_key(be, rkey))
                        .is_some_and(|t| t.elapsed().as_secs() < Self::SWR_FRESH_TTL_SECS);
                if !is_fresh
                    && (!has_data
                        || !cache_on
                        || self
                            .lib_route_fetched_at
                            .get(&Self::lib_route_cache_key(be, rkey))
                            .is_some_and(|t| t.elapsed().as_secs() >= Self::SWR_FRESH_TTL_SECS))
                {
                    self.fetch_home_charts();
                }
            }
            PageRoute::Radio => {
                let has_data = !self.radio_shelves.is_empty() || !self.radio_cards.is_empty();
                let is_fresh = cache_on
                    && has_data
                    && self
                        .lib_route_fetched_at
                        .get(&Self::lib_route_cache_key(be, "radio"))
                        .is_some_and(|t| t.elapsed().as_secs() < Self::SWR_FRESH_TTL_SECS);
                if !is_fresh {
                    self.fetch_radio_mixes();
                }
            }
            PageRoute::LibRecent
            | PageRoute::LibArtists
            | PageRoute::LibAlbums
            | PageRoute::LibSongs
            | PageRoute::LibForYou
            | PageRoute::LibPlaylists => {
                let rkey = Self::route_to_lib_key(&next).unwrap_or("");
                let has_data = if next == PageRoute::LibSongs {
                    !self.lib_songs.is_empty()
                } else if next == PageRoute::LibRecent
                    && matches!(
                        be,
                        PlaybackBackend::NetEase
                            | PlaybackBackend::QQMusic
                            | PlaybackBackend::KuGou
                            | PlaybackBackend::Bilibili
                            | PlaybackBackend::Spotify
                    )
                {
                    !self.recent_history_bundle.recent_tracks.is_empty()
                        || !self.recent_history_bundle.recent_containers.is_empty()
                        || !self.recent_history_bundle.top_week.is_empty()
                        || !self.recent_history_bundle.top_all_time.is_empty()
                } else {
                    self.lib_cards.get(rkey).is_some_and(|v| !v.is_empty())
                };
                let is_fresh = cache_on
                    && has_data
                    && self
                        .lib_route_fetched_at
                        .get(&Self::lib_route_cache_key(be, rkey))
                        .is_some_and(|t| t.elapsed().as_secs() < Self::SWR_FRESH_TTL_SECS);
                if !is_fresh {
                    // If cached data exists but is stale (>120s), keep displaying it immediately
                    // while revalidating silently in the background!
                    self.fetch_library_route(&next);
                }
                if next == PageRoute::LibSongs && be.is_apple_music() {
                    self.refresh_am_auto_add_pending_count_async();
                }
            }
            PageRoute::LibDownloads => {
                self.fetch_library_route(&next);
                self.refresh_am_auto_add_pending_count_async();
            }
            PageRoute::LocalMusic => {
                if self.local_songs.is_empty()
                    && !self.settings.local_sources.is_empty()
                    && !self.local_scanning
                {
                    self.scan_local_library(false);
                }
            }
            PageRoute::ContainerDetail {
                kind,
                id,
                title_hint,
            } => {
                self.fetch_container_detail(kind.clone(), id.clone(), title_hint.clone());
            }
            PageRoute::Settings => {
                self.refresh_devices_and_prefs(false);
                self.refresh_drm_health_async(false);
                self.refresh_amp_compat_async(false);
                if self.recent_playback_mismatches.is_empty() {
                    let existing = am_agent::recent_playback_mismatches();
                    if !existing.is_empty() {
                        self.recent_playback_mismatches = existing;
                    }
                }
            }
            PageRoute::Visualizer => {
                self.refresh_devices_and_prefs(false);
            }
            PageRoute::BiliDynamic => {
                if self.bili_social.dyn_items.is_empty() && !self.bili_social.dyn_loading {
                    self.fetch_bili_dynamic_page(false);
                }
            }
            PageRoute::BiliMessages => {
                if self.bili_social.msg_items.is_empty() && !self.bili_social.msg_loading {
                    self.fetch_bili_messages(self.bili_social.msg_tab);
                }
                self.fetch_bili_message_unread();
            }
            PageRoute::BiliFavorites => {
                if self.bili_social.fav_folders.is_empty() && !self.bili_social.fav_loading {
                    self.fetch_bili_favorites_overview();
                } else if !self.bili_social.fav_selected_id.is_empty()
                    && self.bili_social.fav_tracks.is_empty()
                    && !self.bili_social.fav_loading
                {
                    let fid = self.bili_social.fav_selected_id.clone();
                    self.fetch_bili_favorite_tracks(fid);
                }
            }
            PageRoute::Search => {}
        }
    }

    /// Triggers a fresh detail fetch for `route` without pushing to `nav_history`.
    /// Used when Back navigation lands on a detail route whose snapshot missed both
    /// `detail_history_cache` and `detail_mem_cache`.
    pub(in crate::app_ui) fn reload_detail_for_route(&mut self, route: &PageRoute) {
        if let PageRoute::ContainerDetail {
            kind,
            id,
            title_hint,
        } = route
        {
            self.pending_detail_id = id.clone();
            self.pending_detail_title = title_hint.clone();
            self.pending_detail_artwork = self
                .sidebar_playlists
                .iter()
                .find(|p| p.id == *id)
                .and_then(|p| p.artwork_url.clone());
            self.pending_detail_motion_url = None;
            self.detail_data = None;
            self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
            self.fetch_container_detail(kind.clone(), id.clone(), title_hint.clone());
        }
    }

    /// Unified back-navigation entry point for mouse `XBUTTON1` (`WM_XBUTTONUP`) and `Alt+Left`.
    /// Priority order:
    /// 1. Any blocking modal open -> `false` (never navigate underneath a modal)
    /// 2. Lyrics overlay open -> close lyrics overlay and return `true`
    /// 3. Minimal Mode active -> execute `MinimalNavigateBack` if `minimal_nav_stack.len() > 1`, else `false`
    /// 4. Main window -> execute `UiAction::NavigateBack` if `!nav_history.is_empty()`, else `false`
    pub fn trigger_back_navigation(&mut self) -> bool {
        if self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.transfer_modal.is_some()
            || self.listen_together.modal_open
        {
            return false;
        }
        // Whatever covers the page closes first, just as it does for Esc.
        if self.local_folder_modal.is_some()
            || self.comments_modal.open
            || (self.show_settings_overlay && !self.settings_window_view)
            || self.bili_video_stage.open
            || (!self.show_lyrics_overlay
                && (self.context_menu.is_some()
                    || self.narrow_sidebar_overlay_open
                    || self.local_more_menu_open
                    || self.local_batch.playlist_menu_open
                    || self.show_sidebar_footer_popover
                    || self.show_output_device_popover
                    || self.show_queue_popover
                    || self.show_more_popover
                    || self.narrow_sidebar_overlay_open))
        {
            return self.handle_escape_key();
        }
        if self.show_lyrics_overlay {
            self.show_lyrics_overlay = false;
            self.show_queue_popover = false;
            self.show_more_popover = false;
            self.show_output_device_popover = false;
            self.context_menu = None;
            self.sync_fullscreen_eligibility();
            self.update_viz_subscription();
            return true;
        }
        if self.minimal_mode {
            if self.minimal_nav_stack.len() > 1 {
                self.execute_action(UiAction::MinimalNavigateBack);
                return true;
            }
            return false;
        }
        if self.route == PageRoute::Settings && self.settings_nav.active_detail.is_some() {
            self.execute_action(UiAction::CloseSettingsDetail);
            return true;
        }
        if self.route == PageRoute::Settings && self.settings_nav.active_subpage.is_some() {
            self.execute_action(UiAction::SettingsNavigateRoot);
            return true;
        }
        if !self.nav_history.is_empty() {
            self.execute_action(UiAction::NavigateBack);
            return true;
        }
        false
    }

    /// Returns to the page that Back last left, as `Alt+Right` and the side button do in Apple Music.
    pub fn trigger_forward_navigation(&mut self) -> bool {
        if self.minimal_mode
            || self.show_lyrics_overlay
            || self.show_settings_overlay
            || self.bili_video_stage.open
            || self.has_blocking_modal()
        {
            return false;
        }
        let Some(entry) = self.nav_forward.pop().filter(|e| e.route != self.route) else {
            return false;
        };
        let further = std::mem::take(&mut self.nav_forward);
        self.navigate_to(entry.route);
        self.nav_forward = further;
        self.scroll_restore = ScrollRestore::to(entry.scroll_y);
        self.scroll_y = entry.scroll_y;
        self.scroll_target_y = entry.scroll_y;
        true
    }
}

/// Maximum concurrent detail requests during Apple Music background playlist sync.
pub(in crate::app_ui) const PLAYLIST_SYNC_CONCURRENCY: usize = 4;

/// Backend of the currently running background playlist sync (if any).
static ACTIVE_PLAYLIST_SYNC_BACKEND: once_cell::sync::Lazy<std::sync::Mutex<Option<PlaybackBackend>>> =
    once_cell::sync::Lazy::new(|| std::sync::Mutex::new(None));

/// True while `dispatch_background_playlist_sync` is fetching `v1/me/library/playlists` (and the
/// details after it) for `backend`.
pub(in crate::app_ui) fn playlist_sync_running_for(backend: PlaybackBackend) -> bool {
    *ACTIVE_PLAYLIST_SYNC_BACKEND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        == Some(backend)
}

/// One playlist the background sync decided to (re)fetch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app_ui) struct PlaylistSyncTarget {
    pub kind: String,
    pub id: String,
    pub title_hint: String,
    /// Remote `attributes.lastModifiedDate` from `v1/me/library/playlists`, when known.
    pub remote_lmd: Option<String>,
}

/// Extracts `id -> attributes.lastModifiedDate` from raw `v1/me/library/playlists` items.
pub(in crate::app_ui) fn extract_playlist_last_modified_map(items: &[Value]) -> HashMap<String, String> {
    let mut out = HashMap::with_capacity(items.len());
    for it in items {
        let Some(id) = it.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(ts) = it
            .pointer("/attributes/lastModifiedDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.insert(id.to_string(), ts.to_string());
        }
    }
    out
}

/// Incremental diff: keeps only playlists whose remote `lastModifiedDate` is unknown, differs from
/// the cached value, or whose cached copy has no tracks. Unchanged playlists produce 0 requests.
pub(in crate::app_ui) fn select_playlists_needing_sync(
    targets: Vec<(String, String, String)>,
    remote_lmd: &HashMap<String, String>,
    cached: &HashMap<String, (Option<String>, bool)>,
) -> Vec<PlaylistSyncTarget> {
    targets
        .into_iter()
        .filter_map(|(kind, id, title_hint)| {
            let remote = remote_lmd.get(&id).cloned();
            let unchanged = match (remote.as_deref(), cached.get(&id)) {
                (Some(r), Some((Some(c), true))) => r == c,
                _ => false,
            };
            if unchanged {
                None
            } else {
                Some(PlaylistSyncTarget {
                    kind,
                    id,
                    title_hint,
                    remote_lmd: remote,
                })
            }
        })
        .collect()
}

#[cfg(test)]
mod playlist_sync_diff_tests {
    use super::*;

    fn t(id: &str) -> (String, String, String) {
        ("library-playlists".to_string(), id.to_string(), format!("T {id}"))
    }

    #[test]
    fn extract_lmd_map_reads_attributes() {
        let items = vec![
            serde_json::json!({"id": "p.A", "attributes": {"name": "A", "lastModifiedDate": "2026-01-01T00:00:00Z"}}),
            serde_json::json!({"id": "p.B", "attributes": {"name": "B"}}),
            serde_json::json!({"attributes": {"lastModifiedDate": "x"}}),
        ];
        let m = extract_playlist_last_modified_map(&items);
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("p.A").map(String::as_str), Some("2026-01-01T00:00:00Z"));
    }

    #[test]
    fn unchanged_playlists_yield_zero_fetches() {
        let remote: HashMap<String, String> = [
            ("p.A".to_string(), "ts1".to_string()),
            ("p.B".to_string(), "ts2".to_string()),
        ]
        .into_iter()
        .collect();
        let cached: HashMap<String, (Option<String>, bool)> = [
            ("p.A".to_string(), (Some("ts1".to_string()), true)),
            ("p.B".to_string(), (Some("ts2".to_string()), true)),
        ]
        .into_iter()
        .collect();
        let out = select_playlists_needing_sync(vec![t("p.A"), t("p.B")], &remote, &cached);
        assert!(out.is_empty(), "no playlist changed -> 0 detail requests");
    }

    #[test]
    fn selects_only_modified_uncached_or_trackless() {
        let remote: HashMap<String, String> = [
            ("p.Same".to_string(), "ts1".to_string()),
            ("p.Changed".to_string(), "ts-new".to_string()),
            ("p.New".to_string(), "ts3".to_string()),
            ("p.Empty".to_string(), "ts4".to_string()),
            ("p.Legacy".to_string(), "ts5".to_string()),
        ]
        .into_iter()
        .collect();
        let cached: HashMap<String, (Option<String>, bool)> = [
            ("p.Same".to_string(), (Some("ts1".to_string()), true)),
            ("p.Changed".to_string(), (Some("ts-old".to_string()), true)),
            ("p.Empty".to_string(), (Some("ts4".to_string()), false)),
            ("p.Legacy".to_string(), (None, true)),
            ("p.NoRemote".to_string(), (Some("ts9".to_string()), true)),
        ]
        .into_iter()
        .collect();
        let out = select_playlists_needing_sync(
            vec![
                t("p.Same"),
                t("p.Changed"),
                t("p.New"),
                t("p.Empty"),
                t("p.Legacy"),
                t("p.NoRemote"),
            ],
            &remote,
            &cached,
        );
        let ids: Vec<&str> = out.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["p.Changed", "p.New", "p.Empty", "p.Legacy", "p.NoRemote"]);
        assert_eq!(out[0].remote_lmd.as_deref(), Some("ts-new"));
        assert_eq!(out[4].remote_lmd, None);
    }

    #[test]
    fn navigate_to_preserves_matching_hover_prefetch_and_aborts_mismatch() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("nav-prefetch-reuse");
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
        let target_key =
            AppUi::detail_cache_key(PlaybackBackend::AppleMusicNative, "artists", "42");
        let task = ui
            .rt
            .spawn(async { tokio::time::sleep(std::time::Duration::from_secs(30)).await });
        let abort = task.abort_handle();
        ui.hover_prefetch_in_flight = Some((target_key.clone(), abort.clone()));

        ui.navigate_to(PageRoute::ContainerDetail {
            kind: "artists".to_string(),
            id: "42".to_string(),
            title_hint: "Artist 42".to_string(),
        });
        assert!(!abort.is_finished(), "matching hover prefetch must stay alive");
        assert_eq!(
            ui.hover_prefetch_in_flight.as_ref().map(|(k, _)| k.as_str()),
            Some(target_key.as_str())
        );

        ui.navigate_to(PageRoute::ContainerDetail {
            kind: "artists".to_string(),
            id: "99".to_string(),
            title_hint: "Artist 99".to_string(),
        });
        assert!(ui.hover_prefetch_in_flight.is_none(), "mismatched hover prefetch must be aborted");
    }
}
