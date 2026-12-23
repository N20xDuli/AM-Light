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

fn with_renderer(f: impl FnOnce(&mut D2DRenderer)) {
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
            1280,
            820,
            None,
            None,
            None,
            None,
        )
        .expect("create offscreen test hwnd")
    };
    let mut renderer = D2DRenderer::new(hwnd, 1280, 820, 1.0).expect("D2DRenderer::new");
    f(&mut renderer);
    drop(renderer);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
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
