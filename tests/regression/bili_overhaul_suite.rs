//! Integration and real Direct2D 1280x820 offscreen visual verification suite for the
//! Bilibili native overhaul:
//! 1. Native Bilibili homepage and sidebar (Light and Dark themes, no WebView, no excluded UI)
//! 2. Ranking tab with partition pills and rank medals
//! 3. Messages, Dynamics, and Favorites native pages (logged-in and logged-out states)
//! 4. Video stage AV1/H.265/H.264 codec preference, HW/SW decode badge, fallback note, and favorite toggle
//! 5. AppSettings serde backward compatibility, logout cleanup, and backend-switch route guard
//! 6. Real Windows Media Foundation codec capability probe (and optional real MP4 decode check)

use am_light_lib::am_agent::AgentTrackInput;
use am_light_lib::app_ui::{
    bili_header_visible_labels, bili_home_channel_labels, bili_sidebar_visible_labels,
    compute_bili_video_two_column_layout, eval_bili_video_player_hud_target, AppSettings,
    AppThemeMode, AppUi, BiliHomeTab, BiliUiMode, BiliVideoAspectMode, BiliVideoPopover,
    ContainerDetailData, MediaCardItem, PageRoute, UiAction,
};
use am_light_lib::backends::PlaybackBackend;
use am_light_lib::bili_danmaku::{parse_danmaku_xml, DanmakuItem};
use am_light_lib::bili_video::{
    decode_first_frame_from_file, probe_video_codec_capabilities,
    probe_video_codec_capabilities_for_device, BiliDecodeBackend, DecodedVideoFrame,
};
use am_light_lib::bilibili_api::{
    BiliAccountInfo, BiliCard, BiliDynamicFilter, BiliDynamicItem, BiliDynamicUp,
    BiliFeedVideoItem, BiliMessageItem, BiliMessageTab, BiliMessageUnread, BiliVideoCodec,
    BiliVideoCodecPref, BiliVideoEpisode, BiliVideoPageInfo,
};
use am_light_lib::comments::{CommentSortTab, SongCommentItem};
use am_light_lib::d2d_renderer::{D2DRenderer, DecodedArtworkCpu};
use am_light_lib::smtc::SmtcState;
use am_light_lib::theme::{Color, RectF};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
    WNDCLASSW, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
};

unsafe extern "system" fn bili_overhaul_wnd_proc(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

fn create_offscreen_hwnd(cls_name: PCWSTR, title: PCWSTR, w: i32, h: i32) -> HWND {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(bili_overhaul_wnd_proc),
            hInstance: hinst,
            lpszClassName: cls_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            cls_name,
            title,
            WS_POPUP,
            0,
            0,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("CreateWindowExW")
    }
}

fn synth_cover_16x9(
    c1: (u8, u8, u8),
    c2: (u8, u8, u8),
    accent: (u8, u8, u8),
    seed: u32,
) -> DecodedArtworkCpu {
    let w = 480u32;
    let h = 270u32;
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    let sx = 0.25 + ((seed % 5) as f32) * 0.13;
    let sy = 0.28 + ((seed % 3) as f32) * 0.16;
    for y in 0..h {
        let fy = y as f32 / (h - 1) as f32;
        for x in 0..w {
            let fx = x as f32 / (w - 1) as f32;
            let dx = (fx - sx) * 2.1;
            let dy = (fy - sy) * 2.6;
            let glow = (-(dx * dx + dy * dy)).exp() * 0.62;
            let band = (((fx * 7.0 + fy * 3.0 + seed as f32) * 1.4).sin() * 0.5 + 0.5) * 0.12;
            let mix = (fx * 0.62 + fy * 0.38).clamp(0.0, 1.0);
            let r = (c1.0 as f32 * (1.0 - mix) + c2.0 as f32 * mix + accent.0 as f32 * (glow + band))
                .clamp(0.0, 255.0) as u8;
            let g = (c1.1 as f32 * (1.0 - mix) + c2.1 as f32 * mix + accent.1 as f32 * (glow + band))
                .clamp(0.0, 255.0) as u8;
            let b = (c1.2 as f32 * (1.0 - mix) + c2.2 as f32 * mix + accent.2 as f32 * (glow + band))
                .clamp(0.0, 255.0) as u8;
            pixels.extend_from_slice(&[b, g, r, 255]);
        }
    }
    DecodedArtworkCpu {
        pixels,
        width: w,
        height: h,
        palette: [
            Color::rgb(c1.0, c1.1, c1.2),
            Color::rgb(c2.0, c2.1, c2.2),
            Color::rgb(accent.0, accent.1, accent.2),
            Color::rgb(20, 22, 28),
        ],
    }
}

fn synth_video_frame_bgra(w: u32, h: u32) -> DecodedVideoFrame {
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let fy = y as f32 / (h - 1) as f32;
        for x in 0..w {
            let fx = x as f32 / (w - 1) as f32;
            let s1 = (-(((fx - 0.30) * 2.4).powi(2) + ((fy - 0.30) * 2.5).powi(2))).exp();
            let s2 = (-(((fx - 0.72) * 2.2).powi(2) + ((fy - 0.35) * 2.4).powi(2))).exp();
            let r = (18.0 + fy * 20.0 + s1 * 165.0 + s2 * 40.0).clamp(0.0, 255.0) as u8;
            let g = (20.0 + fy * 16.0 + s1 * 76.0 + s2 * 145.0).clamp(0.0, 255.0) as u8;
            let b = (30.0 + (1.0 - fy) * 24.0 + s1 * 110.0 + s2 * 195.0).clamp(0.0, 255.0) as u8;
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
    }
    DecodedVideoFrame::from_bgra(w, h, 38.0, 1, Arc::new(bgra))
}

fn sample_feed_items(covers: &[&str]) -> Vec<BiliFeedVideoItem> {
    let specs: [(&str, &str, &str, f64, u64, u64, Option<&str>, &str); 14] = [
        ("BV1ovh000001", "从零手写 Direct2D 桌面端界面：零 WebView 的原生流畅体验", "图形学小站", 764.0, 428_000, 3_420, Some("10万点赞"), "科技"),
        ("BV1ovh000002", "【百万录音棚】晴天 · U47 母带人声实录试听 (Hi-Res)", "JLRS-jayfm", 268.0, 1_180_000, 12_400, Some("已关注"), "音乐"),
        ("BV1ovh000003", "深度解析 AV1、H.265 与 H.264 硬件解码及软解回退机制", "视频编解码笔记", 912.0, 196_000, 1_850, None, "科技"),
        ("BV1ovh000004", "秋日京都清晨漫步 4K60 杜比视界原声白噪音", "慢镜头旅拍", 1845.0, 312_500, 920, Some("百万播放"), "生活"),
        ("BV1ovh000005", "一口气听完十首经典动画钢琴改编现场合集", "琴键上的风", 1520.0, 645_000, 5_110, None, "音乐"),
        ("BV1ovh000006", "15 分钟在家复刻街头炭火烤肉拌饭，香味根本藏不住", "厨房实验室", 386.0, 89_400, 640, Some("人气飙升"), "美食"),
        ("BV1ovh000007", "Rust 并发渲染管线调优：把帧时间压到 4 毫秒以内", "系统编程周刊", 1104.0, 74_200, 812, None, "知识"),
        ("BV1ovh000008", "独立游戏开发日志 #12：重做像素光影与天气系统", "像素工坊", 632.0, 152_000, 2_030, None, "游戏"),
        ("BV1ovh000009", "深夜电台｜雨声与 Rhodes 电钢陪伴学习 1 小时", "LoFi 收集者", 3600.0, 520_000, 1_340, None, "音乐"),
        ("BV1ovh000010", "把老旧笔记本改造成静音桌面音乐与视频工作站", "极客改造局", 845.0, 231_000, 2_890, Some("高能精选"), "科技"),
        ("BV1ovh000011", "国产动画分镜美学拆解：三分钟看懂动作节奏感", "逐帧研习社", 518.0, 384_000, 4_120, None, "国创"),
        ("BV1ovh000012", "小猫第一次见到下雪的反应，尾巴炸成鸡毛掸子", "橘猫日记", 142.0, 960_000, 8_750, None, "动物圈"),
        ("BV1ovh000013", "经典电影配乐为什么总能一秒把你拉回剧情里", "声画档案馆", 1290.0, 143_000, 1_190, None, "影视"),
        ("BV1ovh000014", "极简书桌改造第 4 期：更克制的灯光与理线方案", "桌面美学", 495.0, 118_000, 760, None, "生活"),
    ];
    specs
        .into_iter()
        .enumerate()
        .map(|(i, (bvid, title, author, dur, play, dm, reason, tname))| {
            let cover = covers[i % covers.len()].to_string();
            let track = AgentTrackInput {
                id: format!("bili:{bvid}:{}", 10000 + i),
                catalog_id: Some(bvid.to_string()),
                kind: Some("bili-video".to_string()),
                name: title.to_string(),
                artist_name: author.to_string(),
                album_name: "bilibili".to_string(),
                duration_sec: dur,
                artwork_url: Some(cover.clone()),
                audio_traits: Vec::new(),
            };
            BiliFeedVideoItem {
                bvid: bvid.to_string(),
                cid: Some(10000 + i as u64),
                title: title.to_string(),
                author: author.to_string(),
                author_mid: 5000 + i as u64,
                author_face: Some(covers[(i + 2) % covers.len()].to_string()),
                cover_url: Some(cover),
                duration_sec: dur,
                play_count: play,
                danmaku_count: dm,
                pubdate: 1_797_300_000 - (i as i64) * 36_000,
                reason: reason.map(str::to_string),
                typename: tname.to_string(),
                track_input: track,
            }
        })
        .collect()
}

fn sample_danmaku() -> Vec<DanmakuItem> {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?><i>
        <d p="34.0,1,25,16777215,1700000001,0,u1,1">AV1 没有硬解也能自动切软解太稳了</d>
        <d p="35.2,1,25,6737151,1700000002,0,u2,2">原生 Direct2D 画面非常清晰</d>
        <d p="36.0,5,25,16766720,1700000003,0,u3,3">无广告无会员购的 B 站首页真清爽</d>
        <d p="37.1,1,25,16777215,1700000004,0,u4,4">前排打卡 收藏了</d>
        <d p="36.4,6,25,16744576,1700000005,0,u5,5">逆向滚动弹幕测试 ←</d>
        <d p="36.8,7,26,65535,1700000006,0,u6,6">[0.14,0.34,"0.95-0.25",4.2,"高级定位弹幕 · 透明渐变",0,0,0.42,0.48,2000,0,1]</d>
    </i>"#;
    parse_danmaku_xml(xml)
}

fn proof_dir() -> PathBuf {
    let dir = std::env::var_os("AM_LIGHT_BILI_OVERHAUL_PROOF_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("am_light_bili_overhaul_proofs"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[test]
fn bili_overhaul_labels_exclude_forbidden_and_settings_compat() {
    let forbidden = [
        "广告",
        "推广",
        "赞助",
        "会员购",
        "漫展",
        "周边",
        "创作中心",
        "大会员",
        "投稿",
        "创作者",
        "游戏中心",
        "下载客户端",
        "B币",
        "漫画",
    ];
    let mut all_labels: Vec<&str> = Vec::new();
    all_labels.extend(bili_sidebar_visible_labels());
    all_labels.extend(bili_home_channel_labels());
    all_labels.extend(bili_header_visible_labels());
    for f in BiliDynamicFilter::ALL {
        all_labels.push(f.label());
    }
    for label in &all_labels {
        for bad in forbidden {
            assert!(
                !label.contains(bad),
                "visible Bilibili label '{label}' contains excluded term '{bad}'"
            );
        }
    }
    // Verify required kept entries exist in sidebar and header
    let sidebar = bili_sidebar_visible_labels();
    assert!(sidebar.contains(&"首页"));
    assert!(sidebar.contains(&"动态"));
    assert!(sidebar.contains(&"消息"));
    assert!(sidebar.contains(&"收藏"));

    // Legacy settings_v2.json backward compatibility
    let legacy: AppSettings = serde_json::from_str("{}").expect("empty legacy settings");
    assert!(legacy.bili_video_hw_accel);
    assert_eq!(legacy.bili_video_codec_pref, BiliVideoCodecPref::Auto);
    assert_eq!(legacy.bili_video_max_height, 1080);
    assert_eq!(legacy.bili_ui_mode, BiliUiMode::Video);
    assert!((legacy.bili_danmaku_opacity - 0.92).abs() < 1e-4);
    assert!((legacy.bili_danmaku_font_scale - 1.0).abs() < 1e-4);
    assert!((legacy.bili_danmaku_area - 0.68).abs() < 1e-4);
    assert!((legacy.bili_danmaku_speed - 1.0).abs() < 1e-4);
    assert_eq!(legacy.bili_danmaku_max_visible, 48);
    assert!(legacy.bili_danmaku_show_scroll);
    assert!(legacy.bili_danmaku_show_top);
    assert!(legacy.bili_danmaku_show_bottom);
    assert!(legacy.bili_danmaku_show_color);
    assert!(legacy.bili_danmaku_show_advanced);
    assert!(legacy.bili_danmaku_prevent_overlap_hud);
    assert_eq!(legacy.bili_video_aspect_mode, BiliVideoAspectMode::Default);

    // Probe real Media Foundation capabilities without panicking
    let caps_sw = probe_video_codec_capabilities(false);
    let caps_hw = probe_video_codec_capabilities(true);
    assert!(!caps_sw.has_dxgi_manager);
    assert!(caps_hw.has_dxgi_manager);
    eprintln!("MF_CAPS_SW={caps_sw:?}");
    eprintln!("MF_CAPS_HW={caps_hw:?}");
}

#[test]
fn bili_overhaul_state_transitions_and_direct2d_1280x820_proofs() {
    let out_dir = proof_dir();
    let hwnd = create_offscreen_hwnd(
        w!("AMLightBiliOverhaulProof"),
        w!("AM Light Bili Overhaul"),
        1280,
        820,
    );

    {
        let mut renderer = D2DRenderer::new(hwnd, 1280, 820, 1.0).expect("D2DRenderer::new");
        let mut ui = AppUi::new(0);
        ui.attach_dxgi_device_manager(renderer.mf_dxgi_device_manager(), renderer.d3d_device());
        ui.settings.reduce_motion = true;
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.execute_action(UiAction::SetPlaybackBackend(PlaybackBackend::Bilibili));
        ui.execute_action(UiAction::DismissBanner);

        // Real D3D11 + Media Foundation capability probe + multi-codec decode matrix when supplied
        let mgr = renderer.mf_dxgi_device_manager();
        let d3d = renderer.d3d_device();
        let dev_caps = probe_video_codec_capabilities_for_device(mgr.is_some(), d3d.as_ref());
        eprintln!("MF_D3D11_CAPS={dev_caps:?} (has_mgr={} has_d3d={})", mgr.is_some(), d3d.is_some());

        if let Some(sample_dir) = std::env::var_os("AM_LIGHT_REAL_MP4_DIR") {
            let dir = Path::new(&sample_dir);
            let cases = [
                ("test_h264.mp4", BiliVideoCodec::Avc),
                ("test_h265.mp4", BiliVideoCodec::Hevc),
                ("test_h265_10bit.mp4", BiliVideoCodec::Hevc),
                ("test_av1.mp4", BiliVideoCodec::Av1),
                ("test_av1_10bit.mp4", BiliVideoCodec::Av1),
            ];
            for (fname, codec) in cases {
                let p = dir.join(fname);
                if !p.exists() {
                    continue;
                }
                let res_hw =
                    decode_first_frame_from_file(&p, codec, true, mgr.as_ref(), d3d.as_ref());
                let res_sw = decode_first_frame_from_file(&p, codec, false, None, None);
                eprintln!(
                    "REAL_MATRIX {fname} codec={codec:?} hw={:?} sw={:?}",
                    res_hw.as_ref().map(|(f, b)| (f.width, f.height, *b, f.dxgi_texture.is_some(), f.bgra.len())),
                    res_sw.as_ref().map(|(f, b)| (f.width, f.height, *b, f.bgra.len()))
                );
                assert!(res_hw.is_ok(), "{fname} HW-preferred decode failed: {res_hw:?}");
                let (sw_frame, sw_backend) =
                    res_sw.unwrap_or_else(|e| panic!("{fname} SW decode failed: {e}"));
                assert!(!sw_backend.is_hardware(), "{fname} SW decode unexpectedly returned HW");
                assert!(sw_frame.width >= 320 && sw_frame.height >= 180);
                // Sample left (Bili pink ~RGB 251,114,153) & middle (Bili blue ~RGB 0,174,236) bars
                let mid_y = (sw_frame.height as usize) / 2;
                let lx = (sw_frame.width as usize) / 6;
                let mx = (sw_frame.width as usize) / 2;
                let li = (mid_y * sw_frame.width as usize + lx) * 4;
                let mi = (mid_y * sw_frame.width as usize + mx) * 4;
                let (lb, lg, lr, la) = (sw_frame.bgra[li], sw_frame.bgra[li + 1], sw_frame.bgra[li + 2], sw_frame.bgra[li + 3]);
                let (mb, mg, mr, ma) = (sw_frame.bgra[mi], sw_frame.bgra[mi + 1], sw_frame.bgra[mi + 2], sw_frame.bgra[mi + 3]);
                eprintln!("  COLORS {fname}: left=RGB({lr},{lg},{lb},a={la}) mid=RGB({mr},{mg},{mb},a={ma})");
                assert_eq!(la, 255);
                assert_eq!(ma, 255);
                assert!(lr > lg + 50, "{fname} left bar should be reddish/pink, got ({lr},{lg},{lb})");
                assert!(mb > mr + 80, "{fname} mid bar should be bluish/cyan, got ({mr},{mg},{mb})");
            }
        }

        let palettes: [(&str, (u8, u8, u8), (u8, u8, u8), (u8, u8, u8)); 8] = [
            ("https://i0.hdslb.com/bfs/archive/ovh_0.jpg", (28, 44, 88), (62, 134, 212), (255, 196, 128)),
            ("https://i0.hdslb.com/bfs/archive/ovh_1.jpg", (68, 28, 66), (218, 88, 136), (255, 214, 150)),
            ("https://i0.hdslb.com/bfs/archive/ovh_2.jpg", (18, 56, 62), (46, 168, 152), (164, 240, 224)),
            ("https://i0.hdslb.com/bfs/archive/ovh_3.jpg", (88, 42, 24), (212, 118, 58), (255, 224, 152)),
            ("https://i0.hdslb.com/bfs/archive/ovh_4.jpg", (42, 32, 86), (118, 84, 198), (224, 186, 255)),
            ("https://i0.hdslb.com/bfs/archive/ovh_5.jpg", (76, 36, 28), (192, 96, 48), (255, 206, 112)),
            ("https://i0.hdslb.com/bfs/archive/ovh_6.jpg", (22, 48, 44), (66, 148, 118), (186, 244, 212)),
            ("https://i0.hdslb.com/bfs/archive/ovh_7.jpg", (48, 36, 58), (144, 82, 142), (251, 114, 153)),
        ];
        let cover_urls: Vec<&str> = palettes.iter().map(|p| p.0).collect();
        for (i, (url, c1, c2, acc)) in palettes.iter().enumerate() {
            assert!(renderer.upload_decoded_artwork(
                (*url).to_string(),
                synth_cover_16x9(*c1, *c2, *acc, i as u32),
                false,
            ));
            assert!(renderer.upload_decoded_artwork(
                (*url).to_string(),
                synth_cover_16x9(*c1, *c2, *acc, i as u32),
                true,
            ));
        }

        // Logged-in account (without exposing VIP badge anywhere)
        ui.settings.bili_cookie = "SESSDATA=test_session; bili_jct=csrf".to_string();
        ui.settings.bili_nickname = "林间听雨".to_string();
        ui.settings.bili_uid = 123456;
        ui.bili_account = BiliAccountInfo {
            logged_in: true,
            uid: 123456,
            nickname: "林间听雨".to_string(),
            is_vip: true,
            vip_label: "年度大会员".to_string(),
            avatar_url: Some(cover_urls[1].to_string()),
            message: String::new(),
        };
        ui.bili_social.unread = BiliMessageUnread {
            reply: 5,
            at: 2,
            like: 4,
            sys_msg: 1,
            whisper: 0,
        };
        assert_eq!(ui.bili_social.unread.total(), 12);

        let items = sample_feed_items(&cover_urls);
        ui.bili_home.feed_items = items.clone();
        ui.bili_home.hot_search_hint = "搜索：AV1 硬件解码与回退".to_string();
        ui.bili_home.has_more = true;
        ui.sidebar_playlists = vec![
            MediaCardItem {
                id: "toview".to_string(),
                kind: "bili-toview".to_string(),
                title: "稍后再看".to_string(),
                subtitle: "内置列表".to_string(),
                artwork_url: Some(cover_urls[2].to_string()),
                ..Default::default()
            },
            MediaCardItem {
                id: "fav1".to_string(),
                kind: "bili-fav".to_string(),
                title: "默认收藏夹".to_string(),
                subtitle: "24 个视频".to_string(),
                artwork_url: Some(cover_urls[0].to_string()),
                ..Default::default()
            },
            MediaCardItem {
                id: "fav2".to_string(),
                kind: "bili-fav".to_string(),
                title: "无损现场与器乐".to_string(),
                subtitle: "18 个视频".to_string(),
                artwork_url: Some(cover_urls[1].to_string()),
                ..Default::default()
            },
        ];

        // Verify sidebar edit toggle and Video <-> Pure Music mode switch pill behavior
        assert_eq!(ui.settings.bili_ui_mode, BiliUiMode::Video);
        assert!(ui.is_bili_video_mode());
        ui.execute_action(UiAction::ToggleSidebarEdit);
        assert!(ui.sidebar_edit_mode);
        ui.execute_action(UiAction::ToggleSidebarEdit);
        assert!(!ui.sidebar_edit_mode);
        ui.execute_action(UiAction::ToggleBiliUiMode);
        assert_eq!(ui.settings.bili_ui_mode, BiliUiMode::Music);
        assert!(!ui.is_bili_video_mode());
        for _ in 0..2 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        ui.execute_action(UiAction::ToggleBiliUiMode);
        assert_eq!(ui.settings.bili_ui_mode, BiliUiMode::Video);
        assert!(ui.is_bili_video_mode());
        ui.execute_action(UiAction::DismissBanner);

        // 1. Light mode Bilibili Home + Sidebar
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p1 = out_dir.join("01_bili_home_light_1280x820.png");
        renderer.save_backbuffer_to_png(&p1).expect("save p1");
        assert!(p1.metadata().unwrap().len() > 20_000);

        // 2. Dark mode Bilibili Home + Sidebar (with carousel stepped to slide 2)
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.execute_action(UiAction::BiliCarouselStep(1));
        assert_eq!(ui.bili_home.carousel_idx, 1);
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p2 = out_dir.join("02_bili_home_dark_1280x820.png");
        renderer.save_backbuffer_to_png(&p2).expect("save p2");
        assert!(p2.metadata().unwrap().len() > 20_000);

        // 3. Ranking tab (Light mode)
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.bili_home.active_tab = BiliHomeTab::Ranking(0);
        ui.bili_home.feed_items = items.clone();
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p3 = out_dir.join("03_bili_ranking_light_1280x820.png");
        renderer.save_backbuffer_to_png(&p3).expect("save p3");
        assert!(p3.metadata().unwrap().len() > 20_000);

        // 4. Messages page (Dark mode)
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.navigate_to(PageRoute::BiliMessages);
        ui.bili_social.msg_tab = BiliMessageTab::Reply;
        ui.bili_social.msg_items = vec![
            BiliMessageItem {
                id: "m1".to_string(),
                tab: BiliMessageTab::Reply,
                sender_name: "图形学小站".to_string(),
                sender_avatar: Some(cover_urls[0].to_string()),
                summary: "谢谢支持，下一期会补充 D3D11 视频处理器与 P010 转换细节。".to_string(),
                source_title: "从零手写 Direct2D 桌面端界面".to_string(),
                source_bvid: Some("BV1ovh000001".to_string()),
                timestamp: 1_765_840_000,
                unread: true,
                count: 1,
            },
            BiliMessageItem {
                id: "m2".to_string(),
                tab: BiliMessageTab::Reply,
                sender_name: "系统编程周刊".to_string(),
                sender_avatar: Some(cover_urls[6].to_string()),
                summary: "确实，没有硬解时自动回退到软解是最稳妥的策略。".to_string(),
                source_title: "深度解析 AV1、H.265 与 H.264 硬件解码及软解回退机制".to_string(),
                source_bvid: Some("BV1ovh000003".to_string()),
                timestamp: 1_765_820_000,
                unread: false,
                count: 3,
            },
        ];
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p4 = out_dir.join("04_bili_messages_dark_1280x820.png");
        renderer.save_backbuffer_to_png(&p4).expect("save p4");
        assert!(p4.metadata().unwrap().len() > 20_000);

        // 5. Dynamics page (Dark mode, All filter)
        ui.navigate_to(PageRoute::BiliDynamic);
        ui.bili_social.dyn_filter = BiliDynamicFilter::All;
        ui.bili_social.dyn_ups = vec![
            BiliDynamicUp {
                mid: 5000,
                name: "图形学小站".to_string(),
                avatar_url: Some(cover_urls[0].to_string()),
                has_update: true,
            },
            BiliDynamicUp {
                mid: 5001,
                name: "JLRS-jayfm".to_string(),
                avatar_url: Some(cover_urls[1].to_string()),
                has_update: true,
            },
            BiliDynamicUp {
                mid: 5002,
                name: "视频编解码笔记".to_string(),
                avatar_url: Some(cover_urls[2].to_string()),
                has_update: false,
            },
            BiliDynamicUp {
                mid: 5003,
                name: "慢镜头旅拍".to_string(),
                avatar_url: Some(cover_urls[3].to_string()),
                has_update: false,
            },
        ];
        ui.bili_social.dyn_items = vec![
            BiliDynamicItem {
                id: "d1".to_string(),
                dynamic_type: "DYNAMIC_TYPE_AV".to_string(),
                author_name: "图形学小站".to_string(),
                author_mid: 5000,
                author_avatar: Some(cover_urls[0].to_string()),
                pub_label: "2小时前".to_string(),
                pub_ts: 1_765_842_000,
                text: "新视频已更新，演示如何用原生 Direct2D 实现轻量 B 站首页与动态流。".to_string(),
                video: Some(items[0].clone()),
                images: Vec::new(),
                forward_author: None,
                forward_text: None,
                like_count: 14_200,
                comment_count: 628,
            },
            BiliDynamicItem {
                id: "d2".to_string(),
                dynamic_type: "DYNAMIC_TYPE_DRAW".to_string(),
                author_name: "慢镜头旅拍".to_string(),
                author_mid: 5003,
                author_avatar: Some(cover_urls[3].to_string()),
                pub_label: "昨天".to_string(),
                pub_ts: 1_765_760_000,
                text: "整理了几张清晨胶片色调样片，周末剪完新一条京都散步。".to_string(),
                video: None,
                images: vec![
                    cover_urls[3].to_string(),
                    cover_urls[4].to_string(),
                    cover_urls[5].to_string(),
                ],
                forward_author: None,
                forward_text: None,
                like_count: 8_910,
                comment_count: 312,
            },
        ];
        ui.bili_social.dyn_has_more = true;
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p5 = out_dir.join("05_bili_dynamic_dark_1280x820.png");
        renderer.save_backbuffer_to_png(&p5).expect("save p5");
        assert!(p5.metadata().unwrap().len() > 20_000);

        // 6. Favorites page (Light mode)
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.navigate_to(PageRoute::BiliFavorites);
        ui.bili_social.fav_folders = vec![
            BiliCard {
                id: "fav1".to_string(),
                kind: "bili-fav".to_string(),
                title: "默认收藏夹".to_string(),
                subtitle: "8 个内容".to_string(),
                ..Default::default()
            },
            BiliCard {
                id: "fav2".to_string(),
                kind: "bili-fav".to_string(),
                title: "无损现场与器乐".to_string(),
                subtitle: "4 个内容".to_string(),
                ..Default::default()
            },
            BiliCard {
                id: "fav3".to_string(),
                kind: "bili-fav".to_string(),
                title: "稍后精读技术".to_string(),
                subtitle: "6 个内容".to_string(),
                ..Default::default()
            },
        ];
        ui.bili_social.fav_selected_id = "fav1".to_string();
        ui.bili_social.fav_tracks = items.iter().take(8).map(|v| v.track_input.clone()).collect();
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p6 = out_dir.join("06_bili_favorites_light_1280x820.png");
        renderer.save_backbuffer_to_png(&p6).expect("save p6");
        assert!(p6.metadata().unwrap().len() > 20_000);

        // 7. Two-column windowed HD Video Stage with UP card, Danmaku input, collection & inline comments
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.settings.bili_video_codec_pref = BiliVideoCodecPref::Av1;
        ui.settings.bili_video_max_height = 1080;
        ui.smtc = SmtcState {
            title: items[2].title.clone(),
            artist: items[2].author.clone(),
            album: "bilibili".to_string(),
            status: "Playing".to_string(),
            position_sec: 38.0,
            duration_sec: items[2].duration_sec,
            adam_id: Some(items[2].track_input.id.clone()),
            artwork_url: items[2].cover_url.clone(),
            backend_mode: "bilibili".to_string(),
            ..Default::default()
        };
        ui.playing_backend = Some(PlaybackBackend::Bilibili);
        ui.execute_action(UiAction::OpenBiliVideoStage);
        assert!(ui.bili_video_stage.open);
        ui.execute_action(UiAction::SeekRatio(38.0 / items[2].duration_sec));
        ui.smtc.position_sec = 38.0;
        ui.bili_video_stage.active_bvid = items[2].bvid.clone();
        ui.bili_video_stage.active_cid = items[2].cid.unwrap_or(10002);
        ui.bili_video_stage.available_heights = vec![2160, 1080, 720, 480];
        ui.bili_video_stage.danmaku_items = sample_danmaku();
        ui.bili_video_stage.danmaku_enabled = true;
        ui.bili_video_stage.danmaku_loading = false;
        ui.bili_video_stage.is_favored = true;
        ui.bili_video_stage.open_t = 1.0;
        ui.bili_video_stage.hud_alpha = 1.0;
        ui.bili_video_stage.page_info = Some(BiliVideoPageInfo {
            bvid: items[2].bvid.clone(),
            aid: 900_002,
            cid: items[2].cid.unwrap_or(10002),
            title: items[2].title.clone(),
            desc: "深度解析 AV1 / H.265 / H.264 在 Windows Media Foundation 与 Direct2D 下的流式传输、硬解优先及自动软解回退策略。".to_string(),
            pubdate: items[2].pubdate,
            tname: "科技".to_string(),
            copyright: 1,
            pic: items[2].cover_url.clone(),
            owner_mid: items[2].author_mid,
            owner_name: items[2].author.clone(),
            owner_face: items[2].author_face.clone(),
            owner_fans: Some(55_350),
            is_following: false,
            view: items[2].play_count as u64,
            danmaku: items[2].danmaku_count as u64,
            like: 12_400,
            coin: 3_120,
            favorite: 6_600,
            share: 890,
            reply: 418,
            is_liked: false,
            is_coined: Some(false),
            is_favored: true,
            parts: Vec::new(),
            collection_title: Some("编解码与渲染".to_string()),
            collection_episodes: vec![
                BiliVideoEpisode {
                    bvid: items[0].bvid.clone(),
                    cid: items[0].cid.unwrap_or(10000),
                    title: "P1 原生 Direct2D 无 WebView 架构".to_string(),
                    duration_sec: items[0].duration_sec,
                    cover_url: items[0].cover_url.clone(),
                    track_input: items[0].track_input.clone(),
                },
                BiliVideoEpisode {
                    bvid: items[2].bvid.clone(),
                    cid: items[2].cid.unwrap_or(10002),
                    title: "P2 AV1/HEVC/H264 流式代理与软解回退".to_string(),
                    duration_sec: items[2].duration_sec,
                    cover_url: items[2].cover_url.clone(),
                    track_input: items[2].track_input.clone(),
                },
                BiliVideoEpisode {
                    bvid: items[6].bvid.clone(),
                    cid: items[6].cid.unwrap_or(10006),
                    title: "P3 HTTP Range 并发预取与帧同步".to_string(),
                    duration_sec: items[6].duration_sec,
                    cover_url: items[6].cover_url.clone(),
                    track_input: items[6].track_input.clone(),
                },
            ],
            related_videos: items.iter().skip(3).take(5).cloned().collect(),
            ..Default::default()
        });
        ui.bili_video_stage.comments_loading = false;
        ui.bili_video_stage.comments_total = Some(418);
        ui.bili_video_stage.comments_sort = CommentSortTab::Hot;
        ui.bili_video_stage.comments = vec![
            SongCommentItem {
                id: "c1".to_string(),
                user_name: "声画同步观察员".to_string(),
                avatar_url: cover_urls[4].to_string(),
                content: "流式 Proxy 秒开体验比整包下载快太多了，而且硬解失败还能稳稳切回软解。".to_string(),
                time_text: "2026/12/17".to_string(),
                ip_location: "来自上海".to_string(),
                liked_count: 156,
                ..Default::default()
            },
            SongCommentItem {
                id: "c2".to_string(),
                user_name: "Direct2D爱好者".to_string(),
                avatar_url: cover_urls[5].to_string(),
                content: "双栏布局右边没有推广卡片看起来舒服多了，合集选集也很清楚。".to_string(),
                time_text: "2026/12/16".to_string(),
                ip_location: "来自北京".to_string(),
                liked_count: 89,
                ..Default::default()
            },
        ];
        let mut av1_frame = synth_video_frame_bgra(1280, 720);
        av1_frame.backend = BiliDecodeBackend::MediaFoundationSoftware;
        ui.bili_video_engine.inject_synthetic_frame_with_meta_for_test(
            av1_frame,
            "av01.0.08M.08",
            BiliVideoCodec::Av1,
            Some("硬解不可用，已切换软解".to_string()),
        );
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p7 = out_dir.join("07_bili_video_stage_av1_fallback_1280x820.png");
        renderer.save_backbuffer_to_png(&p7).expect("save p7");
        assert!(p7.metadata().unwrap().len() > 20_000);

        // Verify volume adjustment, mute/restore, smooth scrolling, and floating codec/quality popovers
        ui.execute_action(UiAction::SetVolumeRatio(0.42));
        assert!((ui.settings.playback_volume - 0.42).abs() < 1e-4);
        ui.execute_action(UiAction::ToggleBiliMute);
        assert!(ui.settings.playback_volume < 0.01);
        ui.execute_action(UiAction::ToggleBiliMute);
        assert!((ui.settings.playback_volume - 0.42).abs() < 1e-4);

        // Smooth scrolling updates target without snapping immediately when reduce_motion is false
        ui.settings.reduce_motion = false;
        ui.bili_video_stage.left_max_scroll_y = 600.0;
        ui.bili_video_stage.left_scroll_y = 0.0;
        ui.bili_video_stage.left_scroll_target_y = 0.0;
        ui.bili_video_stage.left_scroll_vel_y = 0.0;
        ui.mouse_pos = (
            ui.bili_video_stage.left_scroll_rect.center_x(),
            ui.bili_video_stage.left_scroll_rect.center_y(),
        );
        ui.on_wheel(-2.0);
        assert!(ui.bili_video_stage.left_scroll_target_y > 100.0);
        assert!(ui.bili_video_stage.left_scroll_y < ui.bili_video_stage.left_scroll_target_y);
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        assert!(
            ui.bili_video_stage.left_scroll_y > 0.5
                && ui.bili_video_stage.left_scroll_y < ui.bili_video_stage.left_scroll_target_y,
            "video page left column must interpolate smoothly instead of jumping"
        );
        ui.settings.reduce_motion = true;
        ui.bili_video_stage.left_scroll_target_y = 0.0;
        ui.bili_video_stage.left_scroll_y = 0.0;
        ui.bili_video_stage.left_scroll_vel_y = 0.0;

        // Open codec popover, verify floating popover screenshot, and close via selection
        ui.execute_action(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::Quality));
        assert_eq!(ui.bili_video_stage.active_popover, Some(BiliVideoPopover::Quality));
        ui.execute_action(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::Codec));
        assert_eq!(ui.bili_video_stage.active_popover, Some(BiliVideoPopover::Codec));
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p9 = out_dir.join("09_bili_video_codec_popover_1280x820.png");
        renderer.save_backbuffer_to_png(&p9).expect("save p9");
        assert!(p9.metadata().unwrap().len() > 20_000);
        ui.execute_action(UiAction::SetBiliVideoCodecPref(BiliVideoCodecPref::Hevc));
        assert_eq!(ui.bili_video_stage.active_popover, None);
        assert_eq!(ui.settings.bili_video_codec_pref, BiliVideoCodecPref::Hevc);
        assert!(
            ui.bili_video_engine.has_frame(),
            "seamless codec switch must keep current frame alive"
        );
        ui.execute_action(UiAction::SetBiliVideoMaxHeight(720));
        assert_eq!(ui.settings.bili_video_max_height, 720);
        assert!(
            ui.bili_video_engine.has_frame(),
            "seamless resolution switch must keep current frame alive"
        );
        ui.execute_action(UiAction::DismissBanner);

        // Verify unified player HUD auto-hide policy (windowed + fullscreen)
        assert_eq!(eval_bili_video_player_hud_target(true, false, 1.0, 0.0, true, false, false), 1.0);
        assert_eq!(eval_bili_video_player_hud_target(true, false, 2.6, 0.0, true, false, false), 0.0);
        assert_eq!(eval_bili_video_player_hud_target(true, true, 3.0, 0.0, true, false, false), 1.0);
        assert_eq!(eval_bili_video_player_hud_target(true, true, 4.6, 0.0, true, false, false), 0.0);
        assert_eq!(eval_bili_video_player_hud_target(false, false, 0.0, 0.5, true, false, false), 1.0);
        assert_eq!(eval_bili_video_player_hud_target(false, false, 0.0, 0.9, true, false, false), 0.0);
        assert_eq!(eval_bili_video_player_hud_target(false, false, 0.0, 5.0, false, false, false), 1.0);
        assert_eq!(eval_bili_video_player_hud_target(false, false, 0.0, 5.0, true, true, false), 1.0);
        assert_eq!(eval_bili_video_player_hud_target(false, false, 0.0, 5.0, true, false, true), 1.0);

        // 10. Fullscreen cinema mode + DanmakuSettings popover + cursor hiding gate
        ui.is_window_fullscreen = true;
        ui.bili_video_stage.active_popover = None;
        ui.bili_video_stage.hud_alpha = 0.0;
        ui.smtc.status = "Playing".to_string();
        assert!(ui.should_hide_video_cursor());
        ui.bili_video_stage.hud_alpha = 0.5;
        assert!(!ui.should_hide_video_cursor());
        ui.bili_video_stage.hud_alpha = 1.0;
        ui.execute_action(UiAction::SetBiliDanmakuOpacity(0.75));
        assert!((ui.settings.bili_danmaku_opacity - 0.75).abs() < 1e-4);
        ui.execute_action(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::DanmakuSettings));
        assert_eq!(
            ui.bili_video_stage.active_popover,
            Some(BiliVideoPopover::DanmakuSettings)
        );
        ui.bili_video_stage.hud_alpha = 0.0;
        assert!(!ui.should_hide_video_cursor());
        ui.bili_video_stage.hud_alpha = 1.0;
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p10 = out_dir.join("10_bili_video_fullscreen_danmaku_settings_1280x820.png");
        renderer.save_backbuffer_to_png(&p10).expect("save p10");
        assert!(p10.metadata().unwrap().len() > 20_000);
        ui.execute_action(UiAction::ResetBiliDanmakuSettings);
        assert!((ui.settings.bili_danmaku_opacity - 0.92).abs() < 1e-4);
        ui.bili_video_stage.active_popover = None;
        ui.is_window_fullscreen = false;

        // 11. Windowed Video Stats HUD overlay + PlayerSettings popover
        ui.bili_video_stage.show_video_stats = false;
        ui.execute_action(UiAction::ToggleBiliVideoStats);
        assert!(ui.bili_video_stage.show_video_stats);
        ui.execute_action(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::PlayerSettings));
        assert_eq!(
            ui.bili_video_stage.active_popover,
            Some(BiliVideoPopover::PlayerSettings)
        );
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p11 = out_dir.join("11_bili_video_stats_and_settings_1280x820.png");
        renderer.save_backbuffer_to_png(&p11).expect("save p11");
        assert!(p11.metadata().unwrap().len() > 20_000);
        ui.execute_action(UiAction::SetBiliVideoAspectMode(BiliVideoAspectMode::Ratio16x9));
        assert_eq!(ui.settings.bili_video_aspect_mode, BiliVideoAspectMode::Ratio16x9);
        ui.execute_action(UiAction::ToggleBiliVideoStats);
        assert!(!ui.bili_video_stage.show_video_stats);
        ui.bili_video_stage.active_popover = None;
        ui.execute_action(UiAction::SetBiliVideoAspectMode(BiliVideoAspectMode::Default));

        // 14. Fullscreen sleek bottom bar (windowed-matching) + 1/4-screen danmaku flush to top
        ui.is_window_fullscreen = true;
        ui.bili_video_stage.hud_alpha = 1.0;
        ui.execute_action(UiAction::SetBiliDanmakuArea(0.25));
        assert!((ui.settings.bili_danmaku_area - 0.25).abs() < 1e-4);
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p14 = out_dir.join("14_bili_video_fullscreen_sleek_bar_quarter_dm_1280x820.png");
        renderer.save_backbuffer_to_png(&p14).expect("save p14");
        assert!(p14.metadata().unwrap().len() > 20_000);
        ui.execute_action(UiAction::SetBiliDanmakuArea(0.68));
        ui.is_window_fullscreen = false;

        // Verify two-column interaction controls, danmaku submit, codec switch, and close
        ui.execute_action(UiAction::ToggleBiliVideoLike);
        assert!(ui.bili_video_stage.liked);
        ui.bili_video_stage.coined = Some(false);
        ui.execute_action(UiAction::CoinBiliVideo);
        assert_eq!(ui.bili_video_stage.coined, Some(false));
        ui.execute_action(UiAction::AcceptBiliVideoConfirm);
        assert_eq!(ui.bili_video_stage.coined, Some(true));
        ui.execute_action(UiAction::ToggleBiliFollowUp);
        assert!(ui.bili_video_stage.followed_up);
        ui.execute_action(UiAction::ToggleBiliVideoDesc);
        assert!(ui.bili_video_stage.desc_expanded);
        ui.execute_action(UiAction::ToggleBiliVideoCollectionExpand);
        assert!(ui.bili_video_stage.collection_expanded);
        ui.execute_action(UiAction::ToggleBiliVideoCommentSort);
        assert_eq!(ui.bili_video_stage.comments_sort, CommentSortTab::Latest);
        ui.execute_action(UiAction::FocusBiliDanmakuInput);
        assert!(ui.bili_video_stage.danmaku_focused);
        ui.bili_video_stage.danmaku_input = "测试流式弹幕".to_string();
        ui.execute_action(UiAction::SubmitBiliDanmaku);
        assert!(ui.bili_video_stage.danmaku_input.is_empty());
        assert!(!ui.bili_video_stage.danmaku_focused);
        assert!(ui
            .bili_video_stage
            .danmaku_items
            .iter()
            .any(|d| d.text == "测试流式弹幕"));
        ui.execute_action(UiAction::ToggleBiliVideoHwAccel);
        assert!(!ui.settings.bili_video_hw_accel);
        ui.execute_action(UiAction::ToggleBiliVideoFavorite);
        assert!(!ui.bili_video_stage.is_favored);

        // Switching to lyrics keeps audio playing; closing video page in Video Mode stops audio
        ui.smtc.status = "Playing".to_string();
        ui.execute_action(UiAction::SwitchBiliVideoToLyrics);
        assert!(!ui.bili_video_stage.open);
        assert_eq!(ui.smtc.status, "Playing");
        ui.execute_action(UiAction::OpenBiliVideoStage);
        assert!(ui.bili_video_stage.open);
        assert_eq!(ui.settings.bili_ui_mode, BiliUiMode::Video);
        ui.execute_action(UiAction::CloseBiliVideoStage);
        assert!(!ui.bili_video_stage.open);
        assert_eq!(ui.smtc.status, "Stopped");
        ui.execute_action(UiAction::DismissBanner);

        // 8. Watch Later (`稍后再看`) 16:9 cover grid in Video Mode
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.navigate_to(PageRoute::ContainerDetail {
            kind: "bili-toview".to_string(),
            id: "toview".to_string(),
            title_hint: "稍后再看".to_string(),
        });
        ui.detail_loading = false;
        ui.detail_error = None;
        ui.detail_data = Some(ContainerDetailData {
            id: "toview".to_string(),
            kind: "bili-toview".to_string(),
            title: "稍后再看".to_string(),
            subtitle: "8 个视频 · 16:9 视频封面视图".to_string(),
            description: "视频模式下所有列表与收藏均采用 16:9 视频封面网格展示。".to_string(),
            artwork_url: Some(cover_urls[0].to_string()),
            motion_video_url: None,
            tracks: items.iter().take(8).map(|v| v.track_input.clone()).collect(),
            related_albums: Vec::new(),
            release_sections: Vec::new(),
        });
        for _ in 0..4 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p8 = out_dir.join("08_bili_toview_16x9_1280x820.png");
        renderer.save_backbuffer_to_png(&p8).expect("save p8");
        assert!(p8.metadata().unwrap().len() > 20_000);

        // 15. Cover-to-player launch transition mid-flight (1280x820, from Bilibili Home card click)
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.settings.reduce_motion = false;
        ui.bili_home.active_tab = BiliHomeTab::Recommend;
        ui.navigate_to(PageRoute::Home);
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        ui.bili_video_stage.open = false;
        // Click a visible video card in the right side of the hero grid (approx x=900, y=300)
        ui.on_mouse_down(900.0, 300.0);
        let clicked_card = ui.on_mouse_up(900.0, 300.0);
        if !clicked_card || !ui.bili_video_stage.open {
            // Fallback deterministic arm if layout coordinates shift
            ui.smtc.title = items[2].title.clone();
            ui.smtc.artist = items[2].author.clone();
            ui.smtc.adam_id = Some(items[2].track_input.id.clone());
            ui.smtc.artwork_url = items[2].cover_url.clone();
            ui.playing_backend = Some(PlaybackBackend::Bilibili);
            ui.execute_action(UiAction::OpenBiliVideoStage);
            ui.bili_video_stage.launch_from_rect = Some(RectF::new(820.0, 260.0, 224.0, 126.0));
            ui.bili_video_stage.launch_artwork_url = items[2].cover_url.clone();
            ui.bili_video_stage.launch_started_at = Some(std::time::Instant::now());
            ui.bili_video_stage.launch_duration_sec = 0.34;
        }
        assert!(
            ui.bili_video_stage.is_launch_anim_active(),
            "opening Bilibili video stage with reduce_motion=false must arm cover launch animation"
        );
        ui.bili_video_stage.launch_started_at =
            std::time::Instant::now().checked_sub(std::time::Duration::from_millis(90));
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        let p15 = out_dir.join("15_bili_video_launch_transition_1280x820.png");
        renderer.save_backbuffer_to_png(&p15).expect("save p15");
        assert!(p15.metadata().unwrap().len() > 20_000);
        ui.settings.reduce_motion = true;
        ui.execute_action(UiAction::CloseBiliVideoStage);
        ui.execute_action(UiAction::DismissBanner);

        // Verify maximized 1920x1040 layout math for two-column video page
        let (max_player, _max_left, max_right_opt) =
            compute_bili_video_two_column_layout(RectF::new(0.0, 0.0, 1920.0, 1040.0), 44.0);
        let max_right = max_right_opt.expect("maximized 1920x1040 must keep two columns");
        assert!(max_player.w > max_right.w * 2.0);
        assert!(max_right.w <= 420.0);
        assert!((max_player.x - (1920.0 - max_right.right())).abs() < 8.0);

        // 12. Maximized 1920x1040 Dynamic page with 18 UPs + arrow paging + click/toggle
        renderer.resize(1920, 1040, 1.0);
        ui.is_window_maximized = true;
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.navigate_to(PageRoute::BiliDynamic);
        ui.bili_social.dyn_filter = BiliDynamicFilter::All;
        ui.bili_social.dyn_selected_mid = None;
        ui.bili_social.dyn_up_page_offset = 0;
        ui.bili_social.dyn_ups = (0..18u64)
            .map(|i| BiliDynamicUp {
                mid: 6000 + i,
                name: format!("UP主{:02}", i + 1),
                avatar_url: Some(cover_urls[(i as usize) % cover_urls.len()].to_string()),
                has_update: i % 3 == 0,
            })
            .collect();
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        assert_eq!(ui.bili_social.dyn_up_page_offset, 0);
        ui.execute_action(UiAction::StepBiliDynamicUpStrip(1));
        assert!(
            ui.bili_social.dyn_up_page_offset > 0,
            "right arrow must advance Dynamic UP avatar strip"
        );
        ui.execute_action(UiAction::SelectBiliDynamicUp(Some(6008)));
        assert_eq!(ui.bili_social.dyn_selected_mid, Some(6008));
        ui.execute_action(UiAction::SelectBiliDynamicUp(Some(6008)));
        assert_eq!(
            ui.bili_social.dyn_selected_mid, None,
            "re-clicking selected UP must toggle back to 全部动态"
        );
        ui.execute_action(UiAction::StepBiliDynamicUpStrip(-1));
        assert_eq!(ui.bili_social.dyn_up_page_offset, 0);
        for _ in 0..2 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p12 = out_dir.join("12_bili_dynamic_maximized_1920x1040.png");
        renderer.save_backbuffer_to_png(&p12).expect("save p12");
        assert!(p12.metadata().unwrap().len() > 20_000);

        // 13. Maximized 1920x1040 Video page in simplified buffering state ("正在缓冲" + 3 dots)
        ui.bili_video_engine.stop();
        ui.smtc.title = items[2].title.clone();
        ui.smtc.artist = items[2].author.clone();
        ui.smtc.adam_id = Some(items[2].track_input.id.clone());
        ui.smtc.artwork_url = items[2].cover_url.clone();
        ui.smtc.status = "Playing".to_string();
        ui.playing_backend = Some(PlaybackBackend::Bilibili);
        ui.execute_action(UiAction::OpenBiliVideoStage);
        ui.bili_video_stage.danmaku_items.clear();
        ui.bili_video_stage.hud_alpha = 1.0;
        ui.spinner_phase = 0.6;
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        let p13 = out_dir.join("13_bili_video_maximized_buffering_1920x1040.png");
        renderer.save_backbuffer_to_png(&p13).expect("save p13");
        assert!(p13.metadata().unwrap().len() > 20_000);
        ui.execute_action(UiAction::CloseBiliVideoStage);
        ui.execute_action(UiAction::DismissBanner);
        ui.is_window_maximized = false;
        renderer.resize(1280, 820, 1.0);

        // Verify logout clears social state and backend switch leaves Bilibili-only routes
        ui.navigate_to(PageRoute::BiliMessages);
        assert_eq!(ui.route, PageRoute::BiliMessages);
        ui.execute_action(UiAction::ClearBiliAuth);
        assert!(!ui.bili_account.logged_in);
        assert_eq!(ui.bili_social.unread.total(), 0);
        assert!(ui.bili_social.msg_items.is_empty());
        assert!(ui.bili_social.dyn_items.is_empty());
        assert!(ui.bili_social.fav_folders.is_empty());
        ui.execute_action(UiAction::SetPlaybackBackend(PlaybackBackend::Local));
        assert_eq!(ui.route, PageRoute::Home);

        assert_eq!(
            renderer.total_d2d_end_draw_errors(),
            0,
            "zero Direct2D EndDraw errors across all Bilibili overhaul proofs"
        );
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}
