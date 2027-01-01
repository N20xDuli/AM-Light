//! Targeted tests and offscreen D2D proof captures for the NetEase UI overhaul:
//! - Home (`推荐`): 5 feature cards + `推荐歌单` play-count badges + `榜单精选` 2-col stacked cards
//! - Browse (`精选`): category tabs + `官方歌单` + 2-col `最新音乐` with quality tags
//! - Radio (`播客`): featured ranking cards + category chips + `猜你喜欢`
//! - Sidebar playlist split: `创建的歌单 N` (+ create button) and `收藏的歌单 M`
//! - Private messages (`私信`) popover: 4 tabs, unread badges, thread detail & invite join
//! - Listen Together (`一起听`) modal: solid non-glass surface & rect buttons

use super::*;
use crate::netease_api::{
    NeMsgUnreadCounts, NeNoticeItem, NePrivateConversation, NePrivateMessageItem,
};

fn make_grad_art(c0: (u8, u8, u8), c1: (u8, u8, u8)) -> crate::d2d_renderer::DecodedArtworkCpu {
    let mut pixels = vec![0u8; 64 * 64 * 4];
    for y in 0..64usize {
        let fy = y as f32 / 63.0;
        for x in 0..64usize {
            let fx = x as f32 / 63.0;
            let t = (fx * 0.55 + fy * 0.45).clamp(0.0, 1.0);
            let i = (y * 64 + x) * 4;
            pixels[i] = (c0.2 as f32 * (1.0 - t) + c1.2 as f32 * t).round() as u8;
            pixels[i + 1] = (c0.1 as f32 * (1.0 - t) + c1.1 as f32 * t).round() as u8;
            pixels[i + 2] = (c0.0 as f32 * (1.0 - t) + c1.0 as f32 * t).round() as u8;
            pixels[i + 3] = 255;
        }
    }
    let col0 = Color::rgb(c0.0, c0.1, c0.2);
    let col1 = Color::rgb(c1.0, c1.1, c1.2);
    crate::d2d_renderer::DecodedArtworkCpu {
        pixels,
        width: 64,
        height: 64,
        palette: [col0, col1, col0.lerp(col1, 0.5), col1],
    }
}

fn upload_demo_art(r: &mut D2DRenderer) {
    let arts = [
        ("https://p1.example.test/ne_f1.jpg", (214, 52, 134), (108, 22, 88)),
        ("https://p1.example.test/ne_f2.jpg", (166, 128, 104), (82, 58, 42)),
        ("https://p1.example.test/ne_f3.jpg", (76, 114, 152), (38, 52, 74)),
        ("https://p1.example.test/ne_f4.jpg", (72, 134, 98), (34, 62, 48)),
        ("https://p1.example.test/ne_f5.jpg", (196, 162, 112), (102, 76, 44)),
        ("https://p1.example.test/ne_p1.jpg", (98, 56, 212), (24, 18, 68)),
        ("https://p1.example.test/ne_p2.jpg", (224, 118, 62), (96, 38, 26)),
        ("https://p1.example.test/ne_p3.jpg", (48, 152, 226), (16, 48, 112)),
        ("https://p1.example.test/ne_p4.jpg", (164, 52, 198), (44, 16, 78)),
        ("https://p1.example.test/ne_p5.jpg", (214, 162, 148), (118, 86, 78)),
        ("https://p1.example.test/ne_p6.jpg", (196, 62, 162), (48, 22, 72)),
        ("https://p1.example.test/ne_c1.jpg", (184, 48, 52), (48, 14, 18)),
        ("https://p1.example.test/ne_c2.jpg", (228, 168, 72), (108, 62, 24)),
        ("https://p1.example.test/ne_c3.jpg", (198, 212, 220), (118, 142, 164)),
        ("https://p1.example.test/ne_c4.jpg", (206, 168, 54), (118, 78, 16)),
        ("https://p1.example.test/ne_av1.jpg", (236, 92, 92), (168, 34, 46)),
        ("https://p1.example.test/ne_av2.jpg", (82, 146, 224), (42, 76, 148)),
    ];
    for (url, c0, c1) in arts {
        assert!(r.upload_decoded_artwork(url.to_string(), make_grad_art(c0, c1), false));
        assert!(r.upload_decoded_artwork(url.to_string(), make_grad_art(c0, c1), true));
    }
}

fn seed_netease_ui(ui: &mut AppUi) {
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.settings.netease_cookie = "MUSIC_U=mock_cookie_123456;".to_string();
    ui.settings.netease_uid = 42;
    ui.netease_account.logged_in = true;
    ui.netease_account.uid = 42;
    ui.netease_account.nickname = "高坂穗乃果".to_string();
    ui.netease_account.is_vip = true;
    ui.netease_account.vip_label = "黑胶 SVIP".to_string();
    ui.smtc.title = "くちづけDiamond".to_string();
    ui.smtc.artist = "WEAVER".to_string();
    ui.smtc.artwork_url = Some("https://p1.example.test/ne_c1.jpg".to_string());
    ui.sidebar_playlists = vec![
        MediaCardItem {
            id: "100".to_string(),
            kind: "ne-playlist".to_string(),
            title: "我喜欢的音乐".to_string(),
            subtitle: "128 首歌曲".to_string(),
            badge: Some("我喜欢".to_string()),
            artwork_url: Some("https://p1.example.test/ne_f1.jpg".to_string()),
            ..Default::default()
        },
        MediaCardItem {
            id: "101".to_string(),
            kind: "ne-playlist".to_string(),
            title: "2026年度歌单".to_string(),
            subtitle: "42 首歌曲".to_string(),
            badge: Some("自建歌单".to_string()),
            artwork_url: Some("https://p1.example.test/ne_p1.jpg".to_string()),
            ..Default::default()
        },
        MediaCardItem {
            id: "102".to_string(),
            kind: "ne-playlist".to_string(),
            title: "你好".to_string(),
            subtitle: "18 首歌曲".to_string(),
            badge: Some("自建歌单".to_string()),
            artwork_url: Some("https://p1.example.test/ne_p2.jpg".to_string()),
            ..Default::default()
        },
        MediaCardItem {
            id: "201".to_string(),
            kind: "ne-playlist".to_string(),
            title: "脱离现实 / synthwave".to_string(),
            subtitle: "65 首歌曲".to_string(),
            badge: Some("收藏歌单".to_string()),
            artwork_url: Some("https://p1.example.test/ne_p3.jpg".to_string()),
            ..Default::default()
        },
        MediaCardItem {
            id: "202".to_string(),
            kind: "ne-playlist".to_string(),
            title: "如果忧郁是一种天赋".to_string(),
            subtitle: "31 首歌曲".to_string(),
            badge: Some("收藏歌单".to_string()),
            artwork_url: Some("https://p1.example.test/ne_p4.jpg".to_string()),
            ..Default::default()
        },
    ];
    ui.home_sections = vec![
        HomeSection {
            id: "ne-feature-cards".to_string(),
            title: String::new(),
            subtitle: String::new(),
            layout: HomeSectionLayout::HomeTopPicks,
            items: vec![
                PlatformCard {
                    id: "daily".to_string(),
                    kind: "ne-daily".to_string(),
                    title: "每日推荐".to_string(),
                    subtitle: "每日推荐 | 从「NICE TYPE」听起".to_string(),
                    badge: Some("daily".to_string()),
                    artwork_url: Some("https://p1.example.test/ne_f1.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "3136952023".to_string(),
                    kind: "ne-playlist".to_string(),
                    title: "私人雷达".to_string(),
                    subtitle: "今天从《Foolish》听起".to_string(),
                    badge: Some("radar".to_string()),
                    artwork_url: Some("https://p1.example.test/ne_f2.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "heartbeat".to_string(),
                    kind: "ne-station".to_string(),
                    title: "心动模式".to_string(),
                    subtitle: "你的红心歌曲和更多相似推荐".to_string(),
                    badge: Some("heartbeat".to_string()),
                    artwork_url: Some("https://p1.example.test/ne_f3.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "fm".to_string(),
                    kind: "ne-station".to_string(),
                    title: "私人漫游".to_string(),
                    subtitle: "从「Rainfall」开始".to_string(),
                    badge: Some("fm".to_string()),
                    artwork_url: Some("https://p1.example.test/ne_f4.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "simi".to_string(),
                    kind: "ne-station".to_string(),
                    title: "相似歌曲".to_string(),
                    subtitle: "从你喜欢的歌听起".to_string(),
                    badge: Some("simi".to_string()),
                    artwork_url: Some("https://p1.example.test/ne_f5.jpg".to_string()),
                    ..Default::default()
                },
            ],
            tracks: Vec::new(),
            more: ShelfMoreTarget::None,
        },
        HomeSection {
            id: "ne-personalized-playlists".to_string(),
            title: "推荐歌单".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::SquareShelf,
            items: (1..=6)
                .map(|i| PlatformCard {
                    id: format!("pl-{i}"),
                    kind: "ne-playlist".to_string(),
                    title: match i {
                        1 => "Synthwave合成器浪潮".to_string(),
                        2 => "[死亡细胞] BGM原声带合辑".to_string(),
                        3 => "浦栗子 SpuChestnut".to_string(),
                        4 => "Pure Synthwave 纯音乐".to_string(),
                        5 => "德拉科妮娅·马尔福".to_string(),
                        _ => "灰夜颤音 | Phonk & Funk".to_string(),
                    },
                    play_count: Some(match i {
                        1 => 558_000,
                        2 => 33_153,
                        3 => 8_600,
                        4 => 4_467,
                        5 => 21_712,
                        _ => 15_778,
                    }),
                    artwork_url: Some(format!("https://p1.example.test/ne_p{i}.jpg")),
                    ..Default::default()
                })
                .collect(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        },
        HomeSection {
            id: "ne-official-charts".to_string(),
            title: "榜单精选".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::SquareShelf,
            items: vec![
                PlatformCard {
                    id: "19723756".to_string(),
                    kind: "ne-playlist".to_string(),
                    title: "飙升榜".to_string(),
                    subtitle: "刚刚更新 · 1. 失控 - 井迪".to_string(),
                    description: "1. 失控 - 井迪 · 2. 戒断 - 森光 · 3. 陪你过冬天 - 满舒克/GALI".to_string(),
                    artwork_url: Some("https://p1.example.test/ne_c1.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "3779629".to_string(),
                    kind: "ne-playlist".to_string(),
                    title: "新歌榜".to_string(),
                    subtitle: "更新14首 · 1. 失控 - 井迪".to_string(),
                    description: "1. 失控 - 井迪 · 2. 笨拙的冬 - 沙一汀EL · 3. 过渡期 - Top Barry".to_string(),
                    artwork_url: Some("https://p1.example.test/ne_c2.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "3778678".to_string(),
                    kind: "ne-playlist".to_string(),
                    title: "热歌榜".to_string(),
                    subtitle: "更新14首 · 1. 因为你还喜欢 - 知晏".to_string(),
                    description: "1. 因为你还喜欢 - 知晏 · 2. 两难 - 加木 · 3. 罗生门 - 梨冻紧".to_string(),
                    artwork_url: Some("https://p1.example.test/ne_c3.jpg".to_string()),
                    ..Default::default()
                },
                PlatformCard {
                    id: "2884035".to_string(),
                    kind: "ne-playlist".to_string(),
                    title: "原创榜".to_string(),
                    subtitle: "每周四更新 · 1. 修·休 - 周笔畅".to_string(),
                    description: "1. 修·休 - 周笔畅/范晓萱 · 2. 小夜晚 - 回春丹 · 3. 东方 - 刘森".to_string(),
                    artwork_url: Some("https://p1.example.test/ne_c4.jpg".to_string()),
                    ..Default::default()
                },
            ],
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        },
    ];
    ui.browse_sections = vec![
        HomeSection {
            id: "ne-browse-official-playlists".to_string(),
            title: "官方歌单".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::HomeTopPicks,
            items: (1..=5)
                .map(|i| PlatformCard {
                    id: format!("off-{i}"),
                    kind: "ne-playlist".to_string(),
                    title: format!("官方精选歌单 {i}"),
                    play_count: Some(i as u64 * 1_804_000),
                    artwork_url: Some(format!("https://p1.example.test/ne_f{i}.jpg")),
                    ..Default::default()
                })
                .collect(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        },
        HomeSection {
            id: "ne-browse-new-songs".to_string(),
            title: "最新音乐".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::TrackGrid,
            items: Vec::new(),
            tracks: (1..=6)
                .map(|i| {
                    let mut tr = test_track(&format!("ne:{i}"), &format!("最新单曲 {i}"), "示例歌手");
                    tr.artwork_url = Some(format!("https://p1.example.test/ne_p{i}.jpg"));
                    tr.audio_traits = vec![if i % 2 == 0 {
                        "lossless".to_string()
                    } else {
                        "jymaster".to_string()
                    }];
                    tr
                })
                .collect(),
            more: ShelfMoreTarget::ExpandInline,
        },
        HomeSection {
            id: "ne-browse-podcasts".to_string(),
            title: "热门播客".to_string(),
            subtitle: String::new(),
            layout: HomeSectionLayout::SquareShelf,
            items: (1..=6)
                .map(|i| PlatformCard {
                    id: format!("pod-{i}"),
                    kind: "ne-playlist".to_string(),
                    title: format!("热门播客 {i}"),
                    play_count: Some(i as u64 * 124_000),
                    artwork_url: Some(format!("https://p1.example.test/ne_p{i}.jpg")),
                    ..Default::default()
                })
                .collect(),
            tracks: Vec::new(),
            more: ShelfMoreTarget::ExpandInline,
        },
    ];
    ui.radio_shelves = vec![
        EditorialShelf {
            title: "高分播客".to_string(),
            subtitle: String::new(),
            kind: EditorialShelfKind::SquareShelf,
            items: (1..=4)
                .map(|i| am_api::EditorialItem {
                    id: format!("dj-{i}"),
                    kind: "ne-station".to_string(),
                    play_kind: "ne-station".to_string(),
                    title: format!("播客精选 {i}"),
                    subtitle: "电台".to_string(),
                    badge: "播客".to_string(),
                    artwork_url: format!("https://p1.example.test/ne_p{i}.jpg"),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                })
                .collect(),
        },
        EditorialShelf {
            title: "好书推荐".to_string(),
            subtitle: String::new(),
            kind: EditorialShelfKind::SquareShelf,
            items: (1..=4)
                .map(|i| am_api::EditorialItem {
                    id: format!("bk-{i}"),
                    kind: "ne-station".to_string(),
                    play_kind: "ne-station".to_string(),
                    title: format!("精品有声书 {i}"),
                    subtitle: "免费听书".to_string(),
                    badge: "有声书".to_string(),
                    artwork_url: format!("https://p1.example.test/ne_c{i}.jpg"),
                    motion_video_url: None,
                    motion_tall_video_url: None,
                    storefront: "ne".to_string(),
                })
                .collect(),
        },
    ];
    ui.ne_inbox.unread = NeMsgUnreadCounts {
        private_msg: 3,
        comment: 1,
        forward: 0,
        notice: 0,
    };
    ui.ne_inbox.conversations = vec![
        NePrivateConversation {
            user_id: 1001,
            nickname: "云音乐VIP".to_string(),
            avatar_url: Some("https://p1.example.test/ne_av1.jpg".to_string()),
            is_verified: true,
            is_vip: true,
            last_msg_preview: "您发给好友的黑胶会员已被领取，点击查看".to_string(),
            last_msg_time_ms: (current_unix_sec() as i64 - 240) * 1000,
            new_msg_count: 1,
            invite_room_id: None,
        },
        NePrivateConversation {
            user_id: 1002,
            nickname: "SaNsll5".to_string(),
            avatar_url: Some("https://p1.example.test/ne_av2.jpg".to_string()),
            is_verified: true,
            is_vip: false,
            last_msg_preview: "我的耳机分你一半，和我一起听歌吧".to_string(),
            last_msg_time_ms: (current_unix_sec() as i64 - 90_000) * 1000,
            new_msg_count: 1,
            invite_room_id: Some("ROOM123".to_string()),
        },
    ];
    ui.ne_inbox.comments = vec![NeNoticeItem {
        id: 1,
        kind: 1,
        user_name: "音乐爱好者".to_string(),
        avatar_url: Some("https://p1.example.test/ne_av2.jpg".to_string()),
        is_verified: false,
        content: "这首歌编曲真好听！".to_string(),
        context: "来自《晴天》".to_string(),
        time_ms: (current_unix_sec() as i64 - 600) * 1000,
    }];
}

#[test]
fn netease_sidebar_split_inbox_and_non_glass_listen_together_proofs() {
    let prev_light = Theme::is_light();
    Theme::reset_custom_palettes();
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightNetEaseUiProof"));
    renderer.resize(1280, 820, 1.0);
    upload_demo_art(&mut renderer);

    let proof_dir = std::env::var("AM_LIGHT_NE_PROOF_DIR")
        .ok()
        .map(std::path::PathBuf::from);
    if let Some(ref d) = proof_dir {
        let _ = std::fs::create_dir_all(d);
    }

    let mut ui = AppUi::new(0);
    ui.settings.reduce_motion = true;
    seed_netease_ui(&mut ui);

    // Light mode Home proof + verify split sidebar actions & top-bar mail button exist
    ui.settings.theme_mode = crate::theme::AppThemeMode::Light;
    Theme::set_light_mode(true);
    ui.route = PageRoute::Home;
    ui.step_and_render_ex(&mut renderer, 0.016, false);

    assert!(
        ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::ToggleSectionNeSubPlaylists)),
        "NetEase sidebar must expose ToggleSectionNeSubPlaylists"
    );
    assert!(
        ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::OpenNetEaseCreatePlaylist)),
        "NetEase sidebar must expose OpenNetEaseCreatePlaylist (+) button"
    );
    assert!(
        ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::OpenNetEaseInbox)),
        "NetEase top bar must expose OpenNetEaseInbox envelope button"
    );
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("01_ne_home_light.png")).expect("save home light");
    }

    // Toggle subscribed playlists section closed and verify state toggles cleanly
    ui.execute_action(UiAction::ToggleSectionNeSubPlaylists);
    assert!(!ui.sec_ne_sub_playlists_open);
    ui.execute_action(UiAction::ToggleSectionNeSubPlaylists);
    assert!(ui.sec_ne_sub_playlists_open);

    // Dark mode Home proof
    ui.settings.theme_mode = crate::theme::AppThemeMode::Dark;
    Theme::set_light_mode(false);
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("02_ne_home_dark.png")).expect("save home dark");
    }

    // Browse (`精选`) light proof
    ui.settings.theme_mode = crate::theme::AppThemeMode::Light;
    Theme::set_light_mode(true);
    ui.route = PageRoute::Browse;
    ui.browse_category_filter = 0;
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("03_ne_browse_light.png")).expect("save browse light");
    }

    // Radio (`播客`) light proof
    ui.route = PageRoute::Radio;
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("04_ne_radio_light.png")).expect("save radio light");
    }

    // Inbox popover (`私信`) light & dark proofs + thread detail with invite join button
    ui.route = PageRoute::Home;
    ui.ne_inbox.open = true;
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("05_ne_inbox_light.png")).expect("save inbox light");
    }
    ui.settings.theme_mode = crate::theme::AppThemeMode::Dark;
    Theme::set_light_mode(false);
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("06_ne_inbox_dark.png")).expect("save inbox dark");
    }

    // Open thread & verify unread decrements from 3 -> 2
    ui.execute_action(UiAction::NetEaseInboxOpenThread {
        peer_uid: 1002,
        nickname: "SaNsll5".to_string(),
        avatar_url: Some("https://p1.example.test/ne_av2.jpg".to_string()),
    });
    assert_eq!(ui.ne_inbox.unread.private_msg, 2);
    ui.ne_inbox.thread_loading = false;
    ui.ne_inbox.thread_messages = vec![
        NePrivateMessageItem {
            id: 1,
            from_uid: 1002,
            to_uid: 42,
            text: "我的耳机分你一半，和我一起听歌吧 https://163cn.tv/abc".to_string(),
            time_ms: (current_unix_sec() as i64 - 120) * 1000,
            is_self: false,
            invite_room_id: Some("ROOM123".to_string()),
        },
        NePrivateMessageItem {
            id: 2,
            from_uid: 42,
            to_uid: 1002,
            text: "来啦！".to_string(),
            time_ms: (current_unix_sec() as i64 - 60) * 1000,
            is_self: true,
            invite_room_id: None,
        },
    ];
    ui.settings.theme_mode = crate::theme::AppThemeMode::Light;
    Theme::set_light_mode(true);
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("09_ne_inbox_thread_light.png")).expect("save thread light");
    }
    assert!(
        ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::LtJoinInvite { .. })),
        "Thread bubble with Listen Together invite must expose LtJoinInvite button"
    );
    ui.ne_inbox.open = false;

    // Listen Together solid non-glass modal proof (light & dark)
    ui.listen_together.modal_open = true;
    ui.lt_modal_open_spring.snap(1.0);
    ui.settings.theme_mode = crate::theme::AppThemeMode::Light;
    Theme::set_light_mode(true);
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("07_ne_listen_together_solid_light.png")).expect("save lt light");
    }
    ui.settings.theme_mode = crate::theme::AppThemeMode::Dark;
    Theme::set_light_mode(false);
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    if let Some(ref d) = proof_dir {
        renderer.save_backbuffer_to_png(&d.join("08_ne_listen_together_solid_dark.png")).expect("save lt dark");
    }

    assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
    Theme::set_light_mode(prev_light);
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn netease_home_extras_preserve_section_indices_and_feature_play_hits() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightNeHomePlayFix"));
    renderer.resize(1280, 900, 1.0);
    upload_demo_art(&mut renderer);

    let mut ui = AppUi::new(0);
    ui.settings.reduce_motion = true;
    seed_netease_ui(&mut ui);
    ui.home_sections.push(HomeSection {
        id: "ne-week-ranking".to_string(),
        title: "本周听歌排行".to_string(),
        subtitle: "近 7 天".to_string(),
        layout: HomeSectionLayout::RankedTracks,
        items: vec![],
        tracks: vec![AgentTrackInput {
            id: "ne:9001".to_string(),
            kind: Some("ne-song".to_string()),
            name: "排行第一".to_string(),
            artist_name: "歌手 A".to_string(),
            duration_sec: 210.0,
            ..Default::default()
        }],
        more: ShelfMoreTarget::None,
    });
    ui.home_sections.push(HomeSection {
        id: "ne-new-songs".to_string(),
        title: "推荐新音乐".to_string(),
        subtitle: "最新上线".to_string(),
        layout: HomeSectionLayout::TrackGrid,
        items: vec![],
        tracks: vec![AgentTrackInput {
            id: "ne:9002".to_string(),
            kind: Some("ne-song".to_string()),
            name: "新歌第一".to_string(),
            artist_name: "歌手 B".to_string(),
            duration_sec: 195.0,
            ..Default::default()
        }],
        more: ShelfMoreTarget::None,
    });
    let expected_rank_idx = ui
        .home_sections
        .iter()
        .position(|s| s.id == "ne-week-ranking")
        .expect("week ranking section");
    let expected_new_idx = ui
        .home_sections
        .iter()
        .position(|s| s.id == "ne-new-songs")
        .expect("new songs section");
    assert!(expected_rank_idx >= 3 && expected_new_idx > expected_rank_idx);

    ui.route = PageRoute::Home;
    ui.scroll_y = 620.0;
    ui.scroll_target_y = 620.0;
    ui.step_and_render_ex(&mut renderer, 0.016, false);

    let shelf_indices: Vec<usize> = ui
        .hit_regions
        .iter()
        .filter_map(|h| match h.action {
            UiAction::PlayShelfTrack {
                from_browse: false,
                section_index,
                track_index: 0,
            } => Some(section_index),
            _ => None,
        })
        .collect();
    assert!(
        shelf_indices.contains(&expected_rank_idx),
        "expected week ranking index {expected_rank_idx}, got {shelf_indices:?}"
    );
    assert!(
        shelf_indices.contains(&expected_new_idx),
        "expected new songs index {expected_new_idx}, got {shelf_indices:?}"
    );

    // Feature cards (`每日推荐`, `私人雷达`, ...) must expose PlayContainer on their hover play circle.
    ui.scroll_y = 0.0;
    ui.scroll_target_y = 0.0;
    ui.step_and_render_ex(&mut renderer, 0.016, false);
    assert!(
        ui.hit_regions.iter().any(|h| matches!(
            &h.action,
            UiAction::PlayContainer { kind, id, shuffle: false } if kind == "ne-daily" && id == "daily"
        )),
        "每日推荐 feature card must expose a direct PlayContainer hit region on its play button"
    );
    assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn queue_next_container_menu_and_order_preservation() {
    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightQueueNextMenu"));
    r.resize(1280, 820, 1.0);
    let mut ui = AppUi::new(0);
    ui.settings.reduce_motion = true;
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.smtc.title = "正在播放".to_string();
    ui.smtc.backend_mode = "netease".to_string();
    ui.playing_backend = Some(PlaybackBackend::NetEase);

    let make_track = |id: &str, name: &str| AgentTrackInput {
        id: id.to_string(),
        kind: Some("ne-song".to_string()),
        name: name.to_string(),
        artist_name: "Tester".to_string(),
        duration_sec: 180.0,
        ..Default::default()
    };

    // Seed an existing play-next track to verify inserted playlists play immediately next in order.
    ui.play_next_queue.push_back(make_track("ne:existing", "原有下一首"));
    ui.execute_action(UiAction::QueueNextContainerTracks {
        title: "插播合集".to_string(),
        tracks: std::sync::Arc::from(vec![
            make_track("ne:1", "第一首"),
            make_track("ne:2", "第二首"),
            make_track("ne:3", "第三首"),
        ]),
    });
    let ids: Vec<&str> = ui.play_next_queue.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["ne:1", "ne:2", "ne:3", "ne:existing"]);

    // Context menu rendered on PlaylistCard and Container must expose the experimental actions.
    let win = RectF::new(0.0, 0.0, 1280.0, 820.0);
    let card = MediaCardItem {
        id: "12345".to_string(),
        kind: "ne-playlist".to_string(),
        title: "测试歌单".to_string(),
        ..Default::default()
    };
    ui.context_menu = Some(ContextMenuState::new(
        RectF::new(100.0, 100.0, 30.0, 30.0),
        ContextMenuTarget::PlaylistCard {
            backend: PlaybackBackend::NetEase,
            card,
        },
        false,
    ));
    ui.context_menu_open_spring.snap(1.0);
    ui.hit_regions.clear();
    r.begin_draw(Color::rgb(20, 20, 24));
    ui.draw_context_menu(&mut r, win);
    r.end_window_draw_and_present(0.0, false, 0);
    assert!(
        ui.hit_regions.iter().any(|h| matches!(
            &h.action,
            UiAction::QueueNextContainer { kind, id, .. } if kind == "ne-playlist" && id == "12345"
        )),
        "PlaylistCard menu must expose QueueNextContainer hit region"
    );

    ui.context_menu = Some(ContextMenuState::new(
        RectF::new(100.0, 100.0, 30.0, 30.0),
        ContextMenuTarget::Container {
            kind: "bili-season".to_string(),
            id: "999".to_string(),
            title: "测试合集".to_string(),
            subtitle: String::new(),
            artwork_url: None,
            tracks: std::sync::Arc::from(vec![make_track("bili:1", "BV1")]),
        },
        false,
    ));
    ui.hit_regions.clear();
    r.begin_draw(Color::rgb(20, 20, 24));
    ui.draw_context_menu(&mut r, win);
    r.end_window_draw_and_present(0.0, false, 0);
    assert!(
        ui.hit_regions.iter().any(|h| matches!(
            &h.action,
            UiAction::QueueNextContainerTracks { title, tracks } if title == "测试合集" && tracks.len() == 1
        )),
        "Container menu must expose QueueNextContainerTracks hit region"
    );
    assert_eq!(i18n::translate_ui_text_for("插播到下一首（实验性）", i18n::ResolvedLang::En), "Play Next (Experimental)");
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn lyrics_white_and_dark_border_covers_stay_comfortable_without_flash() {
    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightWhiteCoverExposure"));
    r.resize(640, 360, 1.0);
    let make_art = |f: &dyn Fn(u32, u32) -> [u8; 3]| -> crate::d2d_renderer::DecodedArtworkCpu {
        let (w, h) = (64u32, 64u32);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let [rr, gg, bb] = f(x, y);
                let idx = ((y * w + x) * 4) as usize;
                pixels[idx] = bb;
                pixels[idx + 1] = gg;
                pixels[idx + 2] = rr;
                pixels[idx + 3] = 255;
            }
        }
        crate::d2d_renderer::DecodedArtworkCpu {
            pixels,
            width: w,
            height: h,
            palette: [Color::rgb(184, 184, 184); 4],
        }
    };
    let white_key = "https://example.test/pure-white.jpg";
    let border_key = "https://example.test/dark-border-white-center.jpg";
    let dark_key = "https://example.test/dark-rich.jpg";
    assert!(r.upload_decoded_artwork(white_key.to_string(), make_art(&|_, _| [255, 255, 255]), true));
    assert!(r.upload_decoded_artwork(
        border_key.to_string(),
        make_art(&|x, y| {
            if x < 10 || x >= 54 || y < 10 || y >= 54 {
                [24, 24, 32]
            } else {
                [255, 255, 255]
            }
        }),
        true
    ));
    assert!(r.upload_decoded_artwork(dark_key.to_string(), make_art(&|_, _| [42, 64, 138]), true));

    let proof_dir = std::env::var("AM_LIGHT_NE_PROOF_DIR")
        .ok()
        .map(std::path::PathBuf::from);
    if let Some(ref d) = proof_dir {
        let _ = std::fs::create_dir_all(d);
    }

    let sample_luma = |r: &mut D2DRenderer, key: &str, pal: [Color; 4], save_name: &str| -> (f32, f32) {
        // Once for the start of the blend from the cover before, once for its end.
        for wait_ms in [500, 0] {
            r.begin_draw(Color::rgb(8, 8, 12));
            let drew = r.draw_lyrics_blossom_backdrop(
                RectF::new(0.0, 0.0, 640.0, 360.0),
                Some(key),
                true,
                true,
                1.0 / 60.0,
                [0.85, 0.45, 0.25],
                &pal,
                &LyricsBackdropConfig::default(),
                false,
            );
            assert!(drew, "mesh bg should render for {key}");
            r.end_window_draw_and_present(0.0, false, 0);
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
        }
        if let Some(ref d) = proof_dir {
            let _ = r.save_backbuffer_to_png(&d.join(save_name));
        }
        let (rw, rh, bgra) = r.readback_backbuffer_bgra().expect("readback");
        let mut sum = 0.0f64;
        let mut max_l = 0.0f32;
        let mut count = 0u64;
        // Sample interior pixels (excluding the 4px window rim highlight drawn on present).
        for y in 4..rh.saturating_sub(4) {
            for x in 4..rw.saturating_sub(4) {
                let idx = ((y * rw + x) * 4) as usize;
                let l = (0.2126 * bgra[idx + 2] as f32 + 0.7152 * bgra[idx + 1] as f32 + 0.0722 * bgra[idx] as f32) / 255.0;
                sum += l as f64;
                if l > max_l {
                    max_l = l;
                }
                count += 1;
            }
        }
        ((sum / count.max(1) as f64) as f32, max_l)
    };

    let (w_mean, w_max) = sample_luma(&mut r, white_key, [Color::rgb(184, 184, 184); 4], "fix_white_cover_bg.png");
    let (b_mean, b_max) = sample_luma(&mut r, border_key, [Color::rgb(96, 96, 102); 4], "fix_dark_border_white_center_bg.png");
    let (d_mean, _) = sample_luma(&mut r, dark_key, [Color::rgb(42, 64, 138); 4], "fix_dark_cover_bg.png");
    // Halfway between the 0.68 of Apple Music and 0.55; white lyrics have a contrast of 2.7:1.
    assert!(w_mean < 0.63 && w_max < 0.64, "pure white cover still overexposed: mean={w_mean:.3}, max={w_max:.3}");
    assert!(b_mean < 0.63 && b_max < 0.64, "dark-border white-center cover flashed: mean={b_mean:.3}, max={b_max:.3}");
    assert!(d_mean > 0.08 && d_mean < 0.40, "dark cover shouldn't crush to black: mean={d_mean:.3}");
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn settings_overlay_transition_keeps_one_to_one_scale_and_smooth_text_params() {
    use windows::core::Interface;
    use windows::Win32::Graphics::DirectWrite::IDWriteRenderingParams2;

    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightSettingsTransitionFont"));
    r.resize(1280, 820, 1.0);
    let proof_dir = std::env::var("AM_LIGHT_NE_PROOF_DIR")
        .ok()
        .map(std::path::PathBuf::from);
    if let Some(ref d) = proof_dir {
        let _ = std::fs::create_dir_all(d);
    }

    let mut ui = AppUi::new(0);
    ui.settings.reduce_motion = false;
    ui.settings.theme_mode = crate::theme::AppThemeMode::Dark;
    Theme::set_light_mode(false);
    ui.open_settings_overlay(None);

    let win = RectF::new(0.0, 0.0, 1280.0, 820.0);
    let sig_of = |r: &D2DRenderer| unsafe {
        r.dc.GetTextRenderingParams().ok().map(|p| {
            let grid = p.cast::<IDWriteRenderingParams2>().ok().map(|p2| p2.GetGridFitMode().0);
            (p.GetRenderingMode().0, grid)
        })
    };
    let expected_sig = sig_of(&r);

    ui.settings_overlay_open_t = 0.35;
    r.begin_draw(Color::rgb(16, 16, 20));
    ui.draw_settings_overlay_modal(&mut r, win, 0.016);
    let mid_rect = ui.settings_overlay_rect;
    let mid_sig = sig_of(&r);
    r.end_window_draw_and_present(0.0, false, 0);
    if let Some(ref d) = proof_dir {
        let _ = r.save_backbuffer_to_png(&d.join("fix_settings_mid_transition.png"));
    }

    ui.settings_overlay_open_t = 1.0;
    r.begin_draw(Color::rgb(16, 16, 20));
    ui.draw_settings_overlay_modal(&mut r, win, 0.016);
    let end_rect = ui.settings_overlay_rect;
    let end_sig = sig_of(&r);
    r.end_window_draw_and_present(0.0, false, 0);
    if let Some(ref d) = proof_dir {
        let _ = r.save_backbuffer_to_png(&d.join("fix_settings_settled.png"));
    }

    assert_eq!(mid_rect.w, end_rect.w, "Settings panel width must stay 1:1 during transition (no glyph rescaling)");
    assert_eq!(mid_rect.h, end_rect.h, "Settings panel height must stay 1:1 during transition (no glyph rescaling)");
    assert_eq!(mid_sig, expected_sig);
    assert_eq!(end_sig, expected_sig);
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}
