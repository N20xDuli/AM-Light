use super::*;

fn ui_with_local_source() -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.local_sources.push(LocalNasSource {
        id: "src-test".to_string(),
        path_or_url: r"Z:\amlight-test-missing".to_string(),
        enabled: true,
        ..Default::default()
    });
    ui
}

#[test]
fn file_changes_during_a_scan_queue_exactly_one_more_scan() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightLocalRescanQueueTest"));
    let mut ui = ui_with_local_source();
    ui.local_scanning = true;
    for _ in 0..3 {
        let _ = ui.tx.send(AsyncMsg::LocalLibraryWatchTriggered(local_media::WatchEvent {
            audio_changed: true,
            lyrics_changed: false,
        }));
    }
    ui.drain_messages(&mut renderer);
    assert!(ui.local_rescan_queued);

    let _ = ui.tx.send(AsyncMsg::LocalHomeLoaded(Default::default()));
    ui.drain_messages(&mut renderer);
    assert!(ui.local_scanning, "the queued scan must start");
    assert!(!ui.local_rescan_queued);

    ui.settings.local_sources.clear();
    let _ = ui.tx.send(AsyncMsg::LocalScanFailed("x".to_string()));
    ui.drain_messages(&mut renderer);
    assert!(!ui.local_scanning, "a failed scan must not block later ones");
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn lyrics_offset_comes_back_with_its_song() {
    let mut ui = AppUi::new(0);
    let play = |ui: &mut AppUi, id: &str, title: &str| {
        let mut st = ui.smtc.clone();
        st.adam_id = Some(id.to_string());
        st.title = title.to_string();
        st.artist = "Artist".to_string();
        ui.on_playback_state_changed(st);
        let key = ui.current_lyrics_key.clone();
        ui.lyrics_view.sync_track_meta(title, "Artist");
        ui.lyrics_view.step(
            None, false, &key, 1.0, true, 0.0, None, 600.0, 0.016, false, false,
        );
    };
    play(&mut ui, "ne:1", "First");
    ui.handle_lyrics_action(LyricsHitAction::NudgeLyricsOffset(0.5));
    play(&mut ui, "ne:2", "Second");
    assert_eq!(ui.lyrics_view.sync_offset_sec, 0.0);
    play(&mut ui, "ne:1", "First");
    assert_eq!(ui.lyrics_view.sync_offset_sec, 0.5);
    assert_eq!(ui.settings.lyrics_offsets, vec![("id:ne:1".to_string(), 0.5)]);

    ui.handle_lyrics_action(LyricsHitAction::ResetLyricsOffset);
    assert!(ui.settings.lyrics_offsets.is_empty());
    for i in 0..250 {
        ui.lyrics_view.set_offset_for_track(&format!("id:{i}"), 1.0);
    }
    assert_eq!(ui.lyrics_view.remembered_offsets.len(), 200);
    assert_eq!(ui.lyrics_view.remembered_offset("id:0"), None);
}

#[test]
fn names_inside_a_letter_follow_pinyin_order() {
    let labels = [
        "借口", "100天", "简单爱", "Jay 10", "jay 2", "100天", "！", "夹心", "じかん", "정", "江南",
    ];
    let grouped = alpha_index::group_indices_by_alpha(labels.len(), |i| labels[i]);
    let j: Vec<&str> = grouped.buckets[9].iter().map(|&i| labels[i]).collect();
    assert_eq!(&j[..2], ["jay 2", "Jay 10"]);
    let han: Vec<&str> = j
        .iter()
        .copied()
        .filter(|s| ["借口", "简单爱", "夹心", "江南"].contains(s))
        .collect();
    assert_eq!(han, ["夹心", "简单爱", "江南", "借口"]);
    for label in ["じかん", "정"] {
        let bucket = alpha_index::alpha_bucket_for_label(label);
        assert!(grouped.buckets[bucket].iter().any(|&i| labels[i] == label));
    }
    assert_eq!(grouped.buckets[26].len(), 3);

    let mut tracks: Vec<AgentTrackInput> = labels
        .iter()
        .map(|n| AgentTrackInput { name: n.to_string(), ..Default::default() })
        .collect();
    sort_local_tracks_in_place(&mut tracks, LocalMusicSortMode::TitleAsc, |_| 0);
    let pos = |n: &str| tracks.iter().position(|t| t.name == n).unwrap();
    assert!(pos("简单爱") < pos("借口"));
    assert!(pos("借口") < pos("100天"));
}

#[test]
fn sorting_a_large_library_stays_fast() {
    let mut tracks: Vec<AgentTrackInput> = (0..20_000)
        .map(|i| AgentTrackInput {
            name: format!("简单爱 {}", (i * 7919) % 20_000),
            artist_name: format!("周杰伦 {}", i % 300),
            album_name: format!("范特西 {}", i % 900),
            ..Default::default()
        })
        .collect();
    let started = Instant::now();
    sort_local_tracks_in_place(&mut tracks, LocalMusicSortMode::TitleAsc, |_| 0);
    let elapsed = started.elapsed();
    println!("sorted 20000 tracks in {elapsed:?}");
    assert_eq!(tracks[1].name, "简单爱 1");
    assert!(elapsed < std::time::Duration::from_secs(1), "{elapsed:?}");
}

#[test]
fn cache_rows_that_name_kept_data_translate_in_all_languages() {
    use i18n::ResolvedLang::{En, Ja, Ko, ZhTw};
    for row in [
        "在线封面 1.0 KB (2 张) · 本地封面 1.2 MB (3 张，保留)",
        "歌词 1.0 KB (2 首) · 索引/歌单 1.2 MB (保留) · 本地 12 曲",
    ] {
        for lang in [ZhTw, En, Ja, Ko] {
            let text = i18n::translate_ui_text_for(row, lang);
            for zh in ["张", "歌词", "歌单", "线", "首", "保留"] {
                let same = lang == ZhTw && ["首", "保留"].contains(&zh);
                assert!(same || !text.contains(zh), "{lang:?}: {text}");
            }
        }
    }
}

fn local_song(id: &str) -> AgentTrackInput {
    AgentTrackInput {
        id: id.to_string(),
        name: format!("Song {id}"),
        artist_name: "Artist".to_string(),
        ..Default::default()
    }
}

fn local_ui() -> AppUi {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::Local;
    ui.route = PageRoute::LocalMusic;
    ui.local_songs = vec![local_song("local:a"), local_song("local:b"), local_song("local:c")];
    ui
}

#[test]
fn local_playlists_are_created_edited_and_kept_after_restart() {
    let data = crate::paths::ScopedTestDataDir::temp_unique("user_playlists");
    let mut ui = local_ui();
    ui.execute_action(UiAction::EnterLocalBatchMode);
    ui.execute_action(UiAction::LocalBatchToggleTrack("local:a".to_string()));
    ui.execute_action(UiAction::LocalBatchToggleTrack("local:b".to_string()));
    ui.execute_action(UiAction::LocalBatchTogglePlaylistMenu);
    assert!(ui.local_batch.playlist_menu_open);
    ui.execute_action(UiAction::LocalBatchAddToPlaylist {
        playlist_id: Some(NEW_LOCAL_PLAYLIST_ID.to_string()),
        playlist_name: String::new(),
    });
    assert!(ui.play_next_queue.is_empty(), "adding to a playlist must not touch the queue");
    // An empty name does not create anything; typing goes to the dialog, not to shortcuts.
    ui.on_char_input('\r');
    assert!(ui.local_playlist_dialog.is_some());
    for ch in "跑步 l".chars() {
        assert!(ui.on_char_input(ch));
    }
    assert!(!ui.show_lyrics_overlay);
    ui.on_char_input('\r');
    assert!(ui.local_playlist_dialog.is_none());
    assert_eq!(ui.sidebar_playlists.len(), 1);
    let card = ui.sidebar_playlists[0].clone();
    assert_eq!((card.title.as_str(), card.kind.as_str()), ("跑步 l", "local-playlist"));

    // Songs already in the playlist are not added twice.
    ui.add_tracks_to_local_playlist(&card.id, &card.title, vec![
        local_song("local:b"),
        local_song("local:c"),
    ]);
    ui.navigate_to(PageRoute::ContainerDetail {
        kind: card.kind.clone(),
        id: card.id.clone(),
        title_hint: card.title.clone(),
    });
    let shown = |ui: &AppUi| -> Vec<String> {
        ui.detail_data.as_ref().unwrap().tracks.iter().map(|t| t.id.clone()).collect()
    };
    assert_eq!(shown(&ui), ["local:a", "local:b", "local:c"]);
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::RemoveTrack {
        playlist_id: card.id.clone(),
        track_id: "local:a".to_string(),
    }));
    assert_eq!(shown(&ui), ["local:b", "local:c"]);
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::Rename(card.id.clone())));
    // The whole name is selected, so typing replaces it.
    ui.on_char_input('\u{08}');
    ui.on_paste_text("跑步 2\n");
    ui.on_char_input('\r');
    assert_eq!(ui.local_playlists[0].title, "跑步 2");

    // What a restart reads back from disk.
    local_media::save_user_library_blocking();
    let saved = std::fs::read(crate::paths::local_user_library_path().unwrap()).unwrap();
    let saved: local_media::UserLibrary = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved, *local_media::user_library());
    assert_eq!(saved.playlists[0].tracks.len(), 2);

    // Deleting asks first.
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::Delete(card.id.clone())));
    assert_eq!(local_media::user_library().playlists.len(), 1);
    assert!(ui.handle_escape_key());
    assert_eq!(local_media::user_library().playlists.len(), 1);
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::Delete(card.id.clone())));
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::Confirm));
    assert!(local_media::user_library().playlists.is_empty());
    assert!(ui.sidebar_playlists.is_empty());
    assert_eq!(ui.route, PageRoute::LibPlaylists);
    drop(data);
}

#[test]
fn removed_local_songs_stay_removed_after_a_scan_until_restored() {
    let data = crate::paths::ScopedTestDataDir::temp_unique("removed_songs");
    let music = data.root().join("music");
    std::fs::create_dir_all(&music).unwrap();
    for name in ["Artist - One.mp3", "Artist - Two.mp3"] {
        std::fs::write(music.join(name), vec![0u8; 4096]).unwrap();
    }
    let sources = vec![LocalNasSource {
        id: "removed-songs".to_string(),
        path_or_url: music.to_string_lossy().into_owned(),
        enabled: true,
        ..Default::default()
    }];
    let mut ui = local_ui();
    let scan = |ui: &AppUi| {
        ui.rt.block_on(local_media::scan_and_fetch_home(&sources, true)).unwrap().songs
    };
    ui.local_songs = scan(&ui);
    assert_eq!(ui.local_songs.len(), 2);
    let gone = ui.local_songs[0].id.clone();
    ui.execute_action(UiAction::EnterLocalBatchMode);
    ui.execute_action(UiAction::LocalBatchToggleTrack(gone.clone()));
    ui.execute_action(UiAction::LocalBatchRemoveSelected);
    assert_eq!(ui.local_songs.len(), 1);
    let rescanned = scan(&ui);
    assert!(rescanned.len() == 1 && rescanned[0].id != gone);
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::RestoreRemovedSongs));
    assert_eq!(scan(&ui).len(), 2);
    assert!(music.join("Artist - One.mp3").is_file());
}

#[test]
fn local_playlist_messages_translate_in_all_languages() {
    use i18n::ResolvedLang::{En, Ja, Ko, ZhTw};
    for (text, name) in [
        ("已创建播放列表“跑步”", "跑步"),
        ("已删除播放列表“跑步”", "跑步"),
        ("歌曲已在“跑步”中", "跑步"),
        ("已将 3 首歌曲添加到“跑步”", "跑步"),
        ("已移除 3 首歌曲，可在“更多”菜单中恢复", "3"),
        ("已恢复 3 首歌曲", "3"),
        ("新建播放列表…", ""),
        ("恢复已移除的歌曲", ""),
        ("播放列表将被删除，歌曲文件不受影响。", ""),
    ] {
        for lang in [ZhTw, En, Ja, Ko] {
            let out = i18n::translate_ui_text_for(text, lang);
            assert!(out != text && out.contains(name), "{lang:?}: {out}");
        }
    }
}

#[test]
fn local_playlist_dialogs_draw_and_block_the_page_below() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("playlist_dialog");
    let (hwnd, com_init, small) =
        create_offscreen_test_renderer(windows::core::w!("AMLightLocalPlaylistDialogTest"));
    drop(small);
    let mut renderer = D2DRenderer::new(hwnd, 1100, 720, 1.0).expect("D2DRenderer::new");
    let mut ui = local_ui();
    ui.settings.reduce_motion = true;
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::New(Vec::new())));
    for ch in "一个特别长的歌单名称用来检查输入框是否会滚动到末尾而不是溢出对话框 0123456789".chars() {
        ui.on_char_input(ch);
    }
    let proof_dir = std::env::var_os("AM_LIGHT_LOCAL_PLAYLIST_PROOF_DIR").map(PathBuf::from);
    let mut render = |ui: &mut AppUi, name: &str| {
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        if let Some(dir) = &proof_dir {
            renderer.save_backbuffer_to_png(&dir.join(name)).unwrap();
        }
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
    };
    render(&mut ui, "new.png");
    assert!(ui.local_playlist_ime_anchor().is_some());
    let confirm = ui
        .hit_regions
        .iter()
        .find(|h| {
            matches!(h.action, UiAction::LocalPlaylist(LocalPlaylistAction::Confirm))
        })
        .map(|h| (h.rect.center_x(), h.rect.center_y()))
        .expect("confirm button");
    ui.on_mouse_down(confirm.0, confirm.1);
    ui.on_mouse_up(confirm.0, confirm.1);
    let library = local_media::user_library();
    assert_eq!(library.playlists.len(), 1);
    ui.execute_action(UiAction::ToggleLocalMoreMenu);
    render(&mut ui, "more_menu.png");
    ui.execute_action(UiAction::CloseLocalMoreMenu);
    ui.context_menu = Some(ContextMenuState::new(
        RectF::new(400.0, 200.0, 28.0, 28.0),
        ContextMenuTarget::Track(local_song("local:a")),
        false,
    ));
    ui.execute_action(UiAction::ToggleContextPlaylistSubmenu);
    render(&mut ui, "track_menu.png");
    assert!(ui.hit_regions.iter().any(|h| matches!(
        &h.action,
        UiAction::AddTrackToPlaylist { playlist_id, .. } if *playlist_id == library.playlists[0].id
    )));
    let id = library.playlists[0].id.clone();
    ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::Delete(id)));
    render(&mut ui, "delete.png");
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn downloads_page_buttons_fit_their_labels_in_every_language() {
    // Sidebar plus page margin at this window size.
    const TITLE_X: f32 = 296.0;
    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightDownloadsLabelsTest"));
    r.resize(1100, 700, 1.0);
    let mut ui = AppUi::new(0);
    ui.settings.reduce_motion = true;
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    ui.route = PageRoute::LibDownloads;
    let out = std::env::var_os("AM_LIGHT_DOWNLOADS_PROOF_DIR").map(PathBuf::from);
    for lang in [
        AppLanguage::ZhCn,
        AppLanguage::ZhTw,
        AppLanguage::En,
        AppLanguage::Ja,
        AppLanguage::Ko,
    ] {
        ui.settings.language = lang;
        i18n::set_active_language(lang);
        ui.step_and_render_ex(&mut r, 0.016, true);
        if let Some(dir) = &out {
            r.save_backbuffer_to_png(&dir.join(format!("downloads-{lang:?}.png"))).unwrap();
        }
        let find = |want: fn(&UiAction) -> bool| {
            ui.hit_regions.iter().find(|h| want(&h.action)).map(|h| h.rect)
        };
        let open = find(|a| matches!(a, UiAction::OpenDownloadsFolder)).expect("open button");
        let sync = find(|a| matches!(a, UiAction::SyncAmLibraryAndVerify { .. })).expect("sync button");
        let mut width = |zh: &str, size: f32, weight: u16| {
            r.measure_single_line_text_width(&i18n::translate_ui_text(zh), size, weight)
        };
        assert!(open.w >= width("打开文件夹", 12.4, 500), "{lang:?}");
        assert!(sync.w - 32.0 >= width("同步资料库", 12.3, 500), "{lang:?}");
        assert!(sync.right() <= open.x || sync.bottom() <= open.y, "{lang:?}");
        let title_right = TITLE_X + width("已下载", 28.0, 700);
        let buttons: Vec<RectF> = ui
            .hit_regions
            .iter()
            .filter(|h| {
                matches!(
                    h.action,
                    UiAction::SyncAmLibraryAndVerify { .. }
                        | UiAction::TogglePauseDownloads(_)
                        | UiAction::UploadLocalFilesToAmLibrary
                        | UiAction::OpenDownloadsFolder
                )
            })
            .map(|h| h.rect)
            .collect();
        assert_eq!(buttons.len(), 4, "{lang:?}: no button may be dropped");
        // Beside the title, or all of them below it.
        let title_bottom = MAIN_CONTENT_TOP_Y + 38.0;
        for b in &buttons {
            assert!(b.x >= title_right || b.y >= title_bottom, "{lang:?}: {b:?} covers the title");
        }
    }
    i18n::set_active_language(AppLanguage::ZhCn);
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn every_local_playlist_is_reachable_from_the_more_menu() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("playlist_menu_pages");
    let (hwnd, com_init, small) =
        create_offscreen_test_renderer(windows::core::w!("AMLightLocalPlaylistMenuTest"));
    drop(small);
    let mut renderer = D2DRenderer::new(hwnd, 1100, 640, 1.0).expect("D2DRenderer::new");
    let mut ui = local_ui();
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.settings.reduce_motion = true;
    for i in 0..30 {
        ui.execute_action(UiAction::LocalPlaylist(LocalPlaylistAction::New(Vec::new())));
        ui.on_paste_text(&format!("P{i}"));
        ui.on_char_input('\r');
    }
    assert_eq!(local_media::user_library().playlists.len(), 30);
    ui.execute_action(UiAction::ToggleLocalMoreMenu);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..10 {
        for _ in 0..3 {
            ui.step_and_render_ex(&mut renderer, 0.016, false);
        }
        assert!(ui.local_more_menu_rect.y >= 0.0 && ui.local_more_menu_rect.bottom() <= 640.0);
        for hit in &ui.hit_regions {
            if let UiAction::Navigate(PageRoute::ContainerDetail { kind, id, .. }) = &hit.action {
                if kind == "local-playlist" {
                    seen.insert(id.clone());
                }
            }
        }
        let next = ui
            .hit_regions
            .iter()
            .find(|h| {
                matches!(h.action, UiAction::LocalPlaylist(LocalPlaylistAction::MenuFrom(_)))
            })
            .map(|h| (h.rect.center_x(), h.rect.center_y()))
            .expect("row that shows the next playlists");
        ui.on_mouse_down(next.0, next.1);
        ui.on_mouse_up(next.0, next.1);
        assert!(ui.local_more_menu_open);
    }
    assert_eq!(seen.len(), 30);
    if let Some(dir) = std::env::var_os("AM_LIGHT_LOCAL_PLAYLIST_PROOF_DIR").map(PathBuf::from) {
        renderer.save_backbuffer_to_png(&dir.join("more_menu_pages.png")).unwrap();
    }
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn playlist_file_holds_no_server_login() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("playlist_login");
    let mut lib = local_media::UserLibrary::default();
    let id = lib.create_playlist("NAS", &[]);
    let mut song = local_song("subsonic:s:1");
    song.artwork_url =
        Some("https://nas.example/rest/getCoverArt.view?u=me&t=SECRET&s=salt".to_string());
    lib.add_tracks(&id, &[song]);
    assert_eq!(lib.playlists[0].tracks.len(), 1);
    assert!(!serde_json::to_string(&lib).unwrap().contains("SECRET"));
}

#[test]
fn a_scan_lets_failed_local_covers_load_again() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightFailedCoverTest"));
    let mut ui = ui_with_local_source();
    ui.failed_art.insert("false:128:local-art://emb-1.img".to_string());
    ui.failed_art.insert("false:128:https://example.com/a".to_string());
    let _ = ui.tx.send(AsyncMsg::LocalHomeLoaded(Default::default()));
    ui.drain_messages(&mut renderer);
    let left: Vec<&String> = ui.failed_art.iter().collect();
    assert_eq!(left, ["false:128:https://example.com/a"]);
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn imported_lyrics_reach_only_the_song_they_were_chosen_for() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightLyricsImportSongTest"));
    let mut ui = AppUi::new(0);
    ui.smtc.title = "Second".to_string();
    ui.smtc.artist = "Artist".to_string();
    let parsed = lyrics::parse_any_lyrics_file("[00:01.00]mine").unwrap();
    let mut arrive = |ui: &mut AppUi, title: &str| {
        let song = LyricsImportSong {
            title: title.to_string(),
            artist: "Artist".to_string(),
            ..Default::default()
        };
        let _ = ui.tx.send(AsyncMsg::LocalLyricsFileParsed { song, res: Ok(parsed.clone()) });
        ui.drain_messages(&mut renderer);
    };
    arrive(&mut ui, "First");
    assert!(ui.current_lyrics.is_none() && !ui.show_lyrics_overlay);
    ui.lyrics_view.source_pref = lyrics::LyricsSourcePref::NetEase;
    arrive(&mut ui, "Second");
    assert!(ui.current_lyrics.is_some() && ui.show_lyrics_overlay);
    assert_eq!(ui.lyrics_view.source_pref, lyrics::LyricsSourcePref::Auto);
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn switching_the_lyrics_source_keeps_imported_lyrics() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("lyrics_source_switch");
    let mut ui = AppUi::new(0);
    ui.smtc.adam_id = Some("local:lyrics".to_string());
    let key = lyrics::make_lyrics_cache_key(Some("local:lyrics"), "", "");
    let parsed = lyrics::parse_any_lyrics_file("[00:01.00]mine").unwrap();
    lyrics::save_manual_lyrics(&key, &parsed, None);
    let stored = || std::fs::read_dir(crate::paths::manual_lyrics_dir().unwrap()).unwrap().count();
    assert_eq!(stored(), 1);
    ui.handle_lyrics_action(LyricsHitAction::CycleLyricsSource);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(stored(), 1);
}

#[test]
fn every_playlist_is_reachable_from_the_batch_menu() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("batch_menu_pages");
    let (hwnd, com_init, small) =
        create_offscreen_test_renderer(windows::core::w!("AMLightBatchMenuPagesTest"));
    drop(small);
    let mut renderer = D2DRenderer::new(hwnd, 1100, 640, 1.0).expect("D2DRenderer::new");
    let mut ui = local_ui();
    ui.settings.reduce_motion = true;
    local_media::update_user_library(|lib| {
        for i in 0..40 {
            lib.create_playlist(&format!("P{i}"), &[]);
        }
    });
    ui.execute_action(UiAction::EnterLocalBatchMode);
    ui.execute_action(UiAction::LocalBatchToggleTrack("local:a".to_string()));
    ui.handle_local_batch_toggle_playlist_menu();
    assert!(ui.local_batch.playlist_menu_open);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..4 {
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        let menu = ui.local_batch.playlist_menu_rect;
        assert!(menu.y >= 0.0 && menu.bottom() <= 640.0);
        for hit in &ui.hit_regions {
            if let UiAction::LocalBatchAddToPlaylist { playlist_id: Some(id), .. } = &hit.action {
                if local_media::is_user_playlist_id(id) {
                    seen.insert(id.clone());
                }
            }
        }
        let more = ui
            .hit_regions
            .iter()
            .find(|h| {
                matches!(h.action, UiAction::LocalPlaylist(LocalPlaylistAction::BatchMenuFrom(_)))
            })
            .map(|h| h.action.clone())
            .expect("row that shows the next playlists");
        ui.execute_action(more);
        assert!(ui.local_batch.playlist_menu_open);
    }
    assert_eq!(seen.len(), 40);
    drop(ui);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn a_locked_playlist_file_is_read_again_before_it_is_replaced() {
    use std::os::windows::fs::OpenOptionsExt;
    let _data = crate::paths::ScopedTestDataDir::temp_unique("playlist_file_locked");
    let path = crate::paths::local_user_library_path().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut stored = local_media::UserLibrary::default();
    stored.create_playlist("Stored", &[]);
    std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();

    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    assert!(local_media::user_library().playlists.is_empty());
    drop(lock);
    local_media::update_user_library(|lib| lib.create_playlist("New", &[]));
    local_media::save_user_library_blocking();
    let on_disk: local_media::UserLibrary =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let names: Vec<&str> = on_disk.playlists.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["New", "Stored"]);
    assert!(!path.with_extension("json.unread").exists());
}

#[test]
fn a_restored_list_that_did_not_start_can_be_started_again() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    let list = vec![local_song("1"), local_song("2")];
    ui.play_start_seq = 7;
    ui.restored_list_start = Some((7, list.clone(), 1));
    ui.resume_seek_sec = Some(42.0);
    ui.on_track_start_failed(StartRequest::Ui(7), "x".to_string(), false);
    assert!(ui.hybrid_queue_active);
    assert_eq!((ui.hybrid_queue.len(), ui.hybrid_queue_index), (2, 1));
    assert_eq!(ui.pending_hybrid_start, Some(42.0));
}

#[test]
fn a_song_that_fails_after_pause_does_not_start_the_next_one() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.hybrid_queue = vec![local_song("local:a"), local_song("local:b")];
    ui.hybrid_queue_active = true;
    ui.paused_by_user = true;
    ui.on_song_failed("x".to_string(), true);
    assert_eq!(ui.hybrid_queue_index, 0);
    assert_eq!(ui.consecutive_play_failures, 0);
}

#[test]
fn the_link_field_of_a_page_that_was_left_takes_no_clicks() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    ui.custom_source_ui.url_box_rect = RectF::new(300.0, 200.0, 300.0, 34.0);
    ui.route = PageRoute::LibSongs;
    ui.on_mouse_down(400.0, 210.0);
    assert!(!ui.custom_source_ui.url_focused);
    ui.route = PageRoute::Settings;
    ui.settings_nav.active_detail = Some(settings_nav::SettingsDetailPage::CustomSources);
    ui.on_mouse_down(400.0, 210.0);
    assert!(ui.custom_source_ui.url_focused);
}

#[test]
fn searching_a_sorted_library_gives_the_same_list_as_sorting_the_matches() {
    let mut ui = AppUi::new(0);
    ui.local_songs = (0..400)
        .map(|i| AgentTrackInput {
            id: format!("local:{i}"),
            name: format!("{} {}", ["海", "Blue", "alpha", "Zed"][i % 4], (i * 37) % 90),
            artist_name: format!("Artist {}", (i * 7) % 13),
            album_name: format!("Album {}", i % 9),
            duration_sec: ((i * 53) % 300) as f64,
            ..Default::default()
        })
        .collect();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    for i in 0..400 {
        ui.local_track_file_sizes.insert(format!("local:{i}"), (i as u64 * 31) % 77 + 1);
    }
    let ids = |list: &[AgentTrackInput]| list.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    for mode in [
        LocalMusicSortMode::TitleAsc,
        LocalMusicSortMode::TitleDesc,
        LocalMusicSortMode::ArtistDesc,
        LocalMusicSortMode::DurationAsc,
        LocalMusicSortMode::SizeDesc,
    ] {
        ui.local_sort_mode = mode;
        for query in ["", "blue", "海 1", "artist 3", "nothing like this"] {
            ui.local_filter_query = query.to_string();
            let mut wanted = ui.filtered_local_songs_arc().to_vec();
            sort_local_tracks_in_place(&mut wanted, mode, |id| ui.local_track_file_size_bytes(id));
            let shown = ui.current_local_visible_tracks_arc();
            assert_eq!(ids(&shown), ids(&wanted), "{mode:?} {query:?}");
        }
    }
}
