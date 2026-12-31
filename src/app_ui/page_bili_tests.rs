//! Offline tests for the Bilibili video page, home feed and favourites.

use super::*;
use crate::bilibili_api::{BiliFeedVideoItem, BiliVideoEpisode, BiliVideoPageInfo};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
};

const BVID: &str = "BV1xx411c7mD";

fn track(id: &str, name: &str) -> AgentTrackInput {
    AgentTrackInput {
        id: id.to_string(),
        catalog_id: Some(BVID.to_string()),
        kind: Some("bili-video".to_string()),
        name: name.to_string(),
        artist_name: "UP".to_string(),
        album_name: "合集".to_string(),
        duration_sec: 60.0,
        artwork_url: None,
        audio_traits: Vec::new(),
    }
}

fn episode(bvid: &str, cid: u64, title: &str) -> BiliVideoEpisode {
    BiliVideoEpisode {
        bvid: bvid.to_string(),
        cid,
        title: title.to_string(),
        duration_sec: 60.0,
        cover_url: None,
        track_input: track(&format!("bili:{bvid}:{cid}"), title),
    }
}

fn open_stage(ui: &mut AppUi, cid: u64) {
    ui.settings.language = AppLanguage::ZhCn;
    i18n::set_active_language(AppLanguage::ZhCn);
    ui.settings.reduce_motion = true;
    ui.settings.playback_backend = PlaybackBackend::Bilibili;
    ui.playing_backend = Some(PlaybackBackend::Bilibili);
    ui.smtc.title = "测试视频".to_string();
    ui.smtc.artist = "UP".to_string();
    ui.smtc.status = "Playing".to_string();
    ui.smtc.duration_sec = 60.0;
    ui.smtc.adam_id = Some(format!("bili:{BVID}:{cid}"));
    ui.smtc.backend_mode = "bilibili".to_string();
    ui.execute_action(UiAction::OpenBiliVideoStage);
    assert!(ui.bili_video_stage.open);
    assert_eq!(ui.bili_video_stage.active_bvid, BVID);
    assert_eq!(ui.bili_video_stage.active_cid, cid);
}

fn with_renderer_sized(
    phys_w: u32,
    phys_h: u32,
    dpi_scale: f32,
    f: impl FnOnce(&mut D2DRenderer),
) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            windows::core::w!("STATIC"),
            windows::core::w!("AMLightBiliPageTest"),
            WS_POPUP,
            0,
            0,
            phys_w as i32,
            phys_h as i32,
            None,
            None,
            None,
            None,
        )
        .expect("create offscreen test hwnd")
    };
    let mut renderer = D2DRenderer::new(hwnd, phys_w, phys_h, dpi_scale).expect("D2DRenderer::new");
    f(&mut renderer);
    drop(renderer);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

pub(super) fn with_renderer(f: impl FnOnce(&mut D2DRenderer)) {
    with_renderer_sized(1280, 820, 1.0, f);
}

fn large_collection(n: usize) -> BiliVideoPageInfo {
    BiliVideoPageInfo {
        bvid: BVID.to_string(),
        aid: 170001,
        cid: 1000,
        title: "测试视频".to_string(),
        owner_mid: 1,
        owner_name: "UP".to_string(),
        collection_title: Some("大合集".to_string()),
        collection_episodes: (0..n)
            .map(|i| {
                let bv = if i == 0 { BVID.to_string() } else { format!("BVtest{i:06}") };
                episode(&bv, 1000 + i as u64, &format!("第 {i} 集 示例标题"))
            })
            .collect(),
        ..Default::default()
    }
}

/// CPU time of this thread. Wall time would mostly measure the wait for the display refresh.
fn thread_cpu_ms() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let (mut c, mut e, mut k, mut u) = <(FILETIME, FILETIME, FILETIME, FILETIME)>::default();
    unsafe {
        GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u).expect("thread times");
    }
    let ms = |t: FILETIME| (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) as f64 / 10_000.0;
    ms(k) + ms(u)
}

/// Frame cost of the video page with an expanded 500-episode collection.
#[test]
fn bili_large_collection_frame_cost() {
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        open_stage(&mut ui, 1000);
        ui.bili_video_stage.page_info = Some(large_collection(500));
        ui.bili_video_stage.collection_expanded = true;
        for _ in 0..5 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let n = 300;
        let t0 = thread_cpu_ms();
        for _ in 0..n {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let avg_ms = (thread_cpu_ms() - t0) / n as f64;
        eprintln!("BILI_500_EPISODES avg_frame_cpu_ms={avg_ms:.3} hit_regions={}", ui.hit_regions.len());
    });
}

#[test]
fn bili_home_cached_tab_cancels_pending_load() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::Bilibili;
    let item = BiliFeedVideoItem { bvid: BVID.to_string(), ..Default::default() };
    ui.bili_home
        .partition_cache
        .insert(BiliHomeTab::Popular.cache_key(), vec![item]);
    ui.bili_home.active_tab = BiliHomeTab::Recommend;
    ui.bili_home.feed_loading = true;
    let epoch = ui.bili_home.feed_epoch;
    ui.execute_action(UiAction::SelectBiliHomeTab(BiliHomeTab::Popular));
    assert_eq!(ui.bili_home.feed_items.len(), 1);
    assert!(!ui.bili_home.feed_loading, "a cached tab must not keep the spinner");
    assert_ne!(ui.bili_home.feed_epoch, epoch, "the old reply must be ignored");
}

#[test]
fn bili_danmaku_input_counts_characters() {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    ui.execute_action(UiAction::FocusBiliDanmakuInput);
    for _ in 0..130 {
        ui.on_char_input('弹');
    }
    assert_eq!(ui.bili_video_stage.danmaku_input.chars().count(), 100);
    assert!(ui.banner_text.is_none());

    ui.bili_video_stage.danmaku_input = "头".to_string();
    assert!(ui.on_paste_text(&"字".repeat(150)));
    assert_eq!(ui.bili_video_stage.danmaku_input.chars().count(), 100);
    assert!(ui.banner_text.is_some(), "a cut paste must be reported");
}

#[test]
fn bili_coin_needs_known_state_and_confirmation() {
    with_renderer(check_coin_needs_known_state_and_confirmation);
}

fn check_coin_needs_known_state_and_confirmation(r: &mut D2DRenderer) {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    let bvid = || BVID.to_string();
    assert_eq!(ui.bili_video_stage.coined, None);

    // Unknown state: the click only asks for it.
    ui.execute_action(UiAction::CoinBiliVideo);
    assert!(ui.bili_video_stage.coin_busy && ui.bili_video_stage.confirm.is_none());
    ui.tx
        .send(AsyncMsg::BiliVideoCoinStateLoaded { bvid: bvid(), res: Err("HTTP 503".into()) })
        .unwrap();
    ui.drain_messages(r);
    assert_eq!(ui.bili_video_stage.coined, None);
    assert!(!ui.bili_video_stage.coin_busy && ui.bili_video_stage.confirm.is_none());

    // Already given: no question, no second coin.
    ui.tx
        .send(AsyncMsg::BiliVideoCoinStateLoaded { bvid: bvid(), res: Ok(true) })
        .unwrap();
    ui.drain_messages(r);
    ui.execute_action(UiAction::CoinBiliVideo);
    assert!(ui.bili_video_stage.confirm.is_none() && !ui.bili_video_stage.coin_busy);

    // Not given: a question first; cancelling keeps the coin.
    ui.bili_video_stage.coined = Some(false);
    ui.execute_action(UiAction::CoinBiliVideo);
    assert_eq!(ui.bili_video_stage.confirm, Some(BiliVideoConfirm::Coin));
    ui.execute_action(UiAction::CancelBiliVideoConfirm);
    ui.execute_action(UiAction::AcceptBiliVideoConfirm);
    assert_eq!(ui.bili_video_stage.coined, Some(false));
    ui.execute_action(UiAction::CoinBiliVideo);
    ui.execute_action(UiAction::AcceptBiliVideoConfirm);
    assert_eq!(ui.bili_video_stage.coined, Some(true));

    // A failed post leaves the state unknown again. Page info without an answer keeps it.
    ui.tx
        .send(AsyncMsg::BiliVideoCoinResult { bvid: bvid(), coined: false, err: Some("x".into()) })
        .unwrap();
    ui.drain_messages(r);
    assert_eq!(ui.bili_video_stage.coined, None);
    ui.bili_video_stage.coined = Some(true);
    ui.tx
        .send(AsyncMsg::BiliVideoPageInfoLoaded {
            epoch: ui.bili_video_stage.resolve_epoch,
            bvid: bvid(),
            res: Ok(large_collection(2)),
        })
        .unwrap();
    ui.drain_messages(r);
    assert_eq!(ui.bili_video_stage.coined, Some(true));
}

#[test]
fn bili_unfavourite_from_several_folders_asks_first() {
    with_renderer(check_unfavourite_from_several_folders_asks_first);
}

fn check_unfavourite_from_several_folders_asks_first(r: &mut D2DRenderer) {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    ui.bili_video_stage.is_favored = true;
    ui.bili_video_stage.fav_busy = true;
    let folders = vec![
        ("1".to_string(), "默认收藏夹".to_string()),
        ("2".to_string(), "音乐".to_string()),
    ];
    let ask = |bvid: &str| AsyncMsg::BiliVideoFavRemoveAsk {
        bvid: bvid.to_string(),
        folders: folders.clone(),
    };
    ui.tx.send(ask("BV1Q541167Qg")).unwrap();
    ui.drain_messages(r);
    assert!(ui.bili_video_stage.confirm.is_none(), "another video's answer");
    ui.tx.send(ask(BVID)).unwrap();
    ui.drain_messages(r);
    assert!(!ui.bili_video_stage.fav_busy);
    assert_eq!(
        ui.bili_video_stage.confirm,
        Some(BiliVideoConfirm::RemoveFavorites(folders.clone()))
    );
    ui.execute_action(UiAction::CancelBiliVideoConfirm);
    assert!(ui.bili_video_stage.is_favored);
    ui.tx.send(ask(BVID)).unwrap();
    ui.drain_messages(r);
    ui.execute_action(UiAction::AcceptBiliVideoConfirm);
    assert!(!ui.bili_video_stage.is_favored);
}

#[test]
fn bili_favourites_append_next_batch_without_duplicates() {
    with_renderer(check_favourites_append_next_batch_without_duplicates);
}

fn check_favourites_append_next_batch_without_duplicates(r: &mut D2DRenderer) {
    let mut ui = AppUi::new(0);
    ui.bili_social.fav_selected_id = "7".to_string();
    let batch = |from: usize, to: usize| -> Vec<AgentTrackInput> {
        (from..to).map(|i| track(&format!("bili:BVfav{i:07}"), "t")).collect()
    };
    let mut load = |append: bool, tracks: Vec<AgentTrackInput>, next: Option<u32>| {
        ui.bili_social.fav_loading = true;
        ui.tx
            .send(AsyncMsg::BiliFavoriteTracksLoaded {
                epoch: ui.bili_social.fav_epoch,
                folder_id: "7".to_string(),
                append,
                res: Ok((tracks, next)),
            })
            .unwrap();
        ui.drain_messages(r);
        assert!(!ui.bili_social.fav_loading);
        (ui.bili_social.fav_tracks.len(), ui.bili_social.fav_next_page)
    };
    assert_eq!(load(false, batch(0, 200), Some(6)), (200, Some(6)));
    assert_eq!(load(true, batch(195, 260), None), (260, None));
    assert_eq!(load(false, batch(0, 3), None), (3, None));
}

#[test]
fn bili_page_lists_parts_and_collection_and_marks_only_real_matches() {
    with_renderer(|r| {
        let dump = std::env::var_os("AM_LIGHT_TEST_BILI_PAGE_DIR").map(PathBuf::from);
        let save = |r: &mut D2DRenderer, name: &str| {
            if let Some(ref dir) = dump {
                let _ = std::fs::create_dir_all(dir);
                r.save_backbuffer_to_png(&dir.join(name)).expect("save png");
            }
        };
        let mut ui = AppUi::new(0);
        open_stage(&mut ui, 1000);
        let mut info = large_collection(500);
        info.parts = (0..6)
            .map(|i| episode(BVID, 1000 + i, &format!("P{} 分段标题", i + 1)))
            .collect();
        ui.bili_video_stage.page_info = Some(info);
        let rows = |ui: &AppUi, want_parts: bool| -> Vec<usize> {
            ui.hit_regions
                .iter()
                .filter_map(|h| match h.action {
                    UiAction::PlayBiliVideoEpisode { parts, index } if parts == want_parts => {
                        Some(index)
                    }
                    _ => None,
                })
                .collect()
        };
        ui.step_and_render_ex(r, 0.016, false);
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(rows(&ui, true), [0, 1, 2, 3]);
        assert_eq!(rows(&ui, false), [0, 1, 2, 3]);
        assert!(ui.bili_video_stage.page_info.is_some(), "lent page info must come back");
        save(r, "parts_and_collection.png");

        // Playing P5: the part list follows, the collection still marks this video.
        ui.bili_video_stage.active_cid = 1004;
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(rows(&ui, true), [2, 3, 4, 5]);
        assert_eq!(rows(&ui, false), [0, 1, 2, 3]);

        // Expanded and scrolled: only rows on screen are drawn, with their own indices.
        ui.bili_video_stage.collection_expanded = true;
        ui.step_and_render_ex(r, 0.016, false);
        ui.bili_video_stage.right_scroll_y = 9000.0;
        ui.bili_video_stage.right_scroll_target_y = 9000.0;
        ui.step_and_render_ex(r, 0.016, false);
        let vis = rows(&ui, false);
        assert!(vis.len() > 10 && vis.len() < 40, "{} rows", vis.len());
        assert!(vis[0] > 200 && vis.windows(2).all(|p| p[1] == p[0] + 1), "{vis:?}");
        save(r, "collection_scrolled.png");

        // A row index that no longer exists is ignored.
        ui.execute_action(UiAction::PlayBiliVideoEpisode { parts: true, index: 99 });
        assert_eq!(ui.smtc.adam_id.as_deref(), Some("bili:BV1xx411c7mD:1000"));

        // The question covers the page; keys and wheel do not pass through it.
        ui.bili_video_stage.right_scroll_y = 0.0;
        ui.bili_video_stage.right_scroll_target_y = 0.0;
        ui.bili_video_stage.confirm = Some(BiliVideoConfirm::RemoveFavorites(vec![
            ("1".to_string(), "默认收藏夹".to_string()),
            ("2".to_string(), "音乐与现场".to_string()),
            ("3".to_string(), "稍后精读".to_string()),
        ]));
        ui.step_and_render_ex(r, 0.016, false);
        save(r, "confirm_favourites.png");
        let status = ui.smtc.status.clone();
        assert!(ui.on_char_input(' '));
        assert_eq!(ui.smtc.status, status);
        let accept = ui.hit_regions.last().unwrap();
        assert!(matches!(accept.action, UiAction::AcceptBiliVideoConfirm));
        ui.bili_video_stage.confirm = Some(BiliVideoConfirm::Coin);
        ui.step_and_render_ex(r, 0.016, false);
        save(r, "confirm_coin.png");
        ui.on_mouse_up(4.0, 400.0);
        assert!(ui.bili_video_stage.confirm.is_none(), "a click beside the dialog cancels");
    });
}

#[test]
fn bili_late_parts_of_an_earlier_card_are_ignored() {
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        ui.playback_loading = true;
        ui.smtc.adam_id = Some("bili:BV1xx411c7mD:5001".to_string());
        for (id, kept) in [
            ("bili:BV1xx411c7mD", "bili:BV1xx411c7mD"),
            ("bili:BV1Q541167Qg", "bili:BV1xx411c7mD"),
        ] {
            ui.tx
                .send(AsyncMsg::BiliFollowingPartsLoaded {
                    track_id: id.to_string(),
                    parts: vec![track("bili:x", "P2")],
                })
                .unwrap();
            ui.drain_messages(r);
            assert_eq!(ui.bili_pending_parts.as_ref().map(|p| p.0.as_str()), Some(kept));
        }
    });
}

#[test]
fn bili_following_parts_are_dropped_when_something_else_plays() {
    let mut ui = AppUi::new(0);
    let parts = vec![track("bili:BV1xx411c7mD:5002", "P2")];
    let pending = Some(("bili:BV1xx411c7mD".to_string(), parts));
    // Same video, still starting: keep waiting.
    ui.bili_pending_parts = pending.clone();
    ui.smtc.adam_id = Some("bili:BV1xx411c7mD:5001".to_string());
    ui.playback_loading = true;
    ui.append_bili_following_parts();
    assert!(ui.bili_pending_parts.is_some());
    ui.smtc.adam_id = Some("ne:123".to_string());
    ui.append_bili_following_parts();
    assert!(ui.bili_pending_parts.is_none());
}

#[test]
fn bili_favourites_detail_page_loads_past_the_first_batch() {
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::Bilibili;
        ui.settings.reduce_motion = true;
        let batch = |from: usize, to: usize| -> Vec<AgentTrackInput> {
            (from..to).map(|i| track(&format!("bili:BVdet{i:07}"), "t")).collect()
        };
        let id = "990001".to_string();
        ui.route = PageRoute::ContainerDetail {
            kind: "bili-fav".to_string(),
            id: id.clone(),
            title_hint: String::new(),
        };
        let detail = |tracks| ContainerDetailData {
            id: id.clone(),
            kind: "bili-fav".to_string(),
            title: "收藏".to_string(),
            subtitle: String::new(),
            description: String::new(),
            artwork_url: None,
            motion_video_url: None,
            tracks,
            related_albums: Vec::new(),
            release_sections: Vec::new(),
        };
        let more = |shown: usize, res| AsyncMsg::BiliFavDetailMoreLoaded {
            folder_id: id.clone(),
            shown,
            res,
        };
        let next = |ui: &AppUi| ui.bili_fav_detail_next_page(ui.detail_data.as_ref().unwrap());

        ui.detail_data = Some(detail(batch(0, 40)));
        assert_eq!(next(&ui), None);
        ui.detail_data = Some(detail(batch(0, 190)));
        assert_eq!(next(&ui), Some(6));
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(ui.detail_data.as_ref().unwrap().tracks.len(), 190);

        ui.execute_action(UiAction::LoadMoreBiliFavDetail);
        assert!(ui.bili_social.fav_detail_more.loading);
        ui.tx.send(more(190, Err("HTTP 503".to_string()))).unwrap();
        ui.drain_messages(r);
        assert!(!ui.bili_social.fav_detail_more.loading);
        assert_eq!(next(&ui), Some(6), "a failed batch can be tried again");

        ui.execute_action(UiAction::LoadMoreBiliFavDetail);
        ui.tx.send(more(190, Ok((batch(185, 380), Some(11))))).unwrap();
        ui.drain_messages(r);
        assert_eq!(ui.detail_data.as_ref().unwrap().tracks.len(), 380);
        assert_eq!(next(&ui), Some(11));

        // Reopened from the cache with the first batch only: continue after that batch.
        ui.detail_data = Some(detail(batch(0, 190)));
        assert_eq!(next(&ui), Some(6));
        ui.tx.send(more(380, Ok((batch(380, 390), None)))).unwrap();
        ui.drain_messages(r);
        assert_eq!(ui.detail_data.as_ref().unwrap().tracks.len(), 190, "late batch is dropped");
    });
}

fn synthetic_video_frame_bgra(width: u32, height: u32, palette_kind: u8) -> Vec<u8> {
    let mut out = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        let fy = y as f32 / height.max(1) as f32;
        for x in 0..width {
            let fx = x as f32 / width.max(1) as f32;
            let (r, g, b) = match palette_kind {
                // Warm sunset / stage neon at bottom (shows off YouTube-style ambient glow vividly!)
                0 => {
                    let top = (24.0 + 36.0 * fx, 28.0 + 22.0 * (1.0 - fx), 58.0 + 54.0 * fx);
                    let bot = (
                        245.0 * (1.0 - fx * 0.45) + 40.0 * fx,
                        92.0 + 70.0 * (1.0 - (fx - 0.5).abs() * 2.0).max(0.0),
                        115.0 + 115.0 * fx,
                    );
                    let t = fy.powf(1.35);
                    (
                        top.0 + (bot.0 - top.0) * t,
                        top.1 + (bot.1 - top.1) * t,
                        top.2 + (bot.2 - top.2) * t,
                    )
                }
                // Classic cinema amber / cyan for 4:3
                1 => {
                    let t = fy.powf(1.2);
                    (
                        32.0 + 210.0 * t * (1.0 - fx * 0.55),
                        46.0 + 145.0 * t,
                        72.0 + 165.0 * t * fx,
                    )
                }
                // Neon pink / cobalt concert portrait for 9:16
                _ => {
                    let t = fy.powf(1.1);
                    (
                        36.0 + 208.0 * t * (0.35 + 0.65 * (1.0 - fx)),
                        32.0 + 96.0 * t,
                        78.0 + 168.0 * t * (0.3 + 0.7 * fx),
                    )
                }
            };
            let idx = ((y * width + x) * 4) as usize;
            out[idx] = b.clamp(0.0, 255.0) as u8;
            out[idx + 1] = g.clamp(0.0, 255.0) as u8;
            out[idx + 2] = r.clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

fn encode_bgra_bmp(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    let pixel_bytes = (width * height * 4) as u32;
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes()); // BITMAPINFOHEADER
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes()); // top-down
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&pixel_bytes.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bgra);
    out
}

fn synthetic_emote_bmp(pink_style: bool) -> Vec<u8> {
    let sz = 32u32;
    let mut bgra = vec![0u8; (sz * sz * 4) as usize];
    let c = sz as f32 * 0.5;
    for y in 0..sz {
        for x in 0..sz {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * sz + x) * 4) as usize;
            if dist <= 14.2 {
                let (mut r, mut g, mut b) = if pink_style {
                    (251u8, 114u8, 153u8)
                } else {
                    (255u8, 206u8, 86u8)
                };
                // Cute eyes + smirk for [doge] or white sparkle for [热词系列_赞]
                let eye_l = ((dx + 4.5).hypot(dy + 2.5)) < 2.1;
                let eye_r = ((dx - 4.5).hypot(dy + 2.5)) < 2.1;
                let smile = dy > 2.0 && dy < 7.5 && (dx.hypot(dy - 1.5) - 5.2).abs() < 1.25;
                if eye_l || eye_r || smile {
                    if pink_style {
                        r = 255;
                        g = 255;
                        b = 255;
                    } else {
                        r = 56;
                        g = 38;
                        b = 18;
                    }
                }
                bgra[idx] = b;
                bgra[idx + 1] = g;
                bgra[idx + 2] = r;
                bgra[idx + 3] = 255;
            }
        }
    }
    encode_bgra_bmp(sz, sz, &bgra)
}

const TEST_EMOTE_DOGE_URL: &str = "https://test.local/bili_emote/doge.bmp";
const TEST_EMOTE_ZAN_URL: &str = "https://test.local/bili_emote/zan.bmp";

fn sample_rich_bili_comments() -> Vec<crate::comments::SongCommentItem> {
    use crate::comments::{CommentEmote, CommentJumpLink, SongCommentItem};
    vec![
        SongCommentItem {
            id: "rc-1".into(),
            user_name: "音质课代表".into(),
            avatar_url: String::new(),
            content: "空降 01:28 副歌弦乐进场直接起鸡皮疙瘩[doge] 前作合集指路 BV1xx411c7mD @声学研究所".into(),
            time_text: "2026/12/20".into(),
            ip_location: "来自上海".into(),
            liked_count: 12840,
            liked: true,
            emotes: vec![CommentEmote {
                token: "[doge]".into(),
                url: TEST_EMOTE_DOGE_URL.into(),
                size: 1,
            }],
            jump_links: Vec::new(),
        },
        SongCommentItem {
            id: "rc-2".into(),
            user_name: "午夜单曲循环".into(),
            avatar_url: String::new(),
            content: "完整录音棚设备清单见 https://www.bilibili.com/read/cv99881 ，重点听 00:42 鼓点瞬态[热词系列_赞]".into(),
            time_text: "2026/12/21".into(),
            ip_location: "来自广东".into(),
            liked_count: 3560,
            liked: false,
            emotes: vec![CommentEmote {
                token: "[热词系列_赞]".into(),
                url: TEST_EMOTE_ZAN_URL.into(),
                size: 1,
            }],
            jump_links: vec![CommentJumpLink {
                keyword: "录音棚设备清单".into(),
                title: "录音棚设备清单".into(),
                url: "https://search.bilibili.com/all?keyword=studio".into(),
            }],
        },
        SongCommentItem {
            id: "rc-3".into(),
            user_name: "窗边听雨".into(),
            avatar_url: String::new(),
            content: "竖屏和 4:3 老素材都能自适应排版太舒服了，下滑评论时视频自动缩半不挡字！".into(),
            time_text: "2026/12/22".into(),
            ip_location: "来自浙江".into(),
            liked_count: 918,
            liked: false,
            emotes: Vec::new(),
            jump_links: Vec::new(),
        },
        SongCommentItem {
            id: "rc-4".into(),
            user_name: "黑胶收藏家".into(),
            avatar_url: String::new(),
            content: "底部的动态光晕很有氛围感，配深色模式看现场 Live 特别沉浸。".into(),
            time_text: "2026/12/23".into(),
            ip_location: "来自北京".into(),
            liked_count: 425,
            liked: false,
            emotes: Vec::new(),
            jump_links: Vec::new(),
        },
        SongCommentItem {
            id: "rc-5".into(),
            user_name: "编曲笔记".into(),
            avatar_url: String::new(),
            content: "02:10 这里的和声转调太丝滑了，长按右方向键 2 倍速找段落也超级顺手。".into(),
            time_text: "2026/12/23".into(),
            ip_location: "来自四川".into(),
            liked_count: 289,
            liked: false,
            emotes: Vec::new(),
            jump_links: Vec::new(),
        },
        SongCommentItem {
            id: "rc-6".into(),
            user_name: "吉他手小林".into(),
            avatar_url: String::new(),
            content: "求扒谱！木吉他扫弦的泛音好干净。".into(),
            time_text: "2026/12/24".into(),
            ip_location: "来自江苏".into(),
            liked_count: 142,
            liked: false,
            emotes: Vec::new(),
            jump_links: Vec::new(),
        },
    ]
}

fn sample_rich_page_info(video_w: u32, video_h: u32) -> BiliVideoPageInfo {
    BiliVideoPageInfo {
        bvid: BVID.to_string(),
        aid: 170001,
        cid: 1000,
        title: "【Hi-Res 现场】夕阳录音棚不插电特别篇 · 原声母带直出".to_string(),
        desc: "本次使用 96kHz/24bit 全模拟话放直录，支持无损音轨与动态底部光晕。".to_string(),
        pubdate: 1764411420,
        tname: "音乐现场".to_string(),
        copyright: 1,
        pic: None,
        owner_mid: 884801,
        owner_name: "JLRS 百万录音棚".to_string(),
        owner_face: None,
        owner_fans: Some(1_280_000),
        is_following: true,
        view: 428_500,
        danmaku: 3_210,
        like: 54_200,
        coin: 21_600,
        favorite: 38_900,
        share: 6_420,
        reply: 1_840,
        is_liked: true,
        is_coined: Some(false),
        is_favored: true,
        video_width: video_w,
        video_height: video_h,
        parts: vec![
            episode(BVID, 1000, "P1 夕阳序曲 (Live)"),
            episode(BVID, 1001, "P2 晴天不插电版"),
            episode(BVID, 1002, "P3 幕后混音花絮"),
        ],
        collection_title: Some("合集 · 录音棚精选 Live".to_string()),
        collection_episodes: vec![
            episode(BVID, 1000, "01 夕阳录音棚特别篇"),
            episode("BV1aa411c7m1", 2001, "02 雨夜钢琴独奏"),
            episode("BV1bb411c7m2", 2002, "03 弦乐四重奏现场"),
        ],
        related_videos: vec![
            BiliFeedVideoItem {
                bvid: "BV1cc411c7m3".to_string(),
                cid: Some(3001),
                title: "【竖屏 Live】吉他指弹即兴演奏 · 深夜霓虹".to_string(),
                author: "指弹工作室".to_string(),
                play_count: 182_000,
                danmaku_count: 910,
                duration_sec: 194.0,
                track_input: track("bili:BV1cc411c7m3:3001", "【竖屏 Live】吉他指弹即兴演奏"),
                ..Default::default()
            },
            BiliFeedVideoItem {
                bvid: "BV1dd411c7m4".to_string(),
                cid: Some(3002),
                title: "4:3 复古胶片质感 MV 调色与声场混音拆解".to_string(),
                author: "胶片影音馆".to_string(),
                play_count: 96_400,
                danmaku_count: 420,
                duration_sec: 312.0,
                track_input: track("bili:BV1dd411c7m4:3002", "4:3 复古胶片质感 MV 拆解"),
                ..Default::default()
            },
            BiliFeedVideoItem {
                bvid: "BV1ee411c7m5".to_string(),
                cid: Some(3003),
                title: "人声母带 EQ 实战：让中频通透不刺耳".to_string(),
                author: "混音师阿哲".to_string(),
                play_count: 245_000,
                danmaku_count: 1_530,
                duration_sec: 485.0,
                track_input: track("bili:BV1ee411c7m5:3003", "人声母带 EQ 实战"),
                ..Default::default()
            },
        ],
    }
}

#[test]
fn bili_shortcuts_and_long_press_speed_boost() {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    ui.smtc.duration_sec = 200.0;
    ui.smtc.position_sec = 40.0;
    ui.playhead_anchor_sec = 40.0;
    ui.playhead_anchor_inst = Instant::now();
    ui.settings.playback_volume = 0.50;
    ui.smtc.volume = Some(0.50);
    native_player::set_playback_rate(1.0);

    // M mutes and restores volume
    assert!(ui.on_bili_video_key_down(b'M' as u16, false, false, false, false));
    assert_eq!(ui.settings.playback_volume, 0.0);
    assert!(ui.on_bili_video_key_down(b'M' as u16, false, false, false, false));
    assert!((ui.settings.playback_volume - 0.50).abs() < 0.01);

    // D toggles danmaku
    let dm0 = ui.bili_video_stage.danmaku_enabled;
    assert!(ui.on_bili_video_key_down(b'D' as u16, false, false, false, false));
    assert_ne!(ui.bili_video_stage.danmaku_enabled, dm0);

    // Up / Down adjusts volume by 5%
    assert!(ui.on_bili_video_key_down(0x26, false, false, false, false));
    assert!((ui.settings.playback_volume - 0.55).abs() < 0.01);
    assert!(ui.on_bili_video_key_down(0x28, false, false, false, false));
    assert!((ui.settings.playback_volume - 0.50).abs() < 0.01);

    // Left seeks -5s
    assert!(ui.on_bili_video_key_down(0x25, false, false, false, false));
    assert!((ui.smtc.position_sec - 35.0).abs() < 1.0);

    // Short Right press + key up seeks +5s without engaging 2.0x speed
    assert!(ui.on_bili_video_key_down(0x27, false, false, false, false));
    assert!(!ui.bili_video_stage.right_key_long_press_active);
    assert!(ui.on_key_up(0x27));
    assert!((ui.smtc.position_sec - 40.0).abs() < 1.0);
    assert_eq!(native_player::get_playback_rate(), 1.0);

    // Long Right press (>=280ms) activates 2.0x boost; key up restores 1.0x without extra +5s seek
    assert!(ui.on_bili_video_key_down(0x27, false, false, false, false));
    ui.bili_video_stage.right_key_down_at =
        Some(Instant::now() - std::time::Duration::from_millis(320));
    ui.step_bili_video_hold_shortcuts();
    assert!(ui.bili_video_stage.right_key_long_press_active);
    assert_eq!(native_player::get_playback_rate(), 2.0);
    let pos_before_release = ui.smtc.position_sec;
    assert!(ui.on_key_up(0x27));
    assert!(!ui.bili_video_stage.right_key_long_press_active);
    assert_eq!(native_player::get_playback_rate(), 1.0);
    assert!((ui.smtc.position_sec - pos_before_release).abs() < 0.5);

    // Focus loss cleanly releases active speed boost
    ui.bili_video_stage.right_key_down_at =
        Some(Instant::now() - std::time::Duration::from_millis(350));
    ui.step_bili_video_hold_shortcuts();
    assert_eq!(native_player::get_playback_rate(), 2.0);
    ui.on_window_focus_lost();
    assert!(!ui.bili_video_stage.right_key_long_press_active);
    assert_eq!(native_player::get_playback_rate(), 1.0);

    // F toggles fullscreen; Q likes video
    assert!(ui.on_bili_video_key_down(b'F' as u16, false, false, false, false));
    assert!(ui.is_window_fullscreen);
    assert!(ui.on_bili_video_key_down(b'F' as u16, false, false, false, false));
    assert!(!ui.is_window_fullscreen);
    assert!(ui.on_bili_video_key_down(b'Q' as u16, false, false, false, false));
    assert!(ui.bili_video_stage.liked);

    // Typing in Danmaku input suppresses single-key shortcuts
    ui.bili_video_stage.danmaku_focused = true;
    assert!(!ui.on_bili_video_key_down(b'F' as u16, false, false, false, false));
    assert!(!ui.on_bili_video_key_down(b'M' as u16, false, false, false, false));
}

#[test]
fn bili_video_without_danmaku_is_paced_by_its_own_frames() {
    let mut ui = AppUi::new(0);
    ui.current_monitor_hz = 144;
    open_stage(&mut ui, 1000);
    ui.clear_bili_video_startup_wait();
    ui.bili_video_stage.open_t = 1.0;
    ui.bili_video_stage.hud_alpha = ui.bili_video_stage.hud_target;
    ui.is_window_focused = true;
    ui.theme_crossfade_pending_capture = false;
    ui.theme_crossfade_t = 0.0;
    ui.smtc.status = "Playing".to_string();
    ui.bili_video_stage.danmaku_items = sample_dense_danmaku_48(1.0);
    assert_eq!(ui.effective_frame_pacing().0, 1, "danmaku alone need every refresh");
    ui.bili_video_engine
        .inject_test_frame(320, 180, synthetic_video_frame_bgra(320, 180, 0));
    assert_eq!(ui.effective_frame_pacing().1, 30);
    assert!(ui.needs_continuous_animation());
    ui.current_monitor_hz = 60;
    assert_eq!(ui.effective_frame_pacing().0, 1);
    ui.current_monitor_hz = 144;
    ui.bili_video_stage.danmaku_on_screen = true;
    assert_eq!(ui.effective_frame_pacing().0, 1);
}

#[test]
fn bili_startup_wait_ends_while_the_window_is_out_of_sight() {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    ui.bili_video_engine.stop();
    ui.smtc.status = "Playing".to_string();
    ui.arm_bili_video_startup_wait();
    ui.bili_video_engine
        .inject_test_frame(320, 180, synthetic_video_frame_bgra(320, 180, 0));

    ui.step_hidden_bili_video();
    assert!(ui.bili_video_stage.awaiting_startup_video_ready, "a visible stage waits for its draw");

    ui.pause_motion_art_for_minimize();
    assert!(ui.hidden_video_wake_ms().is_some());
    ui.step_hidden_bili_video();
    assert!(!ui.bili_video_stage.awaiting_startup_video_ready);
    assert_eq!(ui.smtc.status, "Playing");
    assert_eq!(ui.hidden_video_wake_ms(), None);
}

#[test]
fn bili_sponsor_segments_of_other_parts_are_dropped() {
    let mut ui = AppUi::new(0);
    let seg = |uuid: &str, cid| crate::bili_sponsorblock::SponsorSegment {
        uuid: uuid.to_string(),
        cid,
        category: crate::bili_sponsorblock::SponsorBlockCategory::Sponsor,
        start_sec: 10.0,
        end_sec: 20.0,
        action_type: "skip".to_string(),
    };
    ui.bili_video_stage.sponsor_segments =
        vec![seg("this", Some(7)), seg("other", Some(8)), seg("any", None)];
    ui.drop_other_parts_sponsor_segments();
    assert_eq!(ui.bili_video_stage.sponsor_segments.len(), 3, "the part is not known yet");
    ui.bili_video_stage.active_cid = 7;
    ui.drop_other_parts_sponsor_segments();
    let left: Vec<&str> =
        ui.bili_video_stage.sponsor_segments.iter().map(|s| s.uuid.as_str()).collect();
    assert_eq!(left, ["this", "any"]);

    // Taking back a skip keeps the other report of the same stretch from skipping it again.
    ui.bili_video_stage.sponsor_undo_toast = Some(super::page_bili_video::BiliSponsorSkipToast {
        uuid: "this".to_string(),
        category: crate::bili_sponsorblock::SponsorBlockCategory::Sponsor,
        from_sec: 10.0,
        to_sec: 20.0,
        created_at: Instant::now(),
    });
    ui.undo_bili_sponsor_skip();
    assert!(ui.bili_video_stage.sponsor_skipped_uuids.contains("any"));
}

#[test]
fn bili_av_startup_sync_gate_and_up_page_close() {
    let mut ui = AppUi::new(0);
    open_stage(&mut ui, 1000);
    ui.bili_video_engine.stop();
    assert!(!ui.bili_video_engine.has_frame());

    // Bug #8: Audio arrives as Playing before first video frame -> gate holds audio paused at 0.0s
    ui.smtc.status = "Playing".to_string();
    ui.smtc.position_sec = 0.8;
    ui.arm_bili_video_startup_wait();
    assert!(ui.bili_video_stage.awaiting_startup_video_ready);
    assert!(ui.bili_video_stage.startup_hold_audio_paused);
    assert_eq!(ui.smtc.position_sec, 0.0);

    // Simulate incoming PlaybackUpdated("Playing") while video frame is still absent
    ui.smtc.status = "Playing".to_string();
    ui.smtc.position_sec = 0.6;
    ui.sync_bili_video_stage_track_and_clock(false);
    assert_eq!(ui.smtc.status, "Paused", "audio must stay held until frame 0 arrives");
    assert_eq!(ui.smtc.position_sec, 0.0);

    // Deliver first decoded video frame -> startup gate releases & audio resumes in lockstep
    let frame = synthetic_video_frame_bgra(320, 180, 0);
    ui.bili_video_engine.inject_test_frame(320, 180, frame);
    assert!(ui.bili_video_engine.has_frame());
    ui.sync_bili_video_stage_track_and_clock(false);
    assert!(!ui.bili_video_stage.awaiting_startup_video_ready);
    assert_eq!(ui.smtc.status, "Playing", "audio must resume once frame 0 is ready");

    // Bug #9: Clicking an UP主 homepage immediately closes the video stage, stops decoder,
    // and schedules GPU video texture release so the UP homepage never drops frames.
    ui.execute_action(UiAction::Navigate(PageRoute::ContainerDetail {
        kind: "bili-up".to_string(),
        id: "884801".to_string(),
        title_hint: "JLRS 百万录音棚".to_string(),
    }));
    assert!(!ui.bili_video_stage.open, "navigating to UP page must close video overlay");
    assert!(!ui.bili_video_engine.is_active(), "decoder must stop when navigating to UP page");
    assert!(ui.bili_video_stage.pending_release_tex, "GPU video texture must be released");
}

fn sample_dense_danmaku_48(base_sec: f64) -> Vec<crate::bili_danmaku::DanmakuItem> {
    use crate::bili_danmaku::{DanmakuItem, DanmakuMode};
    let phrases = [
        "前方高能预警！！原声母带太顶了",
        "这波转调直接鸡皮疙瘩起立",
        "2333333 低不透明度也干干净净",
        "声场开阔到离谱，耳机党狂喜",
        "这一段吉他扫弦泛音太干净了",
        "经典永不过时，每天打卡一遍",
        "百万调音师甘拜下风哈哈哈",
        "无损音轨配深色模式氛围拉满",
    ];
    let colors = [0xFFFFFFu32, 0xFF6B9D, 0x70D6FF, 0xFFE66D, 0xA8FF78, 0xFFFFFF];
    (0..48)
        .map(|i| {
            let mode = if i % 11 == 0 {
                DanmakuMode::Top
            } else if i % 13 == 0 {
                DanmakuMode::Bottom
            } else {
                DanmakuMode::Scroll
            };
            DanmakuItem {
                time_sec: base_sec - 3.6 + (i as f64) * 0.085,
                mode,
                font_size: if i % 5 == 0 { 25.0 } else { 22.0 },
                color_rgb: colors[i % colors.len()],
                timestamp: 1_764_411_420 + i as u64,
                text: format!("{} #{}", phrases[i % phrases.len()], i + 1),
                advanced: None,
                own: false,
            }
        })
        .collect()
}

fn sample_rich_comments_20() -> Vec<crate::comments::SongCommentItem> {
    let base = sample_rich_bili_comments();
    let mut out = Vec::with_capacity(20);
    for i in 0..20 {
        let mut c = base[i % base.len()].clone();
        c.id = format!("bench-rc-{}", i + 1);
        c.user_name = format!("{}·{}", c.user_name, i + 1);
        c.liked_count += (i as u64) * 17;
        out.push(c);
    }
    out
}

fn synthetic_checkerboard_bmp(w: u32, h: u32, cell: u32) -> Vec<u8> {
    let row_bytes = (w as usize) * 4;
    let img_bytes = row_bytes * (h as usize);
    let file_size = 54 + img_bytes;
    let mut bmp = Vec::with_capacity(file_size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_size as u32).to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(w as i32).to_le_bytes());
    bmp.extend_from_slice(&(-(h as i32)).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&32u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&(img_bytes as u32).to_le_bytes());
    bmp.extend_from_slice(&2835u32.to_le_bytes());
    bmp.extend_from_slice(&2835u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    for y in 0..h {
        for x in 0..w {
            let hi = ((x / cell) + (y / cell)) % 2 == 0;
            if hi {
                bmp.extend_from_slice(&[250, 240, 255, 255]);
            } else {
                bmp.extend_from_slice(&[20, 18, 22, 255]);
            }
        }
    }
    bmp
}

fn synthetic_bright_video_frame_bgra(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        let fy = y as f32 / h.max(1) as f32;
        for x in 0..w {
            let fx = x as f32 / w.max(1) as f32;
            let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
            let r = (185.0 + 55.0 * fx) as u8;
            let g = (195.0 + 45.0 * (1.0 - fy)) as u8;
            let b = (210.0 + 35.0 * fy) as u8;
            buf[idx] = b;
            buf[idx + 1] = g;
            buf[idx + 2] = r;
            buf[idx + 3] = 255;
        }
    }
    buf
}

fn region_edge_energy(bgra: &[u8], w: u32, h: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> f64 {
    let x1 = x1.min(w.saturating_sub(1));
    let y1 = y1.min(h.saturating_sub(1));
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y as usize) * (w as usize) + (x as usize)) * 4;
            let ir = ((y as usize) * (w as usize) + ((x + 1) as usize)) * 4;
            let ib = (((y + 1) as usize) * (w as usize) + (x as usize)) * 4;
            let dx = (bgra[i] as i32 - bgra[ir] as i32).abs()
                + (bgra[i + 1] as i32 - bgra[ir + 1] as i32).abs()
                + (bgra[i + 2] as i32 - bgra[ir + 2] as i32).abs();
            let dy = (bgra[i] as i32 - bgra[ib] as i32).abs()
                + (bgra[i + 1] as i32 - bgra[ib + 1] as i32).abs()
                + (bgra[i + 2] as i32 - bgra[ib + 2] as i32).abs();
            sum += (dx + dy) as f64;
            count += 1;
        }
    }
    if count == 0 { 0.0 } else { sum / count as f64 }
}

#[test]
fn bili_aspect_layouts_scroll_shrink_portrait_swipe_and_rich_comments_proof() {
    use super::page_bili_video::{
        bili_pip_transition_distance, classify_bili_video_aspect,
        compute_bili_video_layout_for_aspect, BiliVideoAspectClass,
    };
    use crate::comments::CommentLinkTarget;

    // 1. Aspect ratio classifier
    assert_eq!(classify_bili_video_aspect(1920, 1080), BiliVideoAspectClass::Widescreen);
    assert_eq!(classify_bili_video_aspect(1920, 1200), BiliVideoAspectClass::Widescreen);
    assert_eq!(classify_bili_video_aspect(1440, 1080), BiliVideoAspectClass::SquareOr4x3);
    assert_eq!(classify_bili_video_aspect(1080, 1080), BiliVideoAspectClass::SquareOr4x3);
    assert_eq!(classify_bili_video_aspect(1080, 1920), BiliVideoAspectClass::Portrait);
    assert_eq!(classify_bili_video_aspect(900, 1200), BiliVideoAspectClass::Portrait);

    // 2. Pure layout invariants for 16:9, 4:3, 1:1 (exact ratio + Floating PiP clear of right column) & 9:16
    let win = RectF::new(0.0, 0.0, 1280.0, 820.0);
    let lay_16x9_full = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::Widescreen, 1920, 1080, 0.0);
    let lay_16x9_pip = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::Widescreen, 1920, 1080, 1.0);
    let right_16x9 = lay_16x9_pip.right_scroll_rect.expect("16:9 right column");
    assert!(
        lay_16x9_pip.player_rect.h <= lay_16x9_full.player_rect.h * 0.56 + 1.0,
        "16:9 Floating PiP must shrink cleanly: full={}, pip={}",
        lay_16x9_full.player_rect.h,
        lay_16x9_pip.player_rect.h
    );
    assert!(
        ((lay_16x9_pip.player_rect.w / lay_16x9_pip.player_rect.h) - (16.0 / 9.0)).abs() <= 0.06,
        "16:9 Floating PiP must preserve exact aspect ratio (zero black bars): {:?}",
        lay_16x9_pip.player_rect
    );
    assert!(
        lay_16x9_pip.player_rect.x >= right_16x9.x + 2.0
            && lay_16x9_pip.player_rect.right() <= right_16x9.right() - 2.0
            && (lay_16x9_pip.player_rect.y - (right_16x9.y + 4.0)).abs() <= 2.0,
        "16:9 Floating PiP must sit at the top of the right recommendation column: pip={:?}, right={:?}",
        lay_16x9_pip.player_rect,
        right_16x9
    );

    let lay_1x1_full = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::SquareOr4x3, 1080, 1080, 0.0);
    let lay_1x1_pip = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::SquareOr4x3, 1080, 1080, 1.0);
    let right_1x1 = lay_1x1_pip.right_scroll_rect.expect("1:1 right column");
    assert!(
        ((lay_1x1_full.player_rect.w / lay_1x1_full.player_rect.h) - 1.0).abs() <= 0.03,
        "1:1 docked player_rect must match exact 1:1 ratio (zero black bars): {:?}",
        lay_1x1_full.player_rect
    );
    assert!(
        ((lay_1x1_pip.player_rect.w / lay_1x1_pip.player_rect.h) - 1.0).abs() <= 0.03
            && lay_1x1_pip.player_rect.x >= right_1x1.x + 2.0
            && lay_1x1_pip.player_rect.right() <= right_1x1.right() - 2.0,
        "1:1 Floating PiP must preserve 1:1 ratio at the top of the right column: pip={:?}, right={:?}",
        lay_1x1_pip.player_rect,
        right_1x1
    );

    let lay_4x3_full = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::SquareOr4x3, 1440, 1080, 0.0);
    let lay_4x3_pip = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::SquareOr4x3, 1440, 1080, 1.0);
    let right_4x3 = lay_4x3_pip.right_scroll_rect.expect("4:3 right column");
    assert!(
        lay_4x3_full.player_rect.h > lay_16x9_full.player_rect.h + 40.0,
        "4:3 immersive left video must be taller than 16:9: 4x3={}, 16x9={}",
        lay_4x3_full.player_rect.h,
        lay_16x9_full.player_rect.h
    );
    assert!(
        ((lay_4x3_pip.player_rect.w / lay_4x3_pip.player_rect.h) - (4.0 / 3.0)).abs() <= 0.06
            && lay_4x3_pip.player_rect.x >= right_4x3.x + 2.0
            && lay_4x3_pip.player_rect.right() <= right_4x3.right() - 2.0,
        "4:3 Floating PiP must preserve 4:3 ratio at the top of the right column: pip={:?}, right={:?}",
        lay_4x3_pip.player_rect,
        right_4x3
    );

    let lay_port = compute_bili_video_layout_for_aspect(win, 44.0, BiliVideoAspectClass::Portrait, 1080, 1920, 0.0);
    assert!(lay_port.portrait_three_col);
    let right_col = lay_port.right_scroll_rect.expect("portrait 3-column right column");
    let dock_rect = lay_port.portrait_action_dock_rect.expect("desktop portrait exterior action dock");
    assert!(
        lay_port.left_scroll_rect.right() <= lay_port.player_rect.x + 1.0
            && lay_port.player_rect.right() <= dock_rect.x + 1.0
            && dock_rect.right() <= right_col.x + 1.0,
        "portrait 3-column must order [left comments | center video | exterior dock | right playlist+related]"
    );

    // Maximized 1920x1040 desktop portrait must use maximum allowed window height (uncapped)
    let win_max = RectF::new(0.0, 0.0, 1920.0, 1040.0);
    let lay_port_max = compute_bili_video_layout_for_aspect(
        win_max,
        44.0,
        BiliVideoAspectClass::Portrait,
        1080,
        1920,
        0.0,
    );
    assert!(
        lay_port_max.player_rect.h >= 940.0 && lay_port_max.player_rect.w >= 520.0,
        "maximized 1920x1040 portrait must use max allowed window height: {:?}",
        lay_port_max.player_rect
    );
    let dock_max = lay_port_max.portrait_action_dock_rect.expect("maximized portrait dock");
    let right_max = lay_port_max.right_scroll_rect.expect("maximized portrait right col");
    assert!(
        lay_port_max.player_rect.right() <= dock_max.x + 1.0
            && dock_max.right() <= right_max.x + 1.0,
        "maximized portrait dock must sit cleanly between video and right column"
    );

    // 3. Full offscreen Direct2D render + interactive behavior + visual proof PNG capture
    with_renderer(|r| {
        let proof_dir = std::env::var_os("AMLIGHT_BILI_VIDEO_PROOF_DIR").map(PathBuf::from);
        let save = |r: &mut D2DRenderer, name: &str| {
            if let Some(ref d) = proof_dir {
                let _ = std::fs::create_dir_all(d);
                r.save_backbuffer_to_png(&d.join(name)).expect("save proof png");
            }
        };

        let mut ui = AppUi::new(0);
        ui.settings.theme_mode = AppThemeMode::Dark;
        Theme::set_light_mode(false);
        r.set_light_mode(false);
        open_stage(&mut ui, 1000);
        ui.smtc.duration_sec = 248.0;
        ui.smtc.position_sec = 88.0;
        ui.playhead_anchor_sec = 88.0;
        ui.playhead_anchor_inst = Instant::now();
        ui.bili_video_stage.liked = true;
        ui.bili_video_stage.is_favored = true;
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_stage.comments = sample_rich_bili_comments();
        ui.bili_video_stage.comments_total = Some(1840);

        // Seed synthetic inline emote bitmaps so proofs render real emote imagery end-to-end.
        assert!(r.insert_artwork_bytes(
            TEST_EMOTE_DOGE_URL.to_string(),
            &synthetic_emote_bmp(false),
            false
        ));
        assert!(r.insert_artwork_bytes(
            TEST_EMOTE_ZAN_URL.to_string(),
            &synthetic_emote_bmp(true),
            false
        ));

        // Proof 1: 16:9 Widescreen + YouTube bottom ambient glow + rich comment emotes/links + ThumbsUp
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let h_full = ui.bili_video_stage.player_rect.h;
        assert!(!ui.bili_video_stage.pip_active);
        assert!(
            ui.bili_video_stage.anim_player_rad.abs() < 0.01,
            "video canvas must have zero corner radius, got {}",
            ui.bili_video_stage.anim_player_rad
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|hr| matches!(hr.action, UiAction::OpenCommentLink(CommentLinkTarget::BiliVideo(_)))),
            "BV comment link must be clickable on initial view"
        );
        save(r, "01_bili_16x9_ambient_and_rich_comments.png");

        // Proof 6: Low-opacity danmaku (35% opacity) over bright video frame (zero gray outline smudge!)
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_bright_video_frame_bgra(640, 360));
        ui.bili_video_stage.danmaku_enabled = true;
        ui.settings.bili_danmaku_opacity = 0.35;
        ui.bili_video_stage.danmaku_config.enabled = true;
        ui.bili_video_stage.danmaku_config.opacity = 0.35;
        ui.bili_video_stage.danmaku_items = sample_dense_danmaku_48(88.0);
        ui.bili_video_stage.danmaku_rev = ui.bili_video_stage.danmaku_rev.wrapping_add(1);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "06_bili_low_opacity_danmaku_35pct.png");
        ui.bili_video_stage.danmaku_items.clear();
        ui.bili_video_stage.danmaku_rev = ui.bili_video_stage.danmaku_rev.wrapping_add(1);
        ui.settings.bili_danmaku_opacity = 0.92;
        ui.bili_video_stage.danmaku_config.opacity = 0.92;
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));

        // Proof 2: The scroll-controlled PiP morph can rest halfway and finishes at the top of the
        // right recommendation column, pushing the related list down while comments stay full width.
        let trans_end = bili_pip_transition_distance(
            h_full,
            ui.bili_video_stage.left_meta_block_h,
            ui.bili_video_stage.left_max_scroll_y,
        );
        let half_scroll = trans_end * 0.5;
        ui.bili_video_stage.left_scroll_target_y = half_scroll;
        ui.bili_video_stage.left_scroll_y = half_scroll;
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let mid_t = ui.bili_video_stage.pip_visual_t;
        let mid_r = ui.bili_video_stage.player_rect;
        assert!(
            (mid_t - 0.5).abs() <= 0.08,
            "stopping the scroll halfway must leave the PiP morph halfway (trans_end={trans_end:.1}, t={mid_t:.3})"
        );
        assert!(
            mid_r.w < h_full * (16.0 / 9.0) - 20.0 && mid_r.w > 0.0,
            "halfway scroll must show a mid-size player: mid={mid_r:?}, full_h={h_full}"
        );

        ui.bili_video_stage.left_scroll_target_y = trans_end;
        ui.bili_video_stage.left_scroll_y = trans_end;
        for _ in 0..4 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let pip_r = ui.bili_video_stage.player_rect;
        let right_r = ui.bili_video_stage.right_scroll_rect;
        let pip_info_r = ui.bili_video_stage.pip_info_rect;
        assert!(ui.bili_video_stage.pip_active, "scrolling through metadata must settle into the right-column Floating PiP");
        assert!(
            pip_r.h <= h_full * 0.56 + 1.0
                && ((pip_r.w / pip_r.h) - (16.0 / 9.0)).abs() <= 0.06,
            "16:9 Floating PiP must preserve aspect ratio (zero black bars): full_h={h_full}, pip={pip_r:?}"
        );
        assert!(
            pip_r.x >= right_r.x + 2.0 && pip_r.right() <= right_r.right() - 2.0
                && (pip_r.y - (right_r.y + 4.0)).abs() <= 2.0,
            "Floating PiP must occupy the top of the right recommendation column: pip={pip_r:?}, right={right_r:?}"
        );
        assert!(
            pip_info_r.w >= 240.0 && pip_info_r.y >= pip_r.bottom() + 2.0
                && pip_info_r.y <= pip_r.bottom() + 18.0
                && pip_info_r.right() <= right_r.right() + 1.0,
            "video info/description/actions must sit under the PiP in the right column: pip={pip_r:?}, pip_info={pip_info_r:?}"
        );
        assert!(
            ui.bili_video_stage.left_scroll_rect.w > 0.0
                && ui.bili_video_stage.left_scroll_rect.right() <= right_r.x + 1.0,
            "comments must keep their full left-column width, strictly left of the PiP/meta column"
        );
        assert!(
            ui.bili_video_stage.left_max_scroll_y > 0.0,
            "the full-width left comment flow must remain scrollable"
        );
        assert!(
            ui.hit_regions.iter().any(|hr| matches!(hr.action, UiAction::ToggleBiliVideoLike)
                && pip_info_r.contains(hr.rect.center_x(), hr.rect.center_y())),
            "Like action must sit inside right-side pip_info_rect during scroll-down PiP"
        );
        assert!(
            ui.hit_regions.iter().any(|hr| matches!(hr.action, UiAction::ToggleBiliVideoDesc)
                && pip_info_r.contains(hr.rect.center_x(), hr.rect.center_y())),
            "Description toggle must sit inside right-side pip_info_rect during scroll-down PiP"
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|hr| matches!(hr.action, UiAction::ExpandBiliPiP)),
            "Floating PiP must expose ExpandBiliPiP restore button"
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|hr| matches!(hr.action, UiAction::OpenCommentLink(CommentLinkTarget::Timestamp(_)))),
            "timestamp comment link must be clickable"
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|hr| matches!(hr.action, UiAction::OpenCommentLink(CommentLinkTarget::Url(_)))),
            "URL / jump_url comment link must be clickable"
        );
        // Comment links stay in the full-width left column; only the right column holds the PiP/meta.
        for hr in &ui.hit_regions {
            if matches!(hr.action, UiAction::OpenCommentLink(_)) {
                assert!(
                    hr.rect.right() <= ui.bili_video_stage.left_scroll_rect.right() + 1.0
                        && hr.rect.right() <= right_r.x + 1.0,
                    "comment links must stay in the full-width left column without overlapping the right PiP/meta: comment={:?}, right={right_r:?}",
                    hr.rect
                );
            }
        }
        save(r, "02_bili_16x9_comment_scroll_pip.png");

        // Clicking ExpandBiliPiP restores docked player
        ui.execute_action(UiAction::ExpandBiliPiP);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(!ui.bili_video_stage.pip_active);

        // Verify clicking timestamp link jumps playhead
        ui.execute_action(UiAction::OpenCommentLink(CommentLinkTarget::Timestamp(88.0)));
        assert!((ui.smtc.position_sec - 88.0).abs() < 1.0);
        ui.bili_video_stage.shortcut_osd = None;

        // Proof 3: 1:1 Square video fills edge-to-edge with ZERO black bars!
        ui.bili_video_stage.left_scroll_target_y = 0.0;
        ui.bili_video_stage.left_scroll_y = 0.0;
        ui.bili_video_engine
            .inject_test_frame(480, 480, synthetic_bright_video_frame_bgra(480, 480));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1080, 1080));
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1080, 1080));
        for _ in 0..4 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let sq_r = ui.bili_video_stage.player_rect;
        assert!(
            ((sq_r.w / sq_r.h) - 1.0).abs() <= 0.03,
            "1:1 player rect must match exact 1:1 ratio: {sq_r:?}"
        );
        // Sample inner left/right/top/bottom edges of 1:1 player backbuffer to prove zero black bars!
        let (bw, bh, bgra) = r.readback_backbuffer_bgra().expect("readback 1:1 proof");
        for (px, py) in [
            ((sq_r.x + 14.0) as u32, (sq_r.center_y()) as u32),
            ((sq_r.right() - 14.0) as u32, (sq_r.center_y()) as u32),
            ((sq_r.center_x()) as u32, (sq_r.y + 14.0) as u32),
            ((sq_r.center_x()) as u32, (sq_r.bottom() - 62.0) as u32),
        ] {
            if px < bw && py < bh {
                let idx = ((py as usize) * (bw as usize) + (px as usize)) * 4;
                let lum = bgra[idx] as u32 + bgra[idx + 1] as u32 + bgra[idx + 2] as u32;
                assert!(
                    lum > 220,
                    "1:1 edge pixel ({px},{py}) must contain bright video content with zero black bars, got rgb=({},{},{})",
                    bgra[idx + 2], bgra[idx + 1], bgra[idx]
                );
            }
        }
        save(r, "03_bili_1x1_edge_to_edge.png");

        // Verify smooth critically-damped player rect transition when switching 1:1 -> 16:9 (reduce_motion = false)
        ui.settings.reduce_motion = false;
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));
        ui.step_and_render_ex(r, 0.016, false);
        let mid_r = ui.bili_video_stage.anim_player_rect;
        let tgt_r = ui.bili_video_stage.target_player_rect;
        assert!(
            (mid_r.w - sq_r.w).abs() > 1.0 && (mid_r.w - tgt_r.w).abs() > 1.0,
            "switching aspect ratios must animate smoothly instead of snapping: prev={sq_r:?}, mid={mid_r:?}, tgt={tgt_r:?}"
        );
        for _ in 0..80 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(
            (ui.bili_video_stage.anim_player_rect.w - tgt_r.w).abs() <= 1.0
                && (ui.bili_video_stage.anim_player_rect.h - tgt_r.h).abs() <= 1.0,
            "aspect ratio spring transition must settle cleanly to target"
        );
        ui.settings.reduce_motion = true;

        // Verify Portrait TikTok mouse-drag swipe & scroll-mode toggle at 1280x820
        ui.bili_video_stage.left_scroll_target_y = 0.0;
        ui.bili_video_stage.left_scroll_y = 0.0;
        ui.bili_video_engine
            .inject_test_frame(360, 640, synthetic_video_frame_bgra(360, 640, 2));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1080, 1920));
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1080, 1920));
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert_eq!(ui.bili_video_stage.active_aspect_class, BiliVideoAspectClass::Portrait);

        let pr = ui.bili_video_stage.player_rect;
        let orig_id = ui.smtc.adam_id.clone();
        ui.on_mouse_down(pr.center_x(), pr.center_y() + 60.0);
        assert!(matches!(ui.active_drag, Some(ActiveDrag::BiliPortraitSwipe { .. })));
        ui.on_mouse_move(pr.center_x(), pr.center_y() - 50.0);
        ui.on_mouse_up(pr.center_x(), pr.center_y() - 50.0);
        assert_ne!(ui.smtc.adam_id, orig_id, "upward portrait swipe must switch to next video");
        assert_eq!(ui.bili_video_stage.portrait_history_stack.len(), 1);

        ui.on_mouse_down(pr.center_x(), pr.center_y() - 50.0);
        ui.on_mouse_move(pr.center_x(), pr.center_y() + 50.0);
        ui.on_mouse_up(pr.center_x(), pr.center_y() + 50.0);
        assert_eq!(ui.smtc.adam_id, orig_id, "downward portrait swipe must restore previous video");

        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1080, 1920));
        ui.bili_video_stage.portrait_last_wheel_switch_at = None;
        ui.mouse_pos = (pr.center_x(), pr.center_y());
        assert!(!ui.settings.bili_portrait_scroll_volume);
        ui.on_wheel(-1.0);
        assert_ne!(ui.smtc.adam_id, orig_id, "wheel down in portrait default mode must switch video");

        let switched_id = ui.smtc.adam_id.clone();
        ui.execute_action(UiAction::ToggleBiliPortraitScrollMode);
        assert!(ui.settings.bili_portrait_scroll_volume);
        ui.settings.playback_volume = 0.50;
        ui.smtc.volume = Some(0.50);
        ui.on_wheel(1.0);
        assert_eq!(ui.smtc.adam_id, switched_id, "scroll-volume mode must not switch video on wheel");
        assert!((ui.settings.playback_volume - 0.55).abs() < 0.01);

        // Proof 5: Long-press Right Arrow 2.0x speed-boost capsule over 16:9 live video
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_stage.comments = sample_rich_bili_comments();
        ui.bili_video_stage.right_key_down_at =
            Some(Instant::now() - std::time::Duration::from_millis(350));
        ui.step_bili_video_hold_shortcuts();
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "05_bili_speed_boost_2x_osd.png");
        ui.release_bili_speed_boost();
        assert_eq!(r.total_d2d_end_draw_errors(), 0, "zero D2D EndDraw errors across 1280x820 proofs");
    });

    // Proof 4: Maximized 1920x1040 Portrait 3-column with uncapped video height, exterior 50px action dock,
    // AND visible vertical Volume capsule popover!
    with_renderer_sized(1920, 1040, 1.0, |r| {
        let proof_dir = std::env::var_os("AMLIGHT_BILI_VIDEO_PROOF_DIR").map(PathBuf::from);
        let mut ui = AppUi::new(0);
        ui.settings.theme_mode = AppThemeMode::Dark;
        Theme::set_light_mode(false);
        r.set_light_mode(false);
        open_stage(&mut ui, 1000);
        ui.smtc.duration_sec = 248.0;
        ui.smtc.position_sec = 42.0;
        ui.playhead_anchor_sec = 42.0;
        ui.playhead_anchor_inst = Instant::now();
        ui.settings.playback_volume = 0.68;
        ui.smtc.volume = Some(0.68);
        ui.bili_video_stage.liked = true;
        ui.bili_video_stage.is_favored = true;
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1080, 1920));
        ui.bili_video_stage.comments = sample_rich_bili_comments();
        ui.bili_video_stage.comments_total = Some(1840);
        ui.bili_video_engine
            .inject_test_frame(540, 960, synthetic_video_frame_bgra(540, 960, 2));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1080, 1920));
        // Hover inside player so embedded HUD + volume button are active, then open vertical Volume popover!
        ui.mouse_pos = (960.0, 520.0);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(
            ui.bili_video_stage.volume_btn_rect.w > 10.0,
            "portrait embedded bar must expose volume button"
        );
        let vol_anchor = ui.bili_video_stage.volume_btn_rect;
        ui.on_mouse_move(vol_anchor.center_x(), vol_anchor.center_y());
        ui.on_mouse_down(vol_anchor.center_x(), vol_anchor.center_y());
        ui.on_mouse_up(vol_anchor.center_x(), vol_anchor.center_y());
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert_eq!(ui.bili_video_stage.active_popover, Some(BiliVideoPopover::Volume));
        let full_pr = ui.bili_video_stage.player_rect;
        assert!(
            full_pr.y <= 0.5 && (full_pr.bottom() - 1040.0).abs() <= 1.0,
            "wide-window Portrait video must cover top bar (y=0) and touch bottom edge (1040): {full_pr:?}"
        );
        assert!(
            full_pr.x >= 200.0 && (1920.0 - full_pr.right()) >= 372.0,
            "full-bleed Portrait video must keep side top-bar controls unobstructed: {full_pr:?}"
        );
        assert!(
            ui.is_interactive_at(full_pr.center_x(), 12.0),
            "top strip of full-bleed Portrait video must remain interactive (not HTCAPTION)"
        );
        if let Some(ref d) = proof_dir {
            let _ = std::fs::create_dir_all(d);
            r.save_backbuffer_to_png(&d.join("04_bili_portrait_1920_maximized_volume.png"))
                .expect("save portrait maximized proof");
        }

        // Verify left & right outer blank margin scrolling + visual margin indicator feedback on 1920x1040 16:9
        ui.bili_video_stage.active_popover = None;
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_stage.comments = sample_rich_comments_20();
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));
        ui.bili_video_stage.left_scroll_y = 0.0;
        ui.bili_video_stage.left_scroll_target_y = 0.0;
        ui.bili_video_stage.right_scroll_y = 0.0;
        ui.bili_video_stage.right_scroll_target_y = 0.0;
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(
            ui.bili_video_stage.left_scroll_rect.x >= 80.0,
            "1920x1040 16:9 must have wide left outer blank margin: {:?}",
            ui.bili_video_stage.left_scroll_rect
        );
        ui.mouse_pos = (16.0, 500.0);
        ui.on_wheel(-1.0);
        assert!(
            ui.bili_video_stage.left_scroll_target_y > 0.0
                && ui.bili_video_stage.left_scroll_hold_sec > 0.5,
            "scrolling in left outer blank margin must scroll left column without drawing a left edge bar"
        );
        ui.mouse_pos = (1904.0, 500.0);
        ui.on_wheel(-1.0);
        assert!(
            ui.bili_video_stage.right_margin_flash_t > 0.5,
            "scrolling in right outer blank margin must trigger right margin visual feedback"
        );
        ui.step_and_render_ex(r, 0.016, false);
        // Verify NO pink edge progress bar is painted along the far-left blank margin (x=4..9)
        let (bw, bh, bgra) = r.readback_backbuffer_bgra().expect("readback margin scroll proof");
        let mut left_pink_px = 0u32;
        for py in 80..(bh.saturating_sub(40)) {
            for px in 4..10u32.min(bw) {
                let idx = ((py as usize) * (bw as usize) + (px as usize)) * 4;
                let (b, g, red) = (bgra[idx] as i32, bgra[idx + 1] as i32, bgra[idx + 2] as i32);
                if red - g > 40 && red > 140 && b > 60 {
                    left_pink_px += 1;
                }
            }
        }
        assert_eq!(
            left_pink_px, 0,
            "left outer blank margin must NOT render a left-edge progress bar (found {left_pink_px} pink pixels)"
        );
        if let Some(ref d) = proof_dir {
            r.save_backbuffer_to_png(&d.join("15_bili_margin_scroll_feedback.png"))
                .expect("save margin scroll feedback proof");
        }
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
    });
}

#[test]
fn hidpi_175_settings_backdrop_blur_full_viewport_proof() {
    // Reproduces Screenshot 1: start on 100% DPI monitor, switch to 175% DPI (2000x1184 physical),
    // render high-contrast Bili Home thumbnails across the viewport, then open Settings overlay and
    // verify the bottom-right region past x=1/1.75 (57.1%) and y=1/1.75 (57.1%) is fully blurred.
    with_renderer_sized(1280, 820, 1.0, |r| {
        let mut ui = AppUi::new(0);
        ui.settings.language = AppLanguage::ZhCn;
        i18n::set_active_language(AppLanguage::ZhCn);
        ui.settings.reduce_motion = true;
        ui.settings.theme_mode = AppThemeMode::Dark;
        Theme::set_light_mode(false);
        r.set_light_mode(false);
        ui.settings.playback_backend = PlaybackBackend::Bilibili;
        ui.playing_backend = Some(PlaybackBackend::Bilibili);
        ui.route = PageRoute::Home;

        // Seed vibrant high-contrast checkerboard thumbnails across Bilibili Home feed cards
        let checker = synthetic_checkerboard_bmp(320, 180, 8);
        let mut items = Vec::new();
        for i in 0..16 {
            let url = format!("https://test.local/checker_card_{i}.bmp");
            assert!(r.insert_artwork_bytes(url.clone(), &checker, false));
            items.push(BiliFeedVideoItem {
                bvid: format!("BV1hiDPI{i:04}"),
                cid: Some(1000 + i as u64),
                title: format!("高对比度测试视频卡片 #{i} HiDPI 175% 模糊校验"),
                author: format!("测试UP主{i}"),
                cover_url: Some(url),
                play_count: 120_000 + i as u64 * 1000,
                danmaku_count: 800,
                duration_sec: 215.0,
                track_input: track(&format!("bili:BV1hiDPI{i:04}:{}", 1000 + i), "HiDPI Test"),
                ..Default::default()
            });
        }
        ui.bili_home.feed_items = items;

        // Render one frame at 1.0x DPI, then simulate switching to a 175% DPI monitor (2000x1184 physical)
        ui.step_and_render_ex(r, 0.016, false);
        r.resize(2000, 1184, 1.75);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }

        let (bw, bh, before_bgra) = r.readback_backbuffer_bgra().expect("readback before settings");
        assert_eq!((bw, bh), (2000, 1184));
        // Right-hand strip strictly outside Settings modal AND past 1/1.75 = 57.1% crop line!
        let strip_x0 = (bw as f32 * 0.85) as u32;
        let strip_x1 = (bw as f32 * 0.98) as u32;
        let strip_y0 = (bh as f32 * 0.25) as u32;
        let strip_y1 = (bh as f32 * 0.85) as u32;
        let sharp_energy = region_edge_energy(&before_bgra, bw, bh, strip_x0, strip_y0, strip_x1, strip_y1);
        assert!(
            sharp_energy > 25.0,
            "baseline unblurred right-side cards must contain sharp edges, got {sharp_energy:.2}"
        );

        // Open Settings overlay -> backdrop blur must cover the full 2000x1184 physical viewport!
        ui.open_settings_overlay(None);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let (aw, ah, after_bgra) = r.readback_backbuffer_bgra().expect("readback after settings");
        assert_eq!((aw, ah), (2000, 1184));
        let blurred_energy = region_edge_energy(&after_bgra, aw, ah, strip_x0, strip_y0, strip_x1, strip_y1);
        let mut bottom_hdiff_sum = 0.0f64;
        let mut bottom_hdiff_cnt = 0u64;
        for py in (ah.saturating_sub(6))..ah {
            for px in ((aw as f32 * 0.28) as u32)..((aw as f32 * 0.96) as u32) {
                let i = ((py as usize) * (aw as usize) + (px as usize)) * 4;
                let ir = ((py as usize) * (aw as usize) + ((px + 1) as usize)) * 4;
                bottom_hdiff_sum += ((after_bgra[i] as i32 - after_bgra[ir] as i32).abs()
                    + (after_bgra[i + 1] as i32 - after_bgra[ir + 1] as i32).abs()
                    + (after_bgra[i + 2] as i32 - after_bgra[ir + 2] as i32).abs()) as f64;
                bottom_hdiff_cnt += 1;
            }
        }
        let bottom_edge_hdiff = bottom_hdiff_sum / bottom_hdiff_cnt.max(1) as f64;
        let reduction = 1.0 - (blurred_energy / sharp_energy);
        eprintln!(
            "HIDPI_175_SETTINGS_BLUR sharp_energy={sharp_energy:.2} blurred_energy={blurred_energy:.2} reduction={:.1}% bottom_edge_hdiff={bottom_edge_hdiff:.2}",
            reduction * 100.0
        );
        if let Some(d) = std::env::var_os("AMLIGHT_BILI_VIDEO_PROOF_DIR").map(PathBuf::from) {
            let _ = std::fs::create_dir_all(&d);
            r.save_backbuffer_to_png(&d.join("07_hidpi_175_settings_backdrop_blur.png"))
                .expect("save hidpi 175 settings blur proof");
        }
        assert!(
            reduction >= 0.55,
            "175% DPI Settings backdrop blur must blur right/bottom strip past 1/1.75! sharp={sharp_energy:.2}, blurred={blurred_energy:.2}"
        );
        assert!(
            bottom_edge_hdiff < 2.0,
            "175% DPI Settings backdrop blur must have zero unblurred bottom-edge bleed (BORDER_MODE_HARD), got bottom_edge_hdiff={bottom_edge_hdiff:.2}"
        );
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
    });
}

/// Deterministic release-mode benchmark for scrolling Bilibili comments with 48 simultaneous
/// outlined danmaku + 20 rich comments (inline emotes, timestamps, BV links, URLs) + live video.
#[test]
fn bili_comments_scroll_perf_benchmark_48dm_20rich() {
    use super::page_bili_video::bili_pip_transition_distance;
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        ui.settings.theme_mode = AppThemeMode::Dark;
        Theme::set_light_mode(false);
        r.set_light_mode(false);
        open_stage(&mut ui, 1000);
        ui.settings.reduce_motion = false;
        ui.smtc.duration_sec = 248.0;
        ui.smtc.position_sec = 88.0;
        ui.playhead_anchor_sec = 88.0;
        ui.playhead_anchor_inst = Instant::now();
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_stage.comments = sample_rich_comments_20();
        ui.bili_video_stage.comments_total = Some(1840);
        ui.bili_video_stage.danmaku_enabled = true;
        ui.settings.bili_danmaku_opacity = 0.65;
        ui.bili_video_stage.danmaku_config.enabled = true;
        ui.bili_video_stage.danmaku_config.opacity = 0.65;
        ui.bili_video_stage.danmaku_items = sample_dense_danmaku_48(88.0);
        ui.bili_video_stage.danmaku_rev = ui.bili_video_stage.danmaku_rev.wrapping_add(1);
        assert!(r.insert_artwork_bytes(
            TEST_EMOTE_DOGE_URL.to_string(),
            &synthetic_emote_bmp(false),
            false
        ));
        assert!(r.insert_artwork_bytes(
            TEST_EMOTE_ZAN_URL.to_string(),
            &synthetic_emote_bmp(true),
            false
        ));
        let frame_a = synthetic_video_frame_bgra(640, 360, 0);
        let frame_b = synthetic_video_frame_bgra(640, 360, 1);
        ui.bili_video_engine.inject_test_frame(640, 360, frame_a.clone());
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));

        // Initial layout frame to populate left_max_scroll_y before scrolling into Floating PiP
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, true);
        }
        // Scroll to the lowered PiP position and warm up caches (danmaku sprites + rich comment layout cache)
        let full_h = ui.bili_video_stage.player_rect.h;
        let pip_scroll = bili_pip_transition_distance(
            full_h,
            ui.bili_video_stage.left_meta_block_h,
            ui.bili_video_stage.left_max_scroll_y,
        );
        ui.bili_video_stage.left_scroll_target_y = pip_scroll;
        ui.bili_video_stage.left_scroll_y = pip_scroll;
        for f in 0..75 {
            ui.smtc.position_sec = 88.0 + (f as f64) * 0.016;
            ui.playhead_anchor_sec = ui.smtc.position_sec;
            ui.playhead_anchor_inst = Instant::now();
            ui.step_and_render_ex(r, 0.016, true);
        }
        assert!(ui.bili_video_stage.pip_active, "warmup must enter Floating PiP");
        assert!(
            !ui.bili_video_stage.has_active_player_layout_anim(),
            "warmup must fully settle the scroll-driven Floating PiP before benchmark measurement"
        );

        let dm_rebuilds_before = ui.bili_video_stage.danmaku_cache.rebuild_count();
        let comment_builds_before = ui.bili_video_stage.rich_comment_layout_builds;

        let runs = 7usize;
        let frames_per_run = 60usize;
        let mut wall_us_runs = Vec::with_capacity(runs);
        let mut cpu_us_runs = Vec::with_capacity(runs);
        for run in 0..runs {
            let wall0 = Instant::now();
            let cpu0 = thread_cpu_ms();
            for f in 0..frames_per_run {
                let phase = ((run * frames_per_run + f) % 120) as f32;
                let scroll_y = (pip_scroll + (phase * 7.5).min(300.0))
                    .min(ui.bili_video_stage.left_max_scroll_y.max(pip_scroll));
                ui.bili_video_stage.left_scroll_target_y = scroll_y;
                ui.bili_video_stage.left_scroll_y = scroll_y;
                ui.smtc.position_sec = 88.8 + (f as f64) * 0.016;
                ui.playhead_anchor_sec = ui.smtc.position_sec;
                ui.playhead_anchor_inst = Instant::now();
                if f % 2 == 0 {
                    ui.bili_video_engine.inject_test_frame(
                        640,
                        360,
                        if (f / 2) % 2 == 0 { frame_a.clone() } else { frame_b.clone() },
                    );
                }
                ui.step_and_render_ex(r, 0.016, true);
            }
            let wall_us = wall0.elapsed().as_secs_f64() * 1_000_000.0 / frames_per_run as f64;
            let cpu_us = (thread_cpu_ms() - cpu0) * 1_000.0 / frames_per_run as f64;
            wall_us_runs.push(wall_us);
            cpu_us_runs.push(cpu_us);
        }

        let dm_rebuilds_during = ui.bili_video_stage.danmaku_cache.rebuild_count() - dm_rebuilds_before;
        let comment_builds_during = ui.bili_video_stage.rich_comment_layout_builds - comment_builds_before;

        wall_us_runs.sort_by(|a, b| a.total_cmp(b));
        cpu_us_runs.sort_by(|a, b| a.total_cmp(b));
        let med_wall = wall_us_runs[runs / 2];
        let med_cpu = cpu_us_runs[runs / 2];
        let p95_wall = wall_us_runs[runs - 1];
        let p95_cpu = cpu_us_runs[runs - 1];
        eprintln!(
            "BILI_SCROLL_BENCH_48DM_20RICH runs={runs} frames_per_run={frames_per_run} \
             wall_us_per_frame=[min={:.0}, med={:.0}, max={:.0}] \
             cpu_us_per_frame=[min={:.0}, med={:.0}, max={:.0}] \
             dm_rebuilds={dm_rebuilds_during} comment_layout_builds={comment_builds_during} \
             d2d_errors={}",
            wall_us_runs[0],
            med_wall,
            p95_wall,
            cpu_us_runs[0],
            med_cpu,
            p95_cpu,
            r.total_d2d_end_draw_errors()
        );

        assert_eq!(dm_rebuilds_during, 0, "steady-state comment scroll must trigger 0 danmaku timeline rebuilds");
        assert_eq!(comment_builds_during, 0, "steady-state comment scroll must trigger 0 rich comment layout rebuilds");
        assert_eq!(r.total_d2d_end_draw_errors(), 0, "zero D2D EndDraw errors during scroll benchmark");
    });
}

fn feed(n: usize) -> Vec<BiliFeedVideoItem> {
    let titles = [
        "【4K 现场】夏夜音乐节全程回放：从日落唱到星光，安可三首一刀未剪",
        "十分钟看懂混音",
        "How a grand piano is made, from the forest to the concert hall (full documentary)",
        "录音棚的一天",
        "把旧吉他修到能上台：换弦、调桥、打磨品丝，新手也能跟着做的完整教程",
    ];
    (0..n)
        .map(|i| BiliFeedVideoItem {
            bvid: format!("BVfeed{i:06}"),
            title: titles[i % titles.len()].to_string(),
            author: ["午夜录音室", "UP 小林", "Studio North"][i % 3].to_string(),
            cover_url: Some(format!("https://test.local/cover/{}.bmp", i % 6)),
            duration_sec: 65.0 + 247.0 * i as f64,
            play_count: 1_200 + 38_000 * i as u64,
            danmaku_count: 40 + 900 * i as u64,
            pubdate: 1_764_411_420,
            reason: (i % 4 == 1).then(|| "3万点赞".to_string()),
            track_input: track(&format!("bili:BVfeed{i:06}"), titles[i % titles.len()]),
            ..Default::default()
        })
        .collect()
}

fn home_ui(n: usize) -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.language = AppLanguage::ZhCn;
    i18n::set_active_language(AppLanguage::ZhCn);
    ui.settings.reduce_motion = false;
    ui.settings.playback_backend = PlaybackBackend::Bilibili;
    ui.settings.bili_ui_mode = BiliUiMode::Video;
    ui.route = PageRoute::Home;
    ui.is_window_focused = true;
    ui.bili_home.feed_items = feed(n);
    ui
}

/// Draws frames until nothing moves any more and returns how many it took.
fn frames_to_rest(ui: &mut AppUi, r: &mut D2DRenderer) -> usize {
    for n in 0..400 {
        ui.step_and_render_ex(r, 0.016, false);
        if !ui.has_settling_toggle && !ui.has_settling_hover {
            return n;
        }
    }
    panic!("still moving after 400 frames");
}

#[test]
fn bili_carousel_turns_comes_to_rest_and_waits_under_the_pointer() {
    with_renderer(|r| {
        let mut ui = home_ui(30);
        frames_to_rest(&mut ui, r);
        let hero = ui.bili_home.carousel_rect;
        assert!(hero.w > 300.0, "{hero:?}");
        assert!(ui.marquee_next_wake_ms().is_some(), "an idle window must wake for the next slide");

        // Back from the first slide goes round the short way and lands exactly on the last.
        ui.execute_action(UiAction::BiliCarouselStep(-1));
        ui.step_and_render_ex(r, 0.016, false);
        assert!(ui.bili_home.carousel_pos.value < 0.0, "must not run through all slides");
        assert!(ui.has_settling_toggle);
        let mut n = 0;
        while n < 400 && (ui.has_settling_toggle || ui.has_settling_hover) {
            // The wait for the next slide is real time, which must not run out while a slow machine draws.
            ui.bili_home.carousel_last_advance = Instant::now();
            ui.step_and_render_ex(r, 0.016, false);
            n += 1;
        }
        assert!((5..120).contains(&n), "{n} frames");
        assert_eq!(ui.bili_home.carousel_pos.value, 4.0);

        // Time is up, but the pointer rests on it. After it leaves the full wait starts again.
        ui.bili_home.carousel_last_advance = Instant::now() - std::time::Duration::from_secs(30);
        ui.mouse_pos = (hero.center_x(), hero.y + 60.0);
        ui.step_and_render_ex(r, 0.016, false);
        ui.mouse_pos = (-9999.0, -9999.0);
        frames_to_rest(&mut ui, r);
        assert_eq!(ui.bili_home.carousel_idx, 4);
        assert!(ui.marquee_next_wake_ms().is_some_and(|ms| ms > 4_000));
        ui.bili_home.carousel_last_advance = Instant::now() - std::time::Duration::from_secs(30);
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(ui.bili_home.carousel_idx, 0);
    });
}

#[test]
fn bili_carousel_drag_turns_the_page_and_a_click_plays_the_slide() {
    with_renderer(|r| {
        let mut ui = home_ui(30);
        frames_to_rest(&mut ui, r);
        let hero = ui.bili_home.carousel_rect;
        let (x, y) = (hero.center_x(), hero.y + 80.0);
        ui.on_mouse_down(x, y);
        ui.on_mouse_move(x - 90.0, y);
        ui.step_and_render_ex(r, 0.016, false);
        assert!((ui.bili_home.carousel_pos.value - 90.0 / hero.w).abs() < 0.01, "follows the pointer");
        ui.on_mouse_up(x - 90.0, y);
        assert_eq!(ui.bili_home.carousel_idx, 1);
        assert_ne!(ui.smtc.adam_id.as_deref(), Some("bili:BVfeed000000"), "a drag must not play");
        frames_to_rest(&mut ui, r);
        ui.on_mouse_down(x, y);
        ui.on_mouse_up(x + 1.0, y);
        assert_eq!(ui.smtc.adam_id.as_deref(), Some("bili:BVfeed000001"));
    });
}

#[test]
fn bili_player_bar_and_menus_fade_and_settle_while_paused() {
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        open_stage(&mut ui, 1000);
        ui.settings.reduce_motion = false;
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.smtc.status = "Paused".to_string();
        for _ in 0..120 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        // Pausing with the bar hidden: it has to come back completely, without a mouse move.
        ui.bili_video_stage.hud_alpha = 0.0;
        assert!(ui.bili_video_stage.is_animating(false, false));
        // An open menu closes softly and takes no clicks on the way.
        ui.execute_action(UiAction::ToggleBiliVideoPopover(BiliVideoPopover::Quality));
        for _ in 0..60 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(ui.bili_video_stage.popover_rect.w > 100.0);
        ui.execute_action(UiAction::CloseBiliVideoPopover);
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(ui.bili_video_stage.popover_shown, Some(BiliVideoPopover::Quality));
        assert!(!ui
            .hit_regions
            .iter()
            .any(|h| matches!(h.action, UiAction::SetBiliVideoMaxHeight(_))));
        for _ in 0..200 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert_eq!(ui.bili_video_stage.hud_alpha, 1.0);
        assert_eq!(ui.bili_video_stage.popover_shown, None);
        assert!(!ui.bili_video_stage.is_animating(false, false));
        assert!(!ui.has_settling_toggle && !ui.has_settling_hover, "paused page must come to rest");
    });
}

#[test]
fn bili_long_comment_opens_and_folds() {
    with_renderer(|r| {
        let mut ui = AppUi::new(0);
        open_stage(&mut ui, 1000);
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        let mut items = sample_rich_bili_comments();
        items[0].content = "很长的评论，一行接着一行。".repeat(60);
        ui.bili_video_stage.comments = items;
        ui.step_and_render_ex(r, 0.016, false);
        let bottom = ui.bili_video_stage.left_max_scroll_y;
        ui.bili_video_stage.left_scroll_y = bottom;
        ui.bili_video_stage.left_scroll_target_y = bottom;
        let mut more = None;
        while more.is_none() && ui.bili_video_stage.left_scroll_y > 0.0 {
            ui.step_and_render_ex(r, 0.016, false);
            more = ui.hit_regions.iter().find_map(|h| match &h.action {
                UiAction::ToggleBiliCommentExpand(id) => Some(id.clone()),
                _ => None,
            });
            let up = (ui.bili_video_stage.left_scroll_y - 80.0).max(0.0);
            ui.bili_video_stage.left_scroll_y = up;
            ui.bili_video_stage.left_scroll_target_y = up;
        }
        assert_eq!(more.as_deref(), Some("rc-1"));
        // Measure again at this scroll place with the stable full-width comment column.
        ui.step_and_render_ex(r, 0.016, false);
        let folded = ui.bili_video_stage.left_max_scroll_y;
        ui.execute_action(UiAction::ToggleBiliCommentExpand("rc-1".to_string()));
        ui.step_and_render_ex(r, 0.016, false);
        assert!(ui.bili_video_stage.left_max_scroll_y > folded + 60.0);
        ui.execute_action(UiAction::ToggleBiliCommentExpand("rc-1".to_string()));
        ui.step_and_render_ex(r, 0.016, false);
        assert!((ui.bili_video_stage.left_max_scroll_y - folded).abs() < 1.0);
    });
}

/// Pictures of the Bilibili pages for looking at: set AM_LIGHT_BILI_SHOTS to a folder.
#[test]
#[ignore = "writes pictures to AM_LIGHT_BILI_SHOTS"]
fn bili_page_pictures() {
    let Some(dir) = std::env::var_os("AM_LIGHT_BILI_SHOTS").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("picture folder");
    with_renderer(|r| {
        for i in 0..6u32 {
            let bmp = encode_bgra_bmp(480, 270, &synthetic_video_frame_bgra(480, 270, (i % 3) as u8));
            for large in [false, true] {
                r.insert_artwork_bytes(format!("https://test.local/cover/{i}.bmp"), &bmp, large);
            }
        }
        r.insert_artwork_bytes(TEST_EMOTE_DOGE_URL.to_string(), &synthetic_emote_bmp(false), false);
        r.insert_artwork_bytes(TEST_EMOTE_ZAN_URL.to_string(), &synthetic_emote_bmp(true), false);
        let save = |r: &mut D2DRenderer, name: &str| {
            r.save_backbuffer_to_png(&dir.join(format!("{name}.png"))).expect("save png");
        };
        let light = |ui: &mut AppUi, r: &mut D2DRenderer, on: bool| {
            ui.settings.theme_mode = if on { AppThemeMode::Light } else { AppThemeMode::Dark };
            Theme::set_light_mode(on);
            r.set_light_mode(on);
        };

        // Home: at rest, half way to the next slide, a card under the pointer, loading.
        for (theme, on) in [("dark", false), ("light", true)] {
            let mut ui = home_ui(30);
            light(&mut ui, r, on);
            for _ in 0..60 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("home_{theme}"));
            ui.execute_action(UiAction::BiliCarouselStep(1));
            for _ in 0..7 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("home_{theme}_turning"));
            let card = ui
                .hit_regions
                .iter()
                .filter(|h| matches!(h.action, UiAction::PlayBiliVideo { .. }))
                .nth(2)
                .map(|h| h.rect)
                .unwrap();
            ui.mouse_pos = (card.center_x() + 40.0, card.y + 60.0);
            ui.smtc.adam_id = Some("bili:BVfeed000006:1".to_string());
            ui.smtc.title = "x".to_string();
            for _ in 0..60 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("home_{theme}_hover"));
            ui.mouse_pos = (-9999.0, -9999.0);
            ui.bili_home.feed_items.clear();
            ui.bili_home.feed_loading = true;
            ui.step_and_render_ex(r, 0.016, false);
            save(r, &format!("home_{theme}_loading"));
            ui.bili_home.feed_loading = false;
            ui.bili_home.feed_error = Some("网络连接失败，请检查网络后重试".to_string());
            ui.step_and_render_ex(r, 0.016, false);
            save(r, &format!("home_{theme}_error"));
        }

        // Social pages.
        use crate::bilibili_api::{BiliDynamicItem, BiliDynamicUp, BiliMessageItem, BiliMessageTab};
        let mut ui = home_ui(12);
        light(&mut ui, r, true);
        ui.settings.bili_cookie = "test".to_string();
        ui.route = PageRoute::BiliDynamic;
        ui.bili_social.dyn_filter = bilibili_api::BiliDynamicFilter::All;
        ui.bili_social.dyn_ups = (0..30)
            .map(|i| BiliDynamicUp { mid: i + 1, name: format!("UP {i} 号录音室"), has_update: i % 3 == 0, ..Default::default() })
            .collect();
        ui.bili_social.dyn_up_page_offset = 5;
        ui.bili_social.dyn_items = (0..6)
            .map(|i| BiliDynamicItem {
                id: format!("d{i}"),
                author_name: "午夜录音室".to_string(),
                pub_label: "3小时前".to_string(),
                text: ["新曲上线，欢迎来听。", &"今天把整套设备重新接了一遍，顺手写了一篇长文讲讲声卡、话放和监听之间的关系。".repeat(6)][i % 2].to_string(),
                video: (i % 3 == 0).then(|| feed(6)[i % 5].clone()),
                forward_author: (i == 1).then(|| "Studio North".to_string()),
                forward_text: (i == 1).then(|| "Recording a string quartet in one take: microphones, room and nerves. ".repeat(6)),
                like_count: 1234,
                comment_count: 56,
                ..Default::default()
            })
            .collect();
        for _ in 0..60 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "dynamic_light");
        ui.route = PageRoute::BiliMessages;
        ui.bili_social.msg_tab = BiliMessageTab::At;
        ui.bili_social.unread.reply = 3;
        ui.bili_social.msg_items = (0..8)
            .map(|i| BiliMessageItem {
                id: format!("m{i}"),
                tab: BiliMessageTab::At,
                sender_name: "声学研究所".to_string(),
                summary: "这段和声进行太漂亮了，求问第二段副歌里叠的是什么音色，是合成器还是真的弦乐？我听了好几遍都没分辨出来，麻烦解答一下。".to_string(),
                source_title: "【Hi-Res 现场】夕阳录音棚不插电特别篇 · 原声母带直出".to_string(),
                source_bvid: Some(BVID.to_string()),
                timestamp: 1_764_411_420,
                unread: i < 2,
                ..Default::default()
            })
            .collect();
        for _ in 0..60 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "messages_light");
        ui.bili_social.msg_items.clear();
        ui.bili_social.msg_loading = true;
        ui.step_and_render_ex(r, 0.016, false);
        save(r, "messages_light_loading");

        // Video page.
        for (name, lang) in [("zh", AppLanguage::ZhCn), ("en", AppLanguage::En), ("ja", AppLanguage::Ja)] {
            let mut ui = AppUi::new(0);
            light(&mut ui, r, false);
            open_stage(&mut ui, 1000);
            ui.settings.language = lang;
            i18n::set_active_language(lang);
            ui.settings.reduce_motion = false;
            ui.smtc.duration_sec = 5248.0;
            ui.smtc.position_sec = 1888.0;
            ui.smtc.status = "Paused".to_string();
            let mut info = sample_rich_page_info(1920, 1080);
            for rel in &mut info.related_videos {
                rel.cover_url = Some("https://test.local/cover/1.bmp".to_string());
            }
            ui.bili_video_stage.page_info = Some(info);
            ui.bili_video_stage.comments = sample_rich_bili_comments();
            ui.bili_video_stage.comments[1].content = "很长的评论，一行接着一行。".repeat(40);
            ui.bili_video_stage.comments[2].content = "Absolutely wonderful performance, the arrangement around @BVtest breathes so naturally that you forget it is a recording.".to_string();
            ui.bili_video_stage.comments_total = Some(1840);
            ui.bili_video_stage.desc_expanded = true;
            ui.bili_video_stage.danmaku_items = ["前方高能", "这个混音太干净了", "收藏", "泪目", "Bravo!"]
                .iter()
                .enumerate()
                .map(|(i, t)| crate::bili_danmaku::DanmakuItem {
                    time_sec: 1884.0 + i as f64 * 0.7,
                    mode: crate::bili_danmaku::DanmakuMode::Scroll,
                    font_size: 25.0,
                    color_rgb: [0xFFFFFF, 0xFFD54F, 0x101010, 0x66CCFF, 0xFFFFFF][i],
                    timestamp: i as u64,
                    text: t.to_string(),
                    advanced: None,
                    own: false,
                })
                .collect();
            ui.bili_video_stage.danmaku_rev = 1;
            ui.settings.bili_danmaku_opacity = 0.6;
            ui.bili_video_engine
                .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
            ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));
            for _ in 0..40 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            let pr = ui.bili_video_stage.player_rect;
            ui.mouse_pos = (pr.x + pr.w * 0.62, pr.bottom() - 41.0);
            for _ in 0..40 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("video_{name}_seek_hover"));
            for (pop, menu) in [
                (BiliVideoPopover::Quality, "quality"),
                (BiliVideoPopover::Codec, "codec"),
                (BiliVideoPopover::DanmakuSettings, "danmaku"),
                (BiliVideoPopover::PlayerSettings, "player"),
            ] {
                ui.execute_action(UiAction::ToggleBiliVideoPopover(pop));
                for _ in 0..40 {
                    ui.step_and_render_ex(r, 0.016, false);
                }
                save(r, &format!("video_{name}_menu_{menu}"));
                ui.execute_action(UiAction::CloseBiliVideoPopover);
            }
            ui.is_window_fullscreen = true;
            ui.mouse_pos = (700.0, 770.0);
            for _ in 0..40 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("video_{name}_fullscreen"));
            ui.is_window_fullscreen = false;
            ui.mouse_pos = (-9999.0, -9999.0);
            ui.bili_video_stage.left_scroll_target_y = 260.0;
            for _ in 0..60 {
                ui.step_and_render_ex(r, 0.016, false);
            }
            save(r, &format!("video_{name}_comments"));
        }
        i18n::set_active_language(AppLanguage::ZhCn);
    });
}

#[test]
fn ui_polish_volume_modals_bili_piliplus_proof() {
    use crate::bili_sponsorblock::{SponsorBlockCategory, SponsorSegment};

    with_renderer(|r| {
        let proof_dir = std::env::var_os("AMLIGHT_BILI_VIDEO_PROOF_DIR").map(PathBuf::from);
        let save = |r: &mut D2DRenderer, name: &str| {
            if let Some(ref d) = proof_dir {
                let _ = std::fs::create_dir_all(d);
                r.save_backbuffer_to_png(&d.join(name)).expect("save polish proof png");
            }
        };

        // 1. Playback bar loading spinner (no outer border) + concentric downward Volume popover (single icon, neutral drag)
        let mut ui = AppUi::new(0);
        ui.settings.language = AppLanguage::ZhCn;
        i18n::set_active_language(AppLanguage::ZhCn);
        ui.settings.theme_mode = AppThemeMode::Dark;
        Theme::set_light_mode(false);
        r.set_light_mode(false);
        ui.settings.reduce_motion = true;
        ui.settings.player_bar_volume_expanded = false;
        ui.settings.playback_volume = 0.62;
        ui.smtc.volume = Some(0.62);
        ui.smtc.title = "晴天 (Live)".to_string();
        ui.smtc.artist = "周杰伦".to_string();
        ui.smtc.status = "Playing".to_string();
        ui.smtc.duration_sec = 269.0;
        ui.smtc.position_sec = 64.0;
        ui.playback_loading = true;
        ui.step_and_render_ex(r, 0.016, false);

        // Open volume popover by hovering the real collapsed speaker icon, then start a real VerticalVolume drag
        let anchor = ui.volume_popover_anchor;
        assert!(anchor.w >= 28.0, "MiniPlayer must expose volume button anchor: {anchor:?}");
        ui.on_mouse_move(anchor.center_x(), anchor.center_y());
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let pop = ui.volume_popover_rect;
        assert!(
            pop.h > pop.w * 2.0 && pop.w <= 40.0 && pop.h <= 145.0,
            "volume popover must stay compact vertical pill: {pop:?}"
        );
        assert!(
            pop.bottom() < anchor.y,
            "volume popover must float strictly above original bar speaker icon (non-overlapping): pop={pop:?}, anchor={anchor:?}"
        );
        assert!(
            !ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::ToggleBiliMute)
                && pop.contains(h.rect.center_x(), h.rect.center_y())),
            "floating volume popover must not render a duplicate speaker/mute button"
        );
        assert!(
            ui.hit_regions.iter().any(|h| matches!(h.action, UiAction::ToggleBiliMute)
                && anchor.contains(h.rect.center_x(), h.rect.center_y())),
            "original bar speaker icon must remain visible and clickable"
        );
        // Hovering the air-gap corridor between bar icon and popover keeps popover open
        let gap_mid_y = (pop.bottom() + anchor.y) * 0.5;
        ui.on_mouse_move(anchor.center_x(), gap_mid_y);
        ui.step_and_render_ex(r, 0.016, false);
        assert!(ui.show_volume_popover, "crossing gap corridor must retain volume popover");
        let vbar = ui
            .hit_regions
            .iter()
            .find_map(|h| match h.action {
                UiAction::ScrubVerticalVolume(bar) => Some(bar),
                _ => None,
            })
            .expect("vertical volume slider hit region");
        let drag_y = vbar.bottom() - vbar.h * 0.78;
        ui.on_mouse_down(vbar.center_x(), drag_y);
        assert!(matches!(ui.active_drag, Some(ActiveDrag::VerticalVolume(_))));
        let mut stale = ui.smtc.clone();
        stale.volume = Some(0.25);
        ui.tx.send(AsyncMsg::PlaybackUpdated(stale)).unwrap();
        ui.drain_messages(r);
        assert!(
            (ui.smtc.volume.unwrap_or(0.0) - 0.78).abs() < 0.04,
            "stale PlaybackUpdated must not overwrite ActiveDrag::VerticalVolume, got {:?}",
            ui.smtc.volume
        );
        ui.step_and_render_ex(r, 0.016, false);
        save(r, "08_loading_spinner_and_concentric_volume_popover.png");
        ui.on_mouse_up(vbar.center_x(), drag_y);
        ui.active_drag = None;
        ui.show_volume_popover = false;
        ui.volume_popover_anim_t = 0.0;
        ui.playback_loading = false;

        // 2. Settings > About OpenWhatsNewModal + macOS rounded-rect button
        ui.execute_action(UiAction::OpenWhatsNewModal);
        assert!(ui.whats_new_modal.is_some(), "OpenWhatsNewModal must open changelog modal");
        ui.whats_new_modal_open_spring.snap(1.0);
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "09_whats_new_modal_rect_button.png");
        ui.whats_new_modal = None;

        // 3. Cross-Platform Transfer modal (compact 456 DIP, 2x2 plain solid rounded-rect buttons, NO backdrop blur!)
        let checker = synthetic_checkerboard_bmp(320, 180, 8);
        let mut feed = Vec::new();
        for i in 0..8 {
            let url = format!("https://test.local/xfer_checker_{i}.bmp");
            assert!(r.insert_artwork_bytes(url.clone(), &checker, false));
            feed.push(BiliFeedVideoItem {
                bvid: format!("BV1xfer{i:04}"),
                cid: Some(2000 + i as u64),
                title: format!("清晰背景测试 #{i}"),
                author: "UP".to_string(),
                cover_url: Some(url),
                track_input: track(&format!("bili:BV1xfer{i:04}:{}", 2000 + i), "Xfer"),
                ..Default::default()
            });
        }
        ui.settings.playback_backend = PlaybackBackend::Bilibili;
        ui.bili_home.feed_items = feed;
        ui.route = PageRoute::Home;
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let (bw, bh, before_bgra) = r.readback_backbuffer_bgra().expect("readback before transfer modal");
        let sharp_before = region_edge_energy(&before_bgra, bw, bh, 960, 180, 1240, 620);

        ui.transfer_modal = Some(PlaylistTransferState {
            source_title: "我的精选歌单".to_string(),
            source_kind: "bili-fav".to_string(),
            source_tracks: vec![
                track("bili:BV1a:1", "晴天"),
                track("bili:BV1b:2", "七里香"),
            ],
            target_backend: PlaybackBackend::NetEase,
            fallback_download_to_am_library: false,
            fallback_download_to_netease_cloud: false,
            running: false,
            done: false,
            completed: 0,
            matched: 0,
            fallback_imported: 0,
            fallback_failed: 0,
            fallback_cloud_uploaded: 0,
            used_fallback_sync: false,
            total: 2,
            phase_label: String::new(),
            current_track_name: String::new(),
            result_msg: None,
            error_msg: None,
            created_playlist_id: None,
            matched_tracks: Vec::new(),
            unmatched_tracks: Vec::new(),
            unmatched_scroll_y: 0.0,
            unmatched_max_scroll_y: 0.0,
        });
        ui.transfer_modal_open_spring.snap(1.0);
        for _ in 0..2 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        let (aw, ah, after_bgra) = r.readback_backbuffer_bgra().expect("readback after transfer modal");
        let edge_after = region_edge_energy(&after_bgra, aw, ah, 960, 180, 1240, 620);
        // Plain dimming scrim (~0.36) scales contrast linearly by ~0.64, whereas blur crushes it by >85%
        assert!(
            edge_after > sharp_before * 0.40,
            "transfer modal must NOT blur backdrop behind window: before={sharp_before:.2}, after={edge_after:.2}"
        );
        save(r, "10_transfer_modal_compact_solid_no_blur.png");
        ui.transfer_modal = None;

        // 4. Bilibili PiliPlus features: SponsorBlock auto-skip + undo toast + timeline markers + Danmaku blocklist + 30 comments
        open_stage(&mut ui, 1000);
        ui.smtc.duration_sec = 248.0;
        ui.smtc.position_sec = 32.0;
        ui.playhead_anchor_sec = 32.0;
        ui.playhead_anchor_inst = Instant::now();
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        // 30 comments (> old 20-item hard cap!)
        let mut comments_30 = sample_rich_comments_20();
        for i in 20..30 {
            let mut c = comments_30[i % 6].clone();
            c.id = format!("extra-rc-{i}");
            c.user_name = format!("无限下滑评论者 #{i}");
            comments_30.push(c);
        }
        ui.bili_video_stage.comments = comments_30;
        ui.bili_video_stage.comments_total = Some(1840);
        ui.bili_video_stage.comments_has_more = true;

        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.video_aspect_override_for_test = Some((1920, 1080));

        // Seed SponsorBlock segments & verify auto-skip + undo toast
        ui.settings.bili_sponsorblock_enabled = true;
        ui.settings.bili_sponsorblock_auto_skip = true;
        ui.settings.bili_sponsorblock_skip_sponsor = true;
        ui.bili_video_stage.sponsor_segments = vec![
            SponsorSegment {
                uuid: "seg-intro-1".into(),
                cid: Some(1000),
                category: SponsorBlockCategory::Intro,
                start_sec: 0.0,
                end_sec: 14.0,
                action_type: "skip".into(),
            },
            SponsorSegment {
                uuid: "seg-sponsor-1".into(),
                cid: Some(1000),
                category: SponsorBlockCategory::Sponsor,
                start_sec: 30.0,
                end_sec: 68.0,
                action_type: "skip".into(),
            },
            SponsorSegment {
                uuid: "seg-outro-1".into(),
                cid: Some(1000),
                category: SponsorBlockCategory::Outro,
                start_sec: 222.0,
                end_sec: 248.0,
                action_type: "skip".into(),
            },
        ];
        ui.sync_bili_video_stage_track_and_clock(false);
        assert!(
            ui.bili_video_stage.sponsor_skipped_uuids.contains("seg-sponsor-1"),
            "SponsorBlock auto-skip must skip active sponsor segment"
        );
        assert!(
            ui.bili_video_stage.sponsor_undo_toast.is_some(),
            "SponsorBlock auto-skip must show interactive undo toast"
        );
        assert!(
            ui.smtc.position_sec >= 67.5,
            "playhead must jump past sponsor segment end, got {}",
            ui.smtc.position_sec
        );

        // Configure Danmaku blocklist rules & open DanmakuSettings popover on Tab 1 (屏蔽词)
        ui.settings.bili_danmaku_blocklist_enabled = true;
        ui.settings.bili_danmaku_blocklist = vec!["高能".to_string(), "/233+/i".to_string()];
        ui.sync_bili_danmaku_blocklist_cache();
        ui.bili_video_stage.danmaku_enabled = true;
        ui.bili_video_stage.danmaku_items = sample_dense_danmaku_48(68.0);
        ui.bili_video_stage.danmaku_rev = ui.bili_video_stage.danmaku_rev.wrapping_add(1);
        ui.bili_video_stage.dm_settings_tab = 1;
        ui.bili_video_stage.active_popover = Some(BiliVideoPopover::DanmakuSettings);
        ui.bili_video_stage.popover_open_t = 1.0;
        ui.mouse_pos = (400.0, 300.0);
        for _ in 0..3 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        save(r, "11_bili_sponsorblock_and_danmaku_blocklist.png");

        // Verify Undo jumps back and does NOT re-skip the same segment
        ui.execute_action(UiAction::UndoBiliSponsorSkip);
        assert!(
            (ui.smtc.position_sec - 32.0).abs() <= 1.5,
            "UndoBiliSponsorSkip must jump back to pre-skip position, got {}",
            ui.smtc.position_sec
        );
        ui.sync_bili_video_stage_track_and_clock(false);
        assert!(
            ui.smtc.position_sec < 40.0,
            "undone sponsor segment must not auto-skip a second time"
        );

        // Verify Favorites / ContainerDetail cover zoom: fade-in loader + STRICT playback hold until zoom completes!
        ui.close_bili_video_stage_ex(false);
        ui.settings.reduce_motion = false;
        ui.smtc.status = "Paused".to_string();
        ui.route = PageRoute::ContainerDetail {
            kind: "bili-fav".to_string(),
            id: "12345".to_string(),
            title_hint: "默认收藏夹".to_string(),
        };
        let fav_cover = synthetic_checkerboard_bmp(320, 180, 16);
        assert!(r.insert_artwork_bytes("https://test.local/fav_cover.jpg".to_string(), &fav_cover, false));
        ui.open_bili_video_stage_from(
            Some(RectF::new(120.0, 260.0, 220.0, 124.0)),
            Some("https://test.local/fav_cover.jpg".to_string()),
        );
        assert!(
            ui.bili_video_stage.launch_from_rect.is_some(),
            "opening Bilibili video from Favorites ContainerDetail must keep cover zoom launch rect"
        );
        // Simulate fast/preloaded video finishing mid-transition (frame 0 ready at t=140ms)
        ui.bili_video_engine
            .inject_test_frame(640, 360, synthetic_video_frame_bgra(640, 360, 0));
        ui.bili_video_stage.launch_started_at =
            Some(Instant::now() - std::time::Duration::from_millis(140));
        ui.step_and_render_ex(r, 0.016, false);
        assert!(
            ui.bili_video_stage.is_launch_anim_active(),
            "launch animation must still be active at 140ms"
        );
        assert!(
            ui.bili_video_stage.awaiting_startup_video_ready,
            "playback MUST stay held during cover zoom transition even when frame 0 is already decoded"
        );
        assert!(
            crate::native_player::is_bili_video_hold_audio(),
            "BILI_VIDEO_HOLD_AUDIO MUST stay armed until cover zoom completes"
        );
        save(r, "13_bili_cover_zoom_fade_in_loader.png");

        // Advance past transition duration -> zoom expires and releases hold on exact completion frame
        ui.bili_video_stage.launch_started_at =
            Some(Instant::now() - std::time::Duration::from_millis(420));
        ui.step_and_render_ex(r, 0.016, false);
        assert!(
            ui.bili_video_stage.launch_from_rect.is_none(),
            "launch animation must clear cleanly after completion"
        );
        ui.close_bili_video_stage_ex(false);

        // Verify Supporters QQ 3879939296 Donator entry & Settings > Supporters visual badge
        assert!(
            ui.supporters.items.iter().any(|s| s.id == "qq:3879939296"
                && s.kind == crate::supporters::SupporterKind::Donor
                && s.description == "捐献者"
                && s.avatar_url.as_deref() == Some("https://q1.qlogo.cn/g?b=qq&nk=3879939296&s=640")),
            "seeded supporters must include QQ 3879939296 as Donator with official QQ avatar URL"
        );
        let qq_av = synthetic_emote_bmp(true);
        assert!(r.insert_artwork_bytes("supporter-avatar://qq:3879939296".to_string(), &qq_av, false));
        ui.settings.reduce_motion = true;
        ui.open_settings_overlay(Some(crate::app_ui::settings_nav::SettingsSectionId::About));
        ui.settings_overlay_open_t = 1.0;
        if let Some(mut s) = ui.settings_overlay_surface.take() {
            s.select_detail_for_test(&mut ui, crate::app_ui::settings_nav::SettingsDetailPage::Supporters);
            s.draw(&mut ui, r);
            save(r, "14_supporters_qq_donator.png");
            ui.settings_overlay_surface = Some(s);
        }
        ui.close_settings_overlay();
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
    });
}

#[test]
fn real_bv1zvu_hevc_and_avc_48frame_dxva_no_aliasing_and_monotonic_pts() {
    let Some(sample_dir) = std::env::var_os("AMLIGHT_REAL_VIDEO_SAMPLE_DIR").map(PathBuf::from)
    else {
        return;
    };
    with_renderer(|r| {
        for fname in ["bv_hevc.m4s", "bv_avc.m4s"] {
            let path = sample_dir.join(fname);
            if !path.is_file() {
                continue;
            }
            let (backend, frames) =
                crate::bili_video::test_decode_consecutive_frames_with_3_live_pins(
                    &path,
                    r.mf_dxgi_device_manager(),
                    r.d3d_device(),
                    48,
                )
                .unwrap_or_else(|e| panic!("failed decoding {fname}: {e}"));
            assert!(
                frames.len() >= 24,
                "{fname}: expected >= 24 decoded frames, got {}",
                frames.len()
            );
            let mut prev_pts = -1.0f64;
            let mut distinct_ptrs = std::collections::HashSet::new();
            for f in &frames {
                assert!(
                    f.pts_sec + 1e-6 >= prev_pts,
                    "{fname}: non-monotonic PTS at frame {}: {:.4} < {:.4}",
                    f.frame_seq,
                    f.pts_sec,
                    prev_pts
                );
                prev_pts = f.pts_sec;
                if let Some(ref tex) = f.dxgi_texture {
                    use windows::core::Interface;
                    distinct_ptrs.insert(tex.as_raw() as usize);
                }
                // Exercise real D2D zero-copy DXGI render + LockDevice + EndDraw per frame!
                r.begin_draw(Color::rgb(0, 0, 0));
                let dst = RectF::new(0.0, 0.0, 854.0, 360.0);
                if let Some(ref tex) = f.dxgi_texture {
                    let _ = r.draw_dxgi_video_frame_ex(
                        fname,
                        f.width,
                        f.height,
                        f.frame_seq,
                        tex,
                        dst,
                        0.0,
                        1.0,
                        false,
                    );
                } else {
                    let _ = r.draw_bgra_video_frame_ex(
                        fname,
                        f.width,
                        f.height,
                        f.frame_seq,
                        &f.bgra,
                        dst,
                        0.0,
                        1.0,
                        false,
                    );
                }
                r.end_draw_and_present(false);
            }
            eprintln!(
                "REAL_BV1ZVU_DECODE file={fname} backend={backend:?} frames={} distinct_dxgi_tex={} pts=[{:.3}..{:.3}] d2d_errors={}",
                frames.len(),
                distinct_ptrs.len(),
                frames.first().map(|f| f.pts_sec).unwrap_or(0.0),
                frames.last().map(|f| f.pts_sec).unwrap_or(0.0),
                r.total_d2d_end_draw_errors()
            );
            if backend.is_hardware() {
                assert!(
                    distinct_ptrs.len() >= 4,
                    "{fname}: hardware DXVA 4-slot lease ring must use >= 4 distinct textures under 3-frame pin, got {}",
                    distinct_ptrs.len()
                );
            }
            assert_eq!(r.total_d2d_end_draw_errors(), 0);
        }
    });
}

#[test]
fn wrapped_title_shows_every_line_in_the_height_measured_for_it() {
    with_renderer_sized(400, 120, 1.0, |r| {
        let title = "【Hi-Res 现场】夕阳录音棚不插电特别篇 · 原声母带直出";
        let mut draw = |size: f32, more: f32| {
            let h = r.measure_wrapped_text_height_raw(title, 330.0, size, 700) + more;
            r.begin_draw(Color::rgb(10, 10, 14));
            let rect = RectF::new(8.0, 8.0, 330.0, h);
            r.draw_text_wrapped_ellipsis(title, rect, size, 700, Color::rgb(255, 255, 255), TextAlign::Left);
            r.end_draw_and_present(false);
            r.readback_backbuffer_bgra().expect("readback").2
        };
        for tenths in (120..=180).step_by(4) {
            let size = tenths as f32 * 0.1;
            assert!(draw(size, 0.0) == draw(size, 6.0), "a line is missing at {size} px");
        }
    });
}

#[test]
fn bili_video_scroll_has_no_painted_scroll_indicators() {
    with_renderer_sized(1280, 820, 1.0, |r| {
        let mut ui = AppUi::new(0);
        open_stage(&mut ui, 1000);
        ui.settings.reduce_motion = true;
        ui.smtc.status = "Paused".into();
        ui.bili_video_stage.page_info = Some(sample_rich_page_info(1920, 1080));
        ui.bili_video_stage.comments = sample_rich_comments_20();
        ui.step_and_render_ex(r, 0.016, false);
        let max_scroll = ui.bili_video_stage.left_max_scroll_y;
        assert!(max_scroll > 40.0);
        ui.bili_video_stage.left_scroll_target_y = max_scroll * 0.5;
        ui.bili_video_stage.left_scroll_y = max_scroll * 0.5;
        for _ in 0..4 {
            ui.step_and_render_ex(r, 0.016, false);
        }
        assert!(
            !ui.bili_video_stage.has_active_scroll(),
            "removed scroll indicators must not keep painting or animating after the scroll settles"
        );
        ui.is_window_fullscreen = true;
        ui.step_and_render_ex(r, 0.016, false);
        assert!(
            !ui.bili_video_stage.has_active_scroll(),
            "fullscreen must stay at rest without scroll indicator animation"
        );
    });
}
