use super::*;

// ============================================================================
// Rich 1-RTT Batched Home / Browse / Popular Artists / Radio
// ============================================================================

pub(super) fn parse_hot_singers_array(arr: &[Value], limit: usize) -> Vec<QQCard> {
    let mut out = Vec::with_capacity(arr.len().min(limit));
    for item in arr.iter().take(limit) {
        let Some(mid) = item
            .get("singer_mid")
            .or_else(|| item.get("singerMid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            item.get("singer_name")
                .or_else(|| item.get("singerName"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let other = item
            .get("other_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&title))
            .unwrap_or("QQ 音乐人气艺人")
            .to_string();
        let art = qq_artist_avatar(
            mid,
            item.get("singer_pic")
                .or_else(|| item.get("singerPic"))
                .and_then(Value::as_str),
        );
        out.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: other,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            ..Default::default()
        });
    }
    out
}

/// Fetches popular QQ Music artists (`music.musichallSinger.SingerList.GetSingerListIndex`).
/// `area`: `-100` all, `200` Mainland, `2` HK/TW, `5` Western, `4` Japan, `3` Korea.
pub async fn fetch_popular_artists(
    cookie: Option<&str>,
    area: i32,
    limit: usize,
) -> Result<Vec<QQCard>, String> {
    let payload = json!({
        "singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": area,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let arr = json
        .pointer("/singers/data/singerlist")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    Ok(parse_hot_singers_array(arr, limit.clamp(1, 80)))
}

pub(super) fn track_to_platform_card(tr: &AgentTrackInput, badge: &str) -> PlatformCard {
    PlatformCard {
        id: tr.id.clone(),
        kind: "qq-song".to_string(),
        title: tr.name.clone(),
        subtitle: tr.artist_name.clone(),
        description: tr.album_name.clone(),
        artwork_url: tr.artwork_url.clone(),
        badge: (!badge.is_empty()).then(|| badge.to_string()),
        track_input: Some(tr.clone()),
        play_count: None,
        item_count: None,
        motion_video_url: None,
        motion_tall_video_url: None,
    }
}

pub async fn fetch_home_and_browse(cookie: Option<&str>) -> Result<QQHomeBundle, String> {
    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let caller = if !auth.uin.is_empty() {
        auth.uin.clone()
    } else {
        "0".to_string()
    };

    let mut payload = json!({
        "rec_square": {
            "module": "music.playlist.PlaylistSquare",
            "method": "GetRecommendFeed",
            "param": {"From": 0, "Size": 16}
        },
        "ai_pl": {
            "module": "music.playlist.AiPlCategory",
            "method": "get_ai_category_content",
            "param": {
                "caller": caller,
                "category_id": 9527,
                "size": 12,
                "page": 0,
                "use_page": 1
            }
        },
        "hot_pl": {
            "module": "playlist.HotRecommendServer",
            "method": "get_new_hot_recommend",
            "param": {"cmd": 0, "page": 0, "size": 16}
        },
        "new_songs": {
            "module": "newsong.NewSongServer",
            "method": "get_new_song_info",
            "param": {"type": 5}
        },
        "toplist_all": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetAll",
            "param": {}
        },
        "hot_songs": {
            "module": "musicToplist.ToplistInfoServer",
            "method": "GetDetail",
            "param": {"topId": 26, "offset": 0, "num": 20}
        },
        "new_albums": {
            "module": "newalbum.NewAlbumServer",
            "method": "get_new_album_info",
            "param": {"area": 1, "sin": 0, "num": 16}
        },
        "hot_singers": {
            "module": "music.musichallSinger.SingerList",
            "method": "GetSingerListIndex",
            "param": {
                "area": -100,
                "sex": -100,
                "genre": -100,
                "index": -100,
                "sin": 0,
                "cur_page": 1
            }
        }
    });

    if auth.has_auth() {
        if let Some(obj) = payload.as_object_mut() {
            let mut daily_param = json!({
                "disstid": 0,
                "dirid": 202,
                "tag": true,
                "song_begin": 0,
                "song_num": 30,
                "userinfo": true,
                "orderlist": true
            });
            if !auth.encrypt_uin.is_empty() {
                daily_param["enc_host_uin"] = Value::String(auth.encrypt_uin.clone());
            }
            obj.insert(
                "daily_30".to_string(),
                json!({
                    "module": "music.srfDissInfo.DissInfo",
                    "method": "CgiGetDiss",
                    "param": daily_param
                }),
            );
            obj.insert(
                "guess_radar".to_string(),
                json!({
                    "module": "music.radioProxy.MbTrackRadioSvr",
                    "method": "get_radio_track",
                    "param": {"id": 99, "num": 5, "from": 0, "scene": 0, "song_ids": []}
                }),
            );
            obj.insert(
                "recent_play".to_string(),
                json!({
                    "module": "music.musicasset.PlayRecentlyRead",
                    "method": "GetPlayRecentlyInfo",
                    "param": {}
                }),
            );
        }
    }

    let json = qq_musicu(payload, cookie).await?;
    let mut home_sections = Vec::new();
    let mut browse_sections = Vec::new();
    let mut playlists = Vec::new();
    let mut albums = Vec::new();
    let mut songs = Vec::new();

    // Parse personalized preview blocks (only populated when logged in)
    let daily_tracks: Vec<AgentTrackInput> = json
        .pointer("/daily_30/data/songlist")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let daily_cover = daily_tracks
        .first()
        .and_then(|t| t.artwork_url.clone())
        .or_else(|| {
            json.pointer("/daily_30/data/dirinfo/picurl")
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty())
        });

    let radar_tracks: Vec<AgentTrackInput> = json
        .pointer("/guess_radar/data/tracks")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    let radar_cover = radar_tracks.first().and_then(|t| t.artwork_url.clone());

    let recent_tracks = parse_qq_recent_plays_response(&json, 20);

    // 1. Recommended Playlists (`rec_square`)
    let mut rec_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/rec_square/data/List")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(16) {
            let Some(basic) = entry.pointer("/Playlist/basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let nick = basic
                .pointer("/creator/nick")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("QQ 音乐达人");
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match play_cnt {
                Some(cnt) => format!("{nick} · {}次播放", format_compact_count(cnt)),
                None => format!("by {nick}"),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("精选歌单".to_string()),
                play_count: play_cnt,
                item_count: basic
                    .get("song_cnt")
                    .and_then(json_u64)
                    .and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            playlists.push(card.clone());
            rec_cards.push(card.into_platform_card());
        }
    }

    // 2. AI Personalized Playlists (`ai_pl`, category_id=9527)
    let mut ai_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/ai_pl/data/content/v_item")
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(12) {
            let Some(basic) = entry.get("basic") else {
                continue;
            };
            let Some(id) = basic.get("tid").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                basic.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let play_cnt = basic.get("play_cnt").and_then(json_u64).filter(|&n| n > 0);
            let song_cnt = basic.get("song_cnt").and_then(json_u64).filter(|&n| n > 0);
            let sub = match (play_cnt, song_cnt) {
                (Some(p), Some(s)) => format!("AI 精选 · {}次播放 · {s} 首", format_compact_count(p)),
                (Some(p), None) => format!("AI 精选 · {}次播放", format_compact_count(p)),
                (None, Some(s)) => format!("AI 精选 · {s} 首"),
                (None, None) => "AI 智能推荐歌单".to_string(),
            };
            let art = upgrade_https(
                basic
                    .pointer("/cover/default_url")
                    .or_else(|| basic.pointer("/cover/big_url"))
                    .or_else(|| basic.pointer("/cover/medium_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let card = QQCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: strip_html_em_tags(
                    basic.get("desc").and_then(Value::as_str).unwrap_or_default(),
                ),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("AI 歌单".to_string()),
                play_count: play_cnt,
                item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
                ..Default::default()
            };
            if playlists.len() < 24 {
                playlists.push(card.clone());
            }
            ai_cards.push(card.into_platform_card());
        }
    }

    // 3. New Songs Express (`newsong.NewSongServer.get_new_song_info`, type=5)
    let mut new_song_tracks = Vec::new();
    let mut new_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_songs/data/songlist")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                new_song_cards.push(track_to_platform_card(&tr, "新歌"));
                new_song_tracks.push(tr);
            }
        }
    }

    // 4. Hot Songs (`topId=26`)
    let mut hot_song_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_songs/data/songInfoList")
        .and_then(Value::as_array)
    {
        for v in arr.iter().take(20) {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                hot_song_cards.push(track_to_platform_card(&tr, "热歌"));
                songs.push(tr);
            }
        }
    }

    // 5. Toplists across ALL groups (`toplist_all`)
    let mut featured_charts = Vec::new();
    let mut all_charts = Vec::new();
    let mut seen_top_ids: HashSet<i64> = HashSet::new();
    if let Some(groups) = json
        .pointer("/toplist_all/data/group")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().enumerate() {
            let group_name = g
                .get("groupName")
                .and_then(Value::as_str)
                .unwrap_or("巅峰榜");
            let Some(list) = g.get("toplist").and_then(Value::as_array) else {
                continue;
            };
            for item in list {
                let Some(tid) = item.get("topId").and_then(Value::as_i64) else {
                    continue;
                };
                if !seen_top_ids.insert(tid) {
                    continue;
                }
                let title = strip_html_em_tags(
                    item.get("title").and_then(Value::as_str).unwrap_or_default(),
                );
                if title.is_empty() {
                    continue;
                }
                let tips = item
                    .get("updateTips")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        item.get("period")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or(group_name);
                let listen_num = item.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
                let sub = match listen_num {
                    Some(cnt) => format!("{tips} · {}次播放", format_compact_count(cnt)),
                    None => tips.to_string(),
                };
                let art = upgrade_https(
                    item.get("frontPicUrl")
                        .or_else(|| item.get("headPicUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                let card = PlatformCard {
                    id: tid.to_string(),
                    kind: "qq-toplist".to_string(),
                    title,
                    subtitle: sub,
                    description: strip_html_em_tags(
                        item.get("intro").and_then(Value::as_str).unwrap_or_default(),
                    ),
                    artwork_url: (!art.is_empty()).then_some(art),
                    badge: Some(group_name.to_string()),
                    track_input: None,
                    play_count: listen_num,
                    item_count: item
                        .get("totalNum")
                        .and_then(json_u64)
                        .and_then(|n| u32::try_from(n).ok()),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                };
                if gi == 0 || featured_charts.len() < 16 {
                    featured_charts.push(card.clone());
                }
                all_charts.push(card);
            }
        }
    }

    // 6. New Albums (`new_albums`)
    let mut new_alb_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/new_albums/data/albums")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(mid) = item
                .get("mid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("name").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let artist = item
                .get("singers")
                .and_then(Value::as_array)
                .map(|s| {
                    s.iter()
                        .filter_map(|x| x.get("name").and_then(Value::as_str))
                        .map(strip_html_em_tags)
                        .filter(|nm| !nm.is_empty())
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .unwrap_or_default();
            let art = qq_album_cover(mid);
            let card = QQCard {
                id: mid.to_string(),
                kind: "qq-album".to_string(),
                title,
                subtitle: artist,
                description: String::new(),
                artwork_url: art,
                badge: Some("新碟".to_string()),
                ..Default::default()
            };
            albums.push(card.clone());
            new_alb_cards.push(card.into_platform_card());
        }
    }

    // 7. Hot Community Playlists (`hot_pl`)
    let mut hot_pl_cards = Vec::new();
    if let Some(arr) = json
        .pointer("/hot_pl/data/grids")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(16) {
            let Some(id) = item.get("id").and_then(json_string_id) else {
                continue;
            };
            let title = strip_html_em_tags(
                item.get("title").and_then(Value::as_str).unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let sub = item
                .pointer("/creator/nick")
                .or_else(|| item.get("rcmdcontent"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("热门推荐")
                .to_string();
            let art = upgrade_https(
                item.get("cover")
                    .or_else(|| item.get("picurl"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            hot_pl_cards.push(PlatformCard {
                id,
                kind: "qq-playlist".to_string(),
                title,
                subtitle: sub,
                description: String::new(),
                artwork_url: (!art.is_empty()).then_some(art),
                badge: Some("广场".to_string()),
                track_input: None,
                play_count: item.get("listeners").and_then(json_u64),
                item_count: None,
                motion_video_url: None,
                motion_tall_video_url: None,
            });
        }
    }

    // 8. Popular Artists (`hot_singers`)
    let artists = json
        .pointer("/hot_singers/data/singerlist")
        .and_then(Value::as_array)
        .map(|arr| parse_hot_singers_array(arr, 18))
        .unwrap_or_default();
    let artist_cards: Vec<PlatformCard> = artists
        .iter()
        .cloned()
        .map(QQCard::into_platform_card)
        .collect();

    // ---- Assemble Unified Home Sections ----
    // Quick Actions: Daily 30 / Guess You Like Radar / Liked or Hot Chart / Recent or New Songs
    let fallback_art_1 = songs.first().and_then(|t| t.artwork_url.clone());
    let fallback_art_2 = new_song_tracks.first().and_then(|t| t.artwork_url.clone());
    let quick_items = vec![
        PlatformCard {
            id: "202".to_string(),
            kind: "qq-daily".to_string(),
            title: "每日 30 首".to_string(),
            subtitle: if !daily_tracks.is_empty() {
                format!("今日已定制 {} 首", daily_tracks.len())
            } else if auth.has_auth() {
                "每日按口味为你定制".to_string()
            } else {
                "登录后解锁每日 30 首".to_string()
            },
            description: String::new(),
            artwork_url: daily_cover.or_else(|| fallback_art_1.clone()),
            badge: Some("日推".to_string()),
            ..Default::default()
        },
        PlatformCard {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: "猜你喜欢 · 无限电台".to_string(),
            subtitle: if let Some(first) = radar_tracks.first() {
                format!("{} · {}", first.name, first.artist_name)
            } else {
                "按你的口味持续发现好歌".to_string()
            },
            description: String::new(),
            artwork_url: radar_cover.or_else(|| fallback_art_2.clone()),
            badge: Some("雷达".to_string()),
            ..Default::default()
        },
        if auth.has_auth() {
            PlatformCard {
                id: "201".to_string(),
                kind: "qq-liked".to_string(),
                title: "我喜欢".to_string(),
                subtitle: "红心喜爱曲库".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("曲库".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "26".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰热歌榜".to_string(),
                subtitle: "全站热度实时更新".to_string(),
                description: String::new(),
                artwork_url: fallback_art_1.clone(),
                badge: Some("热歌".to_string()),
                ..Default::default()
            }
        },
        if auth.has_auth() {
            PlatformCard {
                id: "recent".to_string(),
                kind: "qq-recent".to_string(),
                title: "最近播放".to_string(),
                subtitle: if !recent_tracks.is_empty() {
                    format!("云端最近 {} 首", recent_tracks.len())
                } else {
                    "查看云端与本机听歌记录".to_string()
                },
                description: String::new(),
                artwork_url: recent_tracks
                    .first()
                    .and_then(|e| e.track.artwork_url.clone())
                    .or_else(|| fallback_art_2.clone()),
                badge: Some("历史".to_string()),
                ..Default::default()
            }
        } else {
            PlatformCard {
                id: "27".to_string(),
                kind: "qq-toplist".to_string(),
                title: "巅峰新歌榜".to_string(),
                subtitle: "每日速递最新发行".to_string(),
                description: String::new(),
                artwork_url: fallback_art_2.clone(),
                badge: Some("新歌".to_string()),
                ..Default::default()
            }
        },
    ];
    home_sections.push(HomeSection {
        id: "qq-quick-start".to_string(),
        title: "快速开始".to_string(),
        subtitle: "每日 30 首 · 猜你喜欢 · 个人曲库".to_string(),
        layout: HomeSectionLayout::QuickActionGrid,
        items: quick_items,
        tracks: Vec::new(),
        more: ShelfMoreTarget::OpenRoute(LibraryTabKind::ForYou),
    });

    if !recent_tracks.is_empty() {
        let rec_tr: Vec<AgentTrackInput> = recent_tracks
            .iter()
            .take(12)
            .map(|e| e.track.clone())
            .collect();
        let rec_items: Vec<PlatformCard> = rec_tr
            .iter()
            .map(|t| track_to_platform_card(t, "最近"))
            .collect();
        home_sections.push(HomeSection {
            id: "qq-recent-plays".to_string(),
            title: "最近听过".to_string(),
            subtitle: "来自 QQ 音乐云端播放记录".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: rec_items,
            tracks: rec_tr,
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::RecentHistory),
        });
    }

    if !rec_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-rec-playlists".to_string(),
            title: "QQ 音乐 · 为你推荐歌单".to_string(),
            subtitle: "广场高赞精选歌单".to_string(),
            layout: HomeSectionLayout::HomeTopPicks,
            items: rec_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !ai_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-ai-playlists".to_string(),
            title: "AI 歌单".to_string(),
            subtitle: "顺着你的口味智能精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !new_song_tracks.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐最新发行单曲".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards.clone(),
            tracks: new_song_tracks.clone(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !featured_charts.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-toplists".to_string(),
            title: "QQ 音乐巅峰榜".to_string(),
            subtitle: "飙升榜 · 热歌榜 · 新歌榜 · 流行指数 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: featured_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !songs.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-hot-songs".to_string(),
            title: "热歌榜精选单曲".to_string(),
            subtitle: "点击直接解码播放整份榜单".to_string(),
            layout: HomeSectionLayout::RankedTracks,
            items: hot_song_cards,
            tracks: songs.clone(),
            more: ShelfMoreTarget::OpenContainer {
                kind: "qq-toplist".to_string(),
                id: "26".to_string(),
                title: "热歌榜".to_string(),
            },
        });
    }

    if !new_alb_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: new_alb_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }

    if !artist_cards.is_empty() {
        home_sections.push(HomeSection {
            id: "qq-popular-artists".to_string(),
            title: "热门歌手".to_string(),
            subtitle: "华语与全球人气艺人".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards.clone(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // ---- Assemble Unified Browse Sections ----
    if !new_alb_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-albums".to_string(),
            title: "新碟首发".to_string(),
            subtitle: "QQ 音乐最新发行专辑".to_string(),
            layout: HomeSectionLayout::NewFeatureHero,
            items: new_alb_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !ai_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-ai-playlists".to_string(),
            title: "AI 精选歌单".to_string(),
            subtitle: "官方算法与情绪场景歌单".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: ai_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !hot_pl_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-hot-playlists".to_string(),
            title: "热门分类歌单".to_string(),
            subtitle: "官方编辑与达人精选".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: hot_pl_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !new_song_tracks.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-new-songs".to_string(),
            title: "新歌速递".to_string(),
            subtitle: "QQ 音乐实时新歌发行".to_string(),
            layout: HomeSectionLayout::TrackGrid,
            items: new_song_cards,
            tracks: new_song_tracks,
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !all_charts.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-all-toplists".to_string(),
            title: "全站排行榜单".to_string(),
            subtitle: "巅峰榜 · 地区榜 · 特色榜 · 全球榜".to_string(),
            layout: HomeSectionLayout::SquareShelf,
            items: all_charts,
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        });
    }
    if !artist_cards.is_empty() {
        browse_sections.push(HomeSection {
            id: "qq-browse-artists".to_string(),
            title: "华语与全球热门歌手".to_string(),
            subtitle: "点击查看歌手热门作品与专辑分类".to_string(),
            layout: HomeSectionLayout::CircularArtists,
            items: artist_cards,
            tracks: Vec::new(),
            more: ShelfMoreTarget::OpenRoute(LibraryTabKind::Artists),
        });
    }

    // Populate backwards-compatible EditorialShelf projections from HomeSection
    let home_shelves: Vec<EditorialShelf> = home_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();
    let browse_shelves: Vec<EditorialShelf> = browse_sections
        .iter()
        .map(HomeSection::to_editorial_shelf)
        .collect();

    Ok(QQHomeBundle {
        shelves: home_shelves,
        browse_shelves,
        home_sections,
        browse_sections,
        playlists,
        albums,
        artists,
        songs,
        recent_tracks,
    })
}

/// Fetches unified `HomePageData` directly for `arch-ui`.
pub async fn fetch_home_page_data(cookie: Option<&str>) -> Result<HomePageData, String> {
    fetch_home_and_browse(cookie)
        .await
        .map(QQHomeBundle::into_home_page_data)
}

pub async fn fetch_radio_shelves(
    cookie: Option<&str>,
) -> Result<(Vec<EditorialShelf>, Vec<QQCard>), String> {
    let payload = json!({
        "radio": {
            "module": "pf.radiosvr",
            "method": "GetRadiolist",
            "param": {"ct": "24"}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut shelves = Vec::new();
    let mut cards = Vec::new();

    if let Some(groups) = json
        .pointer("/radio/data/radio_list")
        .and_then(Value::as_array)
    {
        for (gi, g) in groups.iter().take(4).enumerate() {
            let gtitle = g
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐电台")
                .to_string();
            let mut items = Vec::new();
            if let Some(list) = g.get("list").and_then(Value::as_array) {
                for r in list.iter().take(12) {
                    let Some(rid) = r.get("id").and_then(Value::as_i64) else {
                        continue;
                    };
                    let title = r
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let sub = r
                        .get("listenDesc")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("QQ 音乐精选电台")
                        .to_string();
                    let art = upgrade_https(
                        r.get("pic_url").and_then(Value::as_str).unwrap_or_default(),
                    );
                    let rkind = if rid == 99 { "qq-radar" } else { "qq-radio" };
                    items.push(EditorialItem {
                        id: rid.to_string(),
                        kind: rkind.to_string(),
                        play_kind: rkind.to_string(),
                        title: title.clone(),
                        subtitle: sub.clone(),
                        badge: "电台".to_string(),
                        artwork_url: art.clone(),
                        motion_video_url: None,
                        motion_tall_video_url: None,
                        storefront: "qq".to_string(),
                    });
                    if cards.len() < 18 {
                        cards.push(QQCard {
                            id: rid.to_string(),
                            kind: rkind.to_string(),
                            title,
                            subtitle: sub,
                            description: String::new(),
                            artwork_url: (!art.is_empty()).then_some(art),
                            badge: Some("电台".to_string()),
                            ..Default::default()
                        });
                    }
                }
            }
            if !items.is_empty() {
                shelves.push(EditorialShelf {
                    title: format!("QQ 电台 · {gtitle}"),
                    subtitle: "点击立即加载电台曲目流并播放".to_string(),
                    kind: if gi == 0 {
                        EditorialShelfKind::RadioStationRow
                    } else {
                        EditorialShelfKind::SquareShelf
                    },
                    items,
                });
            }
        }
    }

    Ok((shelves, cards))
}

pub(super) async fn fetch_legacy_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    let lid = if trimmed == "99" { "199" } else { trimmed };
    let encoded_lid =
        percent_encoding::utf8_percent_encode(lid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/v8/fcg-bin/fcg_v8_radiosonglist.fcg?labelid={encoded_lid}&format=json"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("拉取 QQ 电台曲目失败: {}", e.without_url()))?;
    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 QQ 电台曲目失败: {}", e.without_url()))?;
    let mut tracks = Vec::new();
    if let Some(arr) = json.get("data").and_then(Value::as_array) {
        for v in arr {
            if let Some(tr) = parse_qq_song_modern(v, None) {
                tracks.push(tr);
            }
        }
    }
    if tracks.is_empty() {
        let det = fetch_toplist_detail("26", "热歌电台", cookie).await?;
        return Ok(det.tracks);
    }
    Ok(tracks)
}

pub async fn fetch_radio_tracks(
    label_id: &str,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let trimmed = label_id.trim();
    if trimmed == "99" && cookie.map(parse_qq_cookie_auth).is_some_and(|a| a.has_auth()) {
        if let Ok(radar) = fetch_guess_radar_tracks(cookie, 3).await {
            if !radar.is_empty() {
                return Ok(radar);
            }
        }
    }
    fetch_legacy_radio_tracks(trimmed, cookie).await
}

// ============================================================================
// Search (Paginated + Mobile Fallback + `<em>` Stripping + Hotkeys + SmartBox)
// ============================================================================

pub(super) fn parse_search_artists(arr: &[Value]) -> Vec<QQCard> {
    let mut artists = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("singerMID")
            .or_else(|| v.get("singerMid"))
            .or_else(|| v.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let song_num = v
            .get("songNum")
            .or_else(|| v.get("song_num"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let sub = match song_num {
            Some(n) => format!("QQ 音乐艺人 · {n} 首作品"),
            None => "QQ 音乐艺人".to_string(),
        };
        let art = qq_artist_avatar(
            mid,
            v.get("singerPic")
                .or_else(|| v.get("singer_pic"))
                .and_then(Value::as_str),
        );
        artists.push(QQCard {
            id: mid.to_string(),
            kind: "qq-artist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            item_count: song_num.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    artists
}

pub(super) fn parse_search_albums(arr: &[Value]) -> Vec<QQCard> {
    let mut albums = Vec::new();
    for v in arr {
        let Some(mid) = v
            .get("albumMID")
            .or_else(|| v.get("albumMid"))
            .or_else(|| v.get("album_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("albumName")
                .or_else(|| v.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let artist = strip_html_em_tags(
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 音乐专辑"),
        );
        let pdate = v
            .get("publicTime")
            .or_else(|| v.get("publishDate"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let sub = match pdate {
            Some(d) => format!("{artist} · {d}"),
            None => artist,
        };
        let art = v
            .get("albumPic")
            .or_else(|| v.get("album_pic"))
            .and_then(Value::as_str)
            .and_then(|s| non_placeholder_qq_fallback(Some(s)))
            .or_else(|| qq_album_cover(mid));
        albums.push(QQCard {
            id: mid.to_string(),
            kind: "qq-album".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("专辑".to_string()),
            ..Default::default()
        });
    }
    albums
}

pub(super) fn parse_search_playlists(arr: &[Value]) -> Vec<QQCard> {
    let mut playlists = Vec::new();
    for v in arr {
        let Some(id) = v
            .get("dissid")
            .or_else(|| v.get("tid"))
            .and_then(json_string_id)
        else {
            continue;
        };
        let title = strip_html_em_tags(
            v.get("dissname")
                .or_else(|| v.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }
        let creator = strip_html_em_tags(
            v.pointer("/creator/name")
                .or_else(|| v.pointer("/creator/nick"))
                .and_then(Value::as_str)
                .unwrap_or("QQ 歌单"),
        );
        let song_cnt = v
            .get("song_count")
            .or_else(|| v.get("songnum"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let play_cnt = v.get("listennum").and_then(json_u64).filter(|&n| n > 0);
        let sub = match (song_cnt, play_cnt) {
            (Some(s), Some(p)) => format!("{creator} · {s} 首 · {}次播放", format_compact_count(p)),
            (Some(s), None) => format!("{creator} · {s} 首"),
            (None, Some(p)) => format!("{creator} · {}次播放", format_compact_count(p)),
            (None, None) => creator,
        };
        let art = v
            .get("imgurl")
            .or_else(|| v.get("picurl"))
            .and_then(Value::as_str)
            .map(upgrade_https)
            .filter(|s| !s.is_empty());
        playlists.push(QQCard {
            id,
            kind: "qq-playlist".to_string(),
            title,
            subtitle: sub,
            description: String::new(),
            artwork_url: art,
            badge: Some("歌单".to_string()),
            play_count: play_cnt,
            item_count: song_cnt.and_then(|n| u32::try_from(n).ok()),
            ..Default::default()
        });
    }
    playlists
}

/// Paginated multi-type catalog search (`DoSearchForQQMusicDesktop` with automatic fallback to
/// `DoSearchForQQMusicMobile`) returning `(artists, albums, playlists, songs)`.
pub async fn search_catalog_page(
    query: &str,
    page: usize,
    per_page: usize,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok((Vec::new(), Vec::new(), Vec::new(), Vec::new()));
    }
    let page_num = page.max(1);
    let song_num = per_page.clamp(10, 50);
    let card_num = (per_page / 2).clamp(8, 24);

    let payload = json!({
        "s_song": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
        },
        "s_art": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
        },
        "s_alb": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
        },
        "s_pl": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
        }
    });

    let json = qq_musicu(payload, cookie).await?;
    let mut songs: Vec<AgentTrackInput> = json
        .pointer("/s_song/data/body/song/list")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();

    let mut artists = json
        .pointer("/s_art/data/body/singer/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_artists(a))
        .unwrap_or_default();

    let mut albums = json
        .pointer("/s_alb/data/body/album/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_albums(a))
        .unwrap_or_default();

    let mut playlists = json
        .pointer("/s_pl/data/body/songlist/list")
        .and_then(Value::as_array)
        .map(|a| parse_search_playlists(a))
        .unwrap_or_default();

    // Fallback to `DoSearchForQQMusicMobile` if desktop search returned empty across all buckets
    if songs.is_empty() && artists.is_empty() && albums.is_empty() && playlists.is_empty() {
        let mob_payload = json!({
            "s_song": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 0, "num_per_page": song_num, "page_num": page_num, "grp": 1}
            },
            "s_art": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 1, "num_per_page": card_num, "page_num": page_num}
            },
            "s_alb": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 2, "num_per_page": card_num, "page_num": page_num, "grp": 1}
            },
            "s_pl": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {"query": q, "search_type": 3, "num_per_page": card_num, "page_num": page_num}
            }
        });
        if let Ok(mj) = qq_musicu(mob_payload, cookie).await {
            songs = mj
                .pointer("/s_song/data/body/item_song")
                .or_else(|| mj.pointer("/s_song/data/body/song/list"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| parse_qq_song_modern(v, None))
                        .collect()
                })
                .unwrap_or_default();
            artists = mj
                .pointer("/s_art/data/body/singer")
                .or_else(|| mj.pointer("/s_art/data/body/singer/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_artists(a))
                .unwrap_or_default();
            albums = mj
                .pointer("/s_alb/data/body/item_album")
                .or_else(|| mj.pointer("/s_alb/data/body/album/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_albums(a))
                .unwrap_or_default();
            playlists = mj
                .pointer("/s_pl/data/body/item_songlist")
                .or_else(|| mj.pointer("/s_pl/data/body/songlist/list"))
                .and_then(Value::as_array)
                .map(|a| parse_search_playlists(a))
                .unwrap_or_default();
        }
    }

    Ok((artists, albums, playlists, songs))
}

pub async fn search_catalog(
    query: &str,
    cookie: Option<&str>,
) -> Result<(Vec<QQCard>, Vec<QQCard>, Vec<QQCard>, Vec<AgentTrackInput>), String> {
    search_catalog_page(query, 1, 24, cookie).await
}

/// Fetches trending QQ Music search keywords (`music.musicsearch.HotkeyService.GetHotkeyForQQMusicMobile`).
pub async fn fetch_search_hotkeys(cookie: Option<&str>) -> Result<Vec<QQSearchHotkey>, String> {
    let payload = json!({
        "hotkey": {
            "module": "music.musicsearch.HotkeyService",
            "method": "GetHotkeyForQQMusicMobile",
            "param": {"search_id": *QQ_SESSION_GUID}
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = json
        .pointer("/hotkey/data/vec_hotkey")
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(20) {
            let query = strip_html_em_tags(
                item.get("query")
                    .or_else(|| item.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if query.is_empty() || !seen.insert(query.clone()) {
                continue;
            }
            let title = strip_html_em_tags(
                item.get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&query),
            );
            let description = strip_html_em_tags(
                item.get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            let score = item.get("score").and_then(json_u64).unwrap_or(0);
            let artwork_url = item
                .get("cover_pic_url")
                .or_else(|| item.get("pic_url"))
                .and_then(Value::as_str)
                .map(upgrade_https)
                .filter(|s| !s.is_empty());
            out.push(QQSearchHotkey {
                query,
                title,
                description,
                score,
                artwork_url,
            });
        }
    }
    Ok(out)
}

/// Fetches search autocomplete suggestions (`music.smartboxCgi.SmartBoxCgi.GetSmartBoxResult`
/// with fallback to `c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg`).
pub async fn fetch_search_suggest(
    query: &str,
    cookie: Option<&str>,
) -> Result<Vec<String>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let payload = json!({
        "sb": {
            "module": "music.smartboxCgi.SmartBoxCgi",
            "method": "GetSmartBoxResult",
            "param": {
                "search_id": *QQ_SESSION_GUID,
                "query": q,
                "num_per_page": 10,
                "page_idx": 1
            }
        }
    });
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(arr) = json.pointer("/sb/data/items").and_then(Value::as_array) {
            for item in arr.iter().take(12) {
                let hint = strip_html_em_tags(
                    item.get("hint")
                        .or_else(|| item.get("hint_hilight"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if !hint.is_empty() && seen.insert(hint.to_ascii_lowercase()) {
                    out.push(hint);
                }
            }
        }
    }

    if out.is_empty() {
        let encoded =
            percent_encoding::utf8_percent_encode(q, percent_encoding::NON_ALPHANUMERIC).to_string();
        let url = format!(
            "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?key={encoded}&format=json"
        );
        if let Ok(resp) = QQ_HTTP.get(&url).header("Referer", QQ_REFERER).send().await {
            if let Ok(j) = resp.json::<Value>().await {
                for ptr in [
                    "/data/song/itemlist",
                    "/data/singer/itemlist",
                    "/data/album/itemlist",
                ] {
                    if let Some(arr) = j.pointer(ptr).and_then(Value::as_array) {
                        for item in arr.iter().take(4) {
                            let name = strip_html_em_tags(
                                item.get("name").and_then(Value::as_str).unwrap_or_default(),
                            );
                            if !name.is_empty() && seen.insert(name.to_ascii_lowercase()) {
                                out.push(name);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

