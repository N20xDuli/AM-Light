//! Queue order, failed songs, queue editing and the queue saved between runs. Songs are local ids
//! that do not exist, so nothing here reaches the network or an audio device.
use super::queue_session::SavedQueue;
use super::tests::{create_offscreen_test_renderer, destroy_offscreen_test_window};
use super::*;

fn song(id: &str) -> AgentTrackInput {
    AgentTrackInput {
        id: id.to_string(),
        name: format!("Song {id}"),
        artist_name: "Artist".to_string(),
        duration_sec: 200.0,
        ..Default::default()
    }
}

fn songs(ids: &[&str]) -> Vec<AgentTrackInput> {
    ids.iter().map(|id| song(id)).collect()
}

fn ids(list: &[AgentTrackInput]) -> Vec<&str> {
    list.iter().map(|t| t.id.as_str()).collect()
}

fn state(id: &str, be: PlaybackBackend, status: &str, pos: f64, dur: f64) -> SmtcState {
    let tr = song(id);
    SmtcState {
        active: true,
        status: status.to_string(),
        title: tr.name,
        artist: tr.artist_name,
        adam_id: Some(tr.id),
        position_sec: pos,
        duration_sec: dur,
        position_is_calibrated: true,
        backend_mode: be.mode_tag().to_string(),
        ..Default::default()
    }
}

/// UI playing `current` of `base` on `be`.
fn ui_playing(be: PlaybackBackend, base: &[&str], current: &str) -> AppUi {
    let _ = native_player::stop_and_clear_timed(std::time::Duration::from_millis(400));
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = be;
    ui.playing_backend = Some(be);
    ui.test_base_queue = Some(songs(base));
    ui.on_playback_state_changed(state(current, be, "Playing", 60.0, 200.0));
    ui
}

fn banner(ui: &AppUi) -> &str {
    ui.banner_text.as_ref().map_or("", |(m, _, _)| m.as_str())
}

#[test]
fn queued_songs_of_other_sources_play_in_order_and_the_list_goes_on() {
    let mut ui = ui_playing(
        PlaybackBackend::Local,
        &["local:b0", "local:b1", "local:b2"],
        "local:b0",
    );
    ui.play_next_queue = songs(&["cs:q1", "local:q2"]).into();

    ui.execute_action(UiAction::NextTrack);
    assert_eq!(
        ids(&ui.hybrid_queue),
        ["local:b0", "cs:q1", "local:b1", "local:b2"]
    );
    assert_eq!(ui.hybrid_queue_index, 1);
    assert_eq!(ui.effective_playing_backend(), PlaybackBackend::CustomSource);
    assert_eq!(ui.play_next_queue.len(), 1, "the other queued song must survive the change of source");

    ui.execute_action(UiAction::NextTrack);
    assert_eq!(ui.hybrid_queue[ui.hybrid_queue_index].id, "local:q2");
    ui.execute_action(UiAction::NextTrack);
    assert_eq!(ui.hybrid_queue[ui.hybrid_queue_index].id, "local:b1");
    ui.execute_action(UiAction::NextTrack);
    ui.execute_action(UiAction::NextTrack);
    assert_eq!(ui.hybrid_queue[ui.hybrid_queue_index].id, "local:b2");
    assert_eq!(banner(&ui), "已是最后一首");
}

#[test]
fn queued_song_starts_when_an_engine_moves_on_by_itself() {
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &["sp:0", "sp:1", "sp:2"], "sp:0");
    ui.play_next_queue = songs(&["local:q"]).into();

    // A change in the middle of the song was made in the player: nothing to take over.
    ui.on_playback_state_changed(state("sp:1", be, "Playing", 0.5, 30.0));
    assert_eq!(ui.play_next_queue.len(), 1);

    // The song ended (its own 200 s, not the next one's 30 s) and the engine went on.
    ui.on_playback_state_changed(state("sp:0", be, "Playing", 199.0, 200.0));
    ui.on_playback_state_changed(state("sp:1", be, "Playing", 0.5, 30.0));
    assert!(ui.play_next_queue.is_empty());
    assert_eq!(ids(&ui.hybrid_queue), ["sp:0", "local:q", "sp:1", "sp:2"]);
    assert_eq!(ui.hybrid_queue_index, 1);
    assert_eq!(ui.smtc.title, "Song local:q");
}

#[test]
fn apple_music_songs_keep_their_engine_in_a_mixed_list() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::NetEase;
    let be = |ui: &AppUi, id: &str, fallback| ui.queued_track_backend(&song(id), fallback);
    assert_eq!(
        be(&ui, "1440857781", PlaybackBackend::NetEase),
        PlaybackBackend::AppleMusicNative
    );
    assert_eq!(
        be(&ui, "1440857781", PlaybackBackend::AppleMusicWeb),
        PlaybackBackend::AppleMusicWeb
    );
    ui.settings.playback_backend = PlaybackBackend::AppleMusicWeb;
    assert_eq!(
        be(&ui, "i.abc", PlaybackBackend::Local),
        PlaybackBackend::AppleMusicWeb
    );
    assert_eq!(be(&ui, "ne:1", PlaybackBackend::Local), PlaybackBackend::NetEase);
}

#[test]
fn failed_songs_are_skipped_only_on_auto_advance_and_only_so_many_times() {
    let list: Vec<String> = (0..12).map(|i| format!("local:f{i}")).collect();
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    let mut ui = ui_playing(PlaybackBackend::Local, &list, "local:f0");
    ui.hybrid_queue = songs(&list);
    ui.play_single_hybrid_track_at(0, None);
    let fail = |ui: &mut AppUi, auto: bool| {
        let request = StartRequest::Ui(ui.play_start_seq);
        ui.on_track_start_failed(request, "无法播放".to_string(), auto);
    };

    // The user picked it: say so and stay.
    fail(&mut ui, false);
    assert_eq!(ui.hybrid_queue_index, 0);
    assert_eq!(banner(&ui), "无法播放");
    assert!(!ui.playback_loading);

    // A late answer for a song that is no longer wanted changes nothing.
    ui.banner_text = None;
    ui.on_track_start_failed(StartRequest::Ui(ui.play_start_seq - 1), "旧".to_string(), true);
    assert!(ui.banner_text.is_none());
    assert_eq!(ui.hybrid_queue_index, 0);

    ui.auto_start(|ui| ui.advance_hybrid_queue(1));
    for _ in 0..MAX_CONSECUTIVE_PLAY_FAILURES - 1 {
        fail(&mut ui, true);
    }
    let reached = 1 + MAX_CONSECUTIVE_PLAY_FAILURES as usize - 1;
    assert_eq!(ui.hybrid_queue_index, reached);
    fail(&mut ui, true);
    assert_eq!(ui.hybrid_queue_index, reached, "must stop, not run through the list");
    assert_eq!(banner(&ui), "连续多首歌曲无法播放，已停止");
}

#[test]
fn unsupported_bitperfect_format_goes_on_to_the_next_song() {
    use native_player::{PlaybackFault, PlaybackFaultKind};
    let mut ui = ui_playing(PlaybackBackend::Local, &[], "local:a");
    ui.hybrid_queue = songs(&["local:a", "local:b", "local:c"]);
    ui.play_single_hybrid_track_at(0, None);
    let fault = |kind| PlaybackFault {
        text: "设备不支持该格式".to_string(),
        kind,
        gen: native_player::current_session_gen(),
        was_heard: false,
    };
    ui.on_native_playback_fault(fault(PlaybackFaultKind::FormatUnsupported));
    assert_eq!(ui.hybrid_queue_index, 1);
    assert_eq!(banner(&ui), "设备不支持该格式");
    // No song would play on a device that is gone.
    ui.on_native_playback_fault(fault(PlaybackFaultKind::Device));
    assert_eq!(ui.hybrid_queue_index, 1);
}

#[test]
fn queue_rows_can_be_removed_moved_and_cleared() {
    let mut ui = ui_playing(PlaybackBackend::Local, &[], "local:a");
    ui.hybrid_queue = songs(&["local:a", "local:b", "local:c", "local:d"]);
    ui.play_single_hybrid_track_at(1, None);
    ui.play_next_queue = songs(&["local:p", "local:q"]).into();
    let seq = ui.play_start_seq;
    let all = |ui: &AppUi| {
        ui.active_queue_tracks()
            .iter()
            .map(|t| t.id.trim_start_matches("local:").to_string())
            .collect::<Vec<_>>()
            .concat()
    };
    assert_eq!(all(&ui), "abpqcd");

    ui.move_queue_row(4, 5); // within the list
    assert_eq!(all(&ui), "abpqdc");
    ui.move_queue_row(3, 2); // within the queued songs
    assert_eq!(all(&ui), "abqpdc");
    ui.move_queue_row(2, 4); // a queued song behind one of the list
    assert_eq!(all(&ui), "abpdqc");
    ui.move_queue_row(5, 2); // a song of the list before the queued ones
    assert_eq!(all(&ui), "abcpdq");
    ui.move_queue_row(5, 0); // never in front of the current song
    assert_eq!(all(&ui), "abqcpd");
    ui.remove_queue_row(1);
    ui.remove_queue_row(0);
    assert_eq!(all(&ui), "abqcpd", "past and current songs stay");
    ui.remove_queue_row(3);
    assert_eq!(all(&ui), "abqpd");
    ui.execute_action(UiAction::ClearUpcomingQueue);
    assert_eq!(all(&ui), "ab");
    assert_eq!(ui.hybrid_queue_index, 1);
    assert_eq!(ui.play_start_seq, seq, "the current song must not be restarted");
}

#[test]
fn a_song_queued_later_joins_the_ones_already_waiting() {
    let mut ui = ui_playing(PlaybackBackend::Local, &["local:a", "local:b"], "local:a");
    ui.play_next_queue = songs(&["cs:q"]).into();
    ui.execute_action(UiAction::PlayNextTrack(song("local:x")));
    let waiting: Vec<_> = ui.play_next_queue.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(waiting, ["local:x", "cs:q"]);
}

#[test]
fn saved_queue_survives_a_restart_paused_and_without_credentials() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("saved_queue");
    let path = crate::paths::playback_queue_path();
    let be = PlaybackBackend::Local;
    let mut ui = ui_playing(be, &[], "local:b");
    ui.hybrid_queue = songs(&["local:a", "local:b", "subsonic:s:c"]);
    ui.hybrid_queue[2].artwork_url =
        Some("https://nas.example/rest/getCoverArt.view?u=me&t=SECRET&s=salt".to_string());
    ui.hybrid_original_queue = songs(&["subsonic:s:c", "local:b", "local:a"]);
    ui.play_single_hybrid_track_at(1, None);
    ui.clear_playback_loading();
    ui.shuffle_on = true;
    ui.repeat_mode = RepeatMode::All;
    ui.play_next_queue = songs(&["cs:q"]).into();
    ui.on_playback_state_changed(state("local:b", be, "Paused", 83.0, 200.0));
    ui.save_queue_on_exit();

    let text = std::fs::read_to_string(&path).expect("queue file");
    assert!(!text.contains("SECRET") && !text.contains("getCoverArt"), "{text}");

    let _ = native_player::stop_and_clear_timed(std::time::Duration::from_millis(400));
    let mut next = AppUi::new(0);
    next.restore_saved_queue(SavedQueue::read(&path).expect("readable queue file"));
    assert_eq!(ids(&next.hybrid_queue), ["local:a", "local:b", "subsonic:s:c"]);
    assert_eq!(
        ids(&next.hybrid_original_queue),
        ["subsonic:s:c", "local:b", "local:a"]
    );
    assert_eq!(next.hybrid_queue_index, 1);
    assert_eq!(next.play_next_queue.len(), 1);
    assert!(next.shuffle_on);
    assert_eq!(next.repeat_mode, RepeatMode::All);
    assert_eq!(next.smtc.title, "Song local:b");
    assert_eq!(next.smtc.status, "Paused");
    assert!((next.smtc.position_sec - 83.0).abs() < 0.01);
    assert!(!next.playback_loading);
    assert_eq!(next.effective_playing_backend(), be);
    let engine = native_player::get_playback_state();
    assert_eq!(engine.status, "Paused");
    assert!((engine.position_sec - 83.0).abs() < 0.01);

    // Something is loaded already: a late answer from the disk must not replace it.
    let mut other = SavedQueue::read(&path).expect("readable queue file");
    std::mem::swap(&mut other, &mut SavedQueue::default());
    next.restore_saved_queue(other);
    assert_eq!(next.hybrid_queue.len(), 3);

    for damaged in ["", "{\"version\":1,\"tracks\":[", "[]", "{\"version\":99}"] {
        std::fs::write(&path, damaged).unwrap();
        assert!(SavedQueue::read(&path).is_none(), "{damaged:?} must be ignored");
    }
    next.apply_shuffle_mode(false);
    next.apply_repeat_mode(RepeatMode::Off);
    let _ = native_player::stop_and_clear_timed(std::time::Duration::from_millis(400));
}

#[test]
fn restored_list_of_another_player_waits_for_play() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("saved_queue_sp");
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &[], "sp:1");
    ui.hybrid_queue = songs(&["sp:0", "sp:1"]);
    ui.hybrid_queue_index = 1;
    ui.hybrid_queue_active = true;
    ui.save_queue_on_exit();

    let mut next = AppUi::new(0);
    next.restore_saved_queue(
        SavedQueue::read(&crate::paths::playback_queue_path()).expect("queue file"),
    );
    assert_eq!(next.pending_hybrid_start.map(f64::round), Some(60.0));
    // What the idle engine reports does not wipe the restored song.
    next.on_playback_state_changed(SmtcState {
        backend_mode: be.mode_tag().to_string(),
        ..Default::default()
    });
    assert_eq!(next.smtc.title, "Song sp:1");
    next.control_player("seek", Some(90.0));
    assert_eq!(next.pending_hybrid_start, Some(90.0));
    assert_eq!(next.smtc.position_sec, 90.0);
    assert_eq!(next.play_start_seq, 0, "nothing may start before Play");
}

#[test]
fn queue_popover_offers_editing_only_where_the_list_is_ours() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightQueueEdit"));
    renderer.resize(1280, 820, 1.0);
    let mut hits = |ui: &mut AppUi| {
        ui.settings.reduce_motion = true;
        ui.show_queue_popover = true;
        ui.step_and_render_ex(&mut renderer, 0.016, true);
        // Hover the third row.
        let pop = ui.queue_popover_rect;
        ui.on_mouse_move(pop.x + 60.0, ui.queue_row_y(2) + 20.0);
        ui.step_and_render_ex(&mut renderer, 0.016, true);
        let has = |f: fn(&UiAction) -> bool| ui.hit_regions.iter().any(|h| f(&h.action));
        (
            has(|a| matches!(a, UiAction::JumpQueueIndex(2))),
            has(|a| matches!(a, UiAction::RemoveQueueIndex(2))),
            has(|a| matches!(a, UiAction::ClearUpcomingQueue)),
        )
    };
    let list = ["local:a", "local:b", "local:c", "local:d"];
    let mut ui = ui_playing(PlaybackBackend::Local, &list, "local:b");
    assert_eq!(hits(&mut ui), (true, true, true));

    let mut apple = ui_playing(PlaybackBackend::AppleMusicNative, &["1", "2", "3", "4"], "2");
    assert_eq!(hits(&mut apple), (true, false, false));

    // Drag the third row below the last one.
    let mut ui = ui_playing(PlaybackBackend::Local, &[], "local:b");
    ui.hybrid_queue = songs(&list);
    ui.hybrid_queue_index = 1;
    ui.hybrid_queue_active = true;
    hits(&mut ui);
    let pop = ui.queue_popover_rect;
    let rows = [0, 1, 2, 3].map(|i| ui.queue_row_y(i) + 20.0);
    let row_y = |i: f32| rows[i as usize];
    ui.on_mouse_down(pop.x + 60.0, row_y(2.0));
    ui.on_mouse_move(pop.x + 60.0, row_y(3.0));
    hits_nothing_started(&ui);
    ui.on_mouse_up(pop.x + 60.0, row_y(3.0));
    assert_eq!(
        ids(&ui.hybrid_queue),
        ["local:a", "local:b", "local:d", "local:c"]
    );
    assert_eq!(ui.hybrid_queue_index, 1);
    assert!(ui.show_queue_popover);
    // A press without movement still plays the row.
    ui.step_and_render_ex(&mut renderer, 0.016, true);
    ui.on_mouse_move(pop.x + 60.0, row_y(2.0));
    ui.on_mouse_down(pop.x + 60.0, row_y(2.0));
    ui.on_mouse_up(pop.x + 60.0, row_y(2.0));
    assert_eq!(ui.hybrid_queue_index, 2);

    assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

fn hits_nothing_started(ui: &AppUi) {
    assert_eq!(ui.play_start_seq, 0);
}

#[test]
fn apple_music_client_switches_show_only_for_that_client() {
    let (hwnd, com_init, mut renderer) =
        create_offscreen_test_renderer(windows::core::w!("AMLightAudioRows"));
    renderer.resize(1280, 2400, 1.0);
    for (be, want) in [
        (PlaybackBackend::AppleMusicNative, true),
        (PlaybackBackend::NetEase, false),
    ] {
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = true;
        ui.settings.playback_backend = be;
        ui.navigate_to(PageRoute::Settings);
        ui.route_trans = 1.0;
        ui.execute_action(UiAction::SettingsJumpSection(
            settings_nav::SettingsSectionId::Audio,
        ));
        for _ in 0..40 {
            ui.step_and_render_ex(&mut renderer, 0.016, true);
        }
        let shown = |f: fn(&UiAction) -> bool| ui.hit_regions.iter().any(|h| f(&h.action));
        assert!(shown(|a| matches!(a, UiAction::ToggleSmtcPublish)));
        assert_eq!(shown(|a| matches!(a, UiAction::ToggleSoundCheck)), want);
        assert_eq!(shown(|a| matches!(a, UiAction::ToggleCrossfade)), want);
    }
    assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
    drop(renderer);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn opened_file_outside_the_library_can_be_resumed_after_a_restart_and_a_scan() {
    let sandbox = crate::paths::ScopedTestDataDir::temp_unique("saved_queue_file");
    let file = sandbox.root().join("Artist - Opened.wav");
    std::fs::write(&file, local_media::numbered_test_wav()).unwrap();
    let opened = local_media::tracks_from_local_file_paths(std::slice::from_ref(&file));
    let id = opened[0].id.clone();
    let mut ui = ui_playing(PlaybackBackend::Local, &[], "local:x");
    ui.hybrid_queue = opened;
    ui.hybrid_queue_index = 0;
    ui.hybrid_queue_active = true;
    ui.save_queue_on_exit();

    local_media::forget_song_for_test(&id);
    assert!(local_media::find_local_track_path(&id).is_none());
    let mut next = AppUi::new(0);
    next.restore_saved_queue(
        SavedQueue::read(&crate::paths::playback_queue_path()).expect("queue file"),
    );
    let stream = |ui: &AppUi| ui.rt.block_on(local_media::resolve_track_stream(&[], &id));
    assert!(stream(&next).is_ok());
    // Saving again before the song was played must not lose the file either.
    next.save_queue_on_exit();
    assert!(std::fs::read_to_string(crate::paths::playback_queue_path())
        .unwrap()
        .contains("Opened.wav"));

    let music = sandbox.root().join("music");
    std::fs::create_dir_all(&music).unwrap();
    let sources = [LocalNasSource {
        id: "saved-queue-scan".to_string(),
        path_or_url: music.to_string_lossy().into_owned(),
        enabled: true,
        ..Default::default()
    }];
    next.rt.block_on(local_media::scan_and_fetch_home(&sources, true)).unwrap();
    assert!(stream(&next).is_ok(), "a scan must not forget the file");
    local_media::forget_song_for_test(&id);
    let _ = native_player::stop_and_clear_timed(std::time::Duration::from_millis(400));
}

#[test]
fn resume_position_belongs_to_the_restored_song_only() {
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &[], "sp:1");
    ui.hybrid_queue = songs(&["sp:1"]);
    ui.hybrid_queue_index = 0;
    ui.hybrid_queue_active = true;

    // The start fails: Play tries the same song again, from the same place.
    ui.resume_seek_sec = Some(120.0);
    let failed = StartRequest::Ui(ui.play_start_seq);
    ui.on_track_start_failed(failed, "offline".to_string(), false);
    assert_eq!(ui.resume_seek_sec, None);
    assert_eq!(ui.pending_hybrid_start, Some(120.0));

    // An album is played instead: nothing of the old start may reach it.
    ui.resume_seek_sec = Some(120.0);
    let old = StartRequest::Ui(ui.play_start_seq);
    ui.settings.playback_backend = PlaybackBackend::Local;
    ui.settings.local_sources.clear();
    ui.execute_action(UiAction::PlayContainer {
        kind: "local-album".to_string(),
        id: "local:nonexistent-test-album".to_string(),
        shuffle: false,
    });
    assert_eq!(ui.resume_seek_sec, None);
    assert_eq!(ui.pending_hybrid_start, None);
    ui.banner_text = None;
    ui.on_track_start_failed(old, "late".to_string(), false);
    assert_eq!(banner(&ui), "");
}

#[test]
fn a_list_cleared_by_a_source_switch_does_not_return_when_its_start_fails() {
    let mut ui = AppUi::new(0);
    ui.settings.playback_backend = PlaybackBackend::Spotify;
    ui.playing_backend = Some(PlaybackBackend::Spotify);
    ui.play_start_seq = 7;
    ui.restored_list_start = Some((7, songs(&["sp:0", "sp:1"]), 1));
    ui.playback_loading = true;
    ui.switch_playback_backend(PlaybackBackend::ExternalSmtc);
    ui.banner_text = None;
    ui.on_track_start_failed(StartRequest::Ui(7), "late".to_string(), false);
    assert!(!ui.hybrid_queue_active && ui.hybrid_queue.is_empty());
    assert_eq!(ui.pending_hybrid_start, None);
    assert_eq!(banner(&ui), "");
}

#[test]
fn playing_again_outside_the_app_ends_the_pause() {
    let be = PlaybackBackend::AppleMusicNative;
    let mut ui = ui_playing(be, &["1", "2"], "1");
    ui.paused_by_user = true;
    ui.optimistic_pause_until = Some(Instant::now() + std::time::Duration::from_secs(5));
    ui.on_playback_state_changed(state("1", be, "Playing", 60.0, 200.0));
    assert!(ui.paused_by_user, "a late answer from before the pause does not count");
    ui.on_playback_state_changed(state("1", be, "Paused", 60.0, 200.0));
    assert!(ui.paused_by_user);
    ui.optimistic_pause_until = None;
    ui.on_playback_state_changed(state("1", be, "Playing", 61.0, 200.0));
    assert!(!ui.paused_by_user);
}

#[test]
fn a_hidden_visualizer_control_asks_for_no_frames() {
    use crate::visualizers::VizStyle;
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::Visualizer;
    ui.viz_state.style = VizStyle::AudioInspector;
    assert!(ui.viz_switcher_in_view());
    ui.show_lyrics_overlay = true;
    assert!(!ui.viz_switcher_in_view());
    ui.show_lyrics_overlay = false;
    ui.minimal_mode = true;
    assert!(!ui.viz_switcher_in_view());
    ui.minimal_mode = false;
    ui.viz_state.style = VizStyle::AudioLink;
    ui.immersive_viz_hud_alpha = 0.0;
    assert!(!ui.viz_switcher_in_view());
    ui.immersive_viz_hud_alpha = 1.0;
    assert!(ui.viz_switcher_in_view());
}

#[test]
fn only_the_newest_start_is_heard() {
    let mut ui = ui_playing(PlaybackBackend::Spotify, &["sp:1"], "sp:1");
    ui.note_container_start();
    let album = ui.start_ticket();
    assert!(album.is_newest());
    let answer = ui.rt.block_on(album.unless_outdated(async { 7 }));
    assert_eq!(answer, Some(7));

    assert!(!album.is_paused());
    ui.control_player("pause", None);
    assert!(album.is_paused());
    ui.control_player("play", None);
    assert!(!album.is_paused());
    ui.control_player("pause", None);

    // A song is chosen while the album is still being fetched.
    ui.note_container_start();
    assert!(!album.is_newest());
    assert!(!ui.start_ticket().is_paused(), "the pause was for the album");
    let answer = ui.rt.block_on(album.unless_outdated(std::future::pending::<()>()));
    assert_eq!(answer, None);
    ui.begin_optimistic_playback_loading(Some(&song("sp:2")), None);
    let AsyncMsg::TrackStartFailed { request, error, auto } = album.failed("late", false) else {
        panic!("a failed start has its own message");
    };
    ui.on_track_start_failed(request, error, auto);
    assert!(ui.playback_loading, "the song chosen last is still on its way");
    assert_eq!(banner(&ui), "");
}

#[test]
fn the_song_being_replaced_does_not_come_back_while_the_next_one_loads() {
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &["sp:1", "sp:2"], "sp:1");
    ui.begin_optimistic_playback_loading(Some(&song("sp:2")), None);
    ui.on_playback_state_changed(state("sp:1", be, "Playing", 60.4, 200.0));
    assert!(ui.playback_loading);
    assert_eq!(ui.smtc.title, song("sp:2").name);
    // Another choice before the second song starts: the player is still at the first.
    ui.begin_optimistic_playback_loading(Some(&song("sp:3")), None);
    ui.on_playback_state_changed(state("sp:1", be, "Playing", 60.8, 200.0));
    assert_eq!(ui.smtc.title, song("sp:3").name);
    ui.on_playback_state_changed(state("sp:3", be, "Playing", 0.2, 200.0));
    assert!(!ui.playback_loading);

    // The same song started over is recognised by its position.
    ui.on_playback_state_changed(state("sp:3", be, "Playing", 60.0, 200.0));
    ui.begin_optimistic_playback_loading(Some(&song("sp:3")), None);
    ui.on_playback_state_changed(state("sp:3", be, "Playing", 60.2, 200.0));
    assert!(ui.playback_loading);
    ui.on_playback_state_changed(state("sp:3", be, "Playing", 0.2, 200.0));
    assert!(!ui.playback_loading);
}

#[test]
fn quick_play_and_pause_presses_end_in_the_last_one() {
    let ui = AppUi::new(0);
    let lane = super::queue_control::CommandLane::default();
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let presses: Vec<_> = (0..5).map(|i| (i, lane.enter())).collect();
    let tasks: Vec<_> = presses
        .into_iter()
        .rev()
        .map(|(i, turn)| {
            let sent = sent.clone();
            ui.rt.spawn(async move {
                if turn.wait().await.is_some() {
                    sent.lock().unwrap().push(i);
                }
            })
        })
        .collect();
    for t in tasks {
        ui.rt.block_on(t).unwrap();
    }
    assert_eq!(*sent.lock().unwrap(), [4]);
}

#[test]
fn choosing_a_waiting_song_skips_the_ones_before_it_and_keeps_the_shuffled_order() {
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &["sp:3", "sp:1", "sp:2"], "sp:3");
    ui.shuffle_on = true;
    ui.play_next_queue = songs(&["sp:a", "sp:b", "sp:c"]).into();
    let row = {
        let (q, _, _) = ui.active_queue_tracks_with_offset();
        assert_eq!(ids(&q), ["sp:3", "sp:a", "sp:b", "sp:c", "sp:1", "sp:2"]);
        q.iter().position(|t| t.id == "sp:b").unwrap()
    };
    ui.execute_action(UiAction::JumpQueueIndex(row));
    assert_eq!(ui.smtc.title, song("sp:b").name);
    let (q, _, _) = ui.active_queue_tracks_with_offset();
    assert_eq!(ids(&q), ["sp:3", "sp:a", "sp:b", "sp:c", "sp:1", "sp:2"]);
    assert_eq!(ids(&Vec::from(ui.play_next_queue.clone())), ["sp:c"]);
}

#[test]
fn every_native_queue_tag_counts_as_the_native_player() {
    for be in [
        PlaybackBackend::NetEase,
        PlaybackBackend::QQMusic,
        PlaybackBackend::KuGou,
        PlaybackBackend::Local,
        PlaybackBackend::Bilibili,
        PlaybackBackend::CustomSource,
        PlaybackBackend::AppleMusicWeb,
        PlaybackBackend::ApplePodcasts,
    ] {
        assert!(is_native_player_tag(be.mode_tag()), "{be:?}");
        assert_eq!(native_tag_to_backend(be.mode_tag()), be);
    }
    for be in [PlaybackBackend::Spotify] {
        assert!(!is_native_player_tag(be.mode_tag()), "{be:?}");
    }
}

#[test]
fn a_search_typed_before_leaving_the_page_does_not_pull_the_user_back() {
    let mut ui = AppUi::new(0);
    for q in ["tay", "taylor", "taylor s"] {
        let key = ui.search_cache_key_for_page(q, 1);
        ui.put_search_cache(key, SearchCatalogPayload { songs: songs(&[q]), ..Default::default() });
    }
    ui.route = PageRoute::Search;
    ui.search_focused = true;
    let typed = |ui: &mut AppUi, q: &str| {
        ui.search_query = q.to_string();
        ui.typed_search_route = Some(ui.route.clone());
        if q == "taylor s" {
            ui.route = PageRoute::Radio;
            ui.scroll_y = 50.0;
        }
        ui.dispatch_typed_search(q.to_string());
    };
    typed(&mut ui, "tay");
    typed(&mut ui, "taylor");
    assert_eq!(ui.search_recent_queries, ["taylor"], "one search, typed in two steps");
    typed(&mut ui, "tay");
    assert_eq!(ui.search_recent_queries, ["taylor"], "erasing is not searching");
    typed(&mut ui, "taylor s");
    assert_eq!(ui.route, PageRoute::Radio);
    assert_eq!(ui.scroll_y, 50.0);
    assert_eq!(ui.search_songs[0].id, "taylor s", "the results are ready for the way back");
    assert_eq!(ui.search_recent_queries, ["taylor s"]);
}

#[test]
fn a_repeated_song_is_played_again_in_the_history() {
    let be = PlaybackBackend::Local;
    let mut ui = ui_playing(be, &["local:1"], "local:1");
    let heard = |ui: &mut AppUi, pos: f64| {
        let s = ui.active_play_session.as_mut().unwrap();
        (s.accumulated_sec, s.last_pos_sec) = (120.0, pos);
        (s.reported_local, s.reported_cloud) = (true, true);
    };
    let starts_anew = |ui: &mut AppUi| {
        ui.smtc.position_sec = 0.4;
        ui.update_active_play_session(be);
        !ui.active_play_session.as_ref().unwrap().reported_local
    };
    heard(&mut ui, 90.0);
    assert!(!starts_anew(&mut ui), "going back in the song is the same play");
    heard(&mut ui, 199.0);
    assert!(starts_anew(&mut ui));
}

#[test]
fn netease_hears_of_a_play_when_it_starts_and_when_it_ends() {
    let be = PlaybackBackend::NetEase;
    let mut ui = ui_playing(be, &["ne:1", "ne:2"], "ne:1");
    let at = |ui: &mut AppUi, heard: f64, pos: f64| {
        ui.active_play_session.as_mut().unwrap().accumulated_sec = heard;
        ui.smtc.position_sec = pos;
        ui.update_active_play_session(be);
        let s = ui.active_play_session.as_ref().unwrap();
        (s.reported_start, s.reported_local, s.reported_cloud)
    };
    let end = ui.smtc.duration_sec - 2.0;
    assert_eq!(at(&mut ui, 2.0, 2.0), (false, false, false));
    assert_eq!(at(&mut ui, 6.0, 6.0), (true, false, false));
    assert_eq!(at(&mut ui, 90.0, 90.0), (true, true, false), "the time is not known yet");
    assert_eq!(at(&mut ui, 150.0, end), (true, true, true));
}

#[test]
fn covers_already_shown_survive_a_refresh_without_them() {
    let mut ui = AppUi::new(0);
    ui.route = PageRoute::ContainerDetail {
        kind: "albums".to_string(),
        id: "9".to_string(),
        title_hint: String::new(),
    };
    let detail = |tracks: Vec<AgentTrackInput>| ContainerDetailData {
        kind: "albums".to_string(),
        id: "9".to_string(),
        title: String::new(),
        subtitle: String::new(),
        description: String::new(),
        artwork_url: None,
        motion_video_url: None,
        tracks,
        related_albums: Vec::new(),
        release_sections: Vec::new(),
    };
    let mut shown = songs(&["i.a", "2", "3"]);
    shown[0].catalog_id = Some("1".to_string());
    shown[0].artwork_url = Some("a".to_string());
    shown[1].artwork_url = Some("b".to_string());
    ui.apply_loaded_container_detail(detail(shown));
    let mut fresh = songs(&["1", "2", "3"]);
    fresh[1].artwork_url = Some("new".to_string());
    ui.apply_loaded_container_detail(detail(fresh));
    let covers: Vec<_> = ui.detail_data.as_ref().unwrap().tracks.iter()
        .map(|t| t.artwork_url.as_deref())
        .collect();
    assert_eq!(covers, [Some("a"), Some("new"), None]);
}

#[test]
fn the_play_button_of_a_list_passes_over_songs_that_cannot_be_played() {
    let mut list = songs(&["ne:1", "ne:2", "ne:3"]);
    list[0].audio_traits = vec!["ne:play-none".to_string(), "ne:no-copyright".to_string()];
    list[2].audio_traits = vec!["ne:play-none".to_string(), "vip".to_string()];
    assert_eq!(first_playable(&list, 0, false), 1);
    assert_eq!(first_playable(&list, 2, false), 1, "goes on from the top");
    assert_eq!(first_playable(&list, 2, true), 2);
    assert_eq!(first_playable(&list[..1], 0, true), 0);
}

#[test]
fn previous_and_the_ends_of_the_list_work_the_same_on_spotify() {
    let be = PlaybackBackend::Spotify;
    let mut ui = ui_playing(be, &["sp:1", "sp:2"], "sp:1");
    ui.control_player("prev", None);
    assert_eq!(ui.smtc.title, song("sp:1").name);
    assert!(ui.smtc.position_sec < 1.0, "a song under way starts over");
    assert_eq!(banner(&ui), "");
    ui.control_player("prev", None);
    assert_eq!(banner(&ui), "已是第一首");

    ui.banner_text = None;
    ui.control_player("next", None);
    assert_eq!(banner(&ui), "");
    ui.on_playback_state_changed(state("sp:2", be, "Playing", 60.0, 200.0));
    ui.control_player("next", None);
    assert_eq!(banner(&ui), "已是最后一首");
    ui.banner_text = None;
    ui.apply_repeat_mode(RepeatMode::All);
    ui.control_player("next", None);
    assert_eq!(banner(&ui), "");
}

#[test]
fn a_song_of_another_player_cannot_be_queued() {
    let mut ui = ui_playing(PlaybackBackend::ExternalSmtc, &[], "");
    ui.settings.playback_backend = PlaybackBackend::ExternalSmtc;
    ui.smtc.title = "Song".to_string();
    ui.smtc.artist = "Artist".to_string();
    let theirs = AgentTrackInput {
        name: "Song".to_string(),
        artist_name: "Artist".to_string(),
        ..Default::default()
    };
    ui.execute_action(UiAction::PlayNextTrack(theirs.clone()));
    assert!(ui.play_next_queue.is_empty() && !ui.hybrid_queue_active);
    ui.execute_action(UiAction::NextTrack);
    assert!(!ui.hybrid_queue_active, "Next still goes to that player");

    // Browsing another source meanwhile does not make it playable.
    ui.settings.playback_backend = PlaybackBackend::AppleMusicNative;
    assert!(!ui.can_queue(&theirs));
    assert!(ui.can_queue(&song("local:x")));
}

#[test]
fn previous_right_after_next_is_not_lost() {
    for be in [PlaybackBackend::Spotify] {
        let mut ui = ui_playing(be, &["sp:1", "sp:2", "sp:3"], "sp:2");
        ui.on_playback_state_changed(state("sp:2", be, "Playing", 60.0, 200.0));
        ui.control_player("next", None);
        // The player has moved on, the song left behind is still on screen.
        ui.control_player("prev", None);
        assert!(ui.seek_antibounce_lock.is_none(), "{be:?} took it for a restart");
        // Once the new song shows, a press well into it starts it over again.
        ui.on_playback_state_changed(state("sp:3", be, "Playing", 60.0, 200.0));
        ui.control_player("prev", None);
        assert!(ui.seek_antibounce_lock.is_some(), "{be:?}");
    }
}

#[test]
fn a_pause_is_not_listening() {
    let be = PlaybackBackend::NetEase;
    let mut ui = ui_playing(be, &["ne:1"], "ne:1");
    let after = |ui: &mut AppUi, sec: u64, status: &str| {
        let sess = ui.active_play_session.as_mut().unwrap();
        sess.last_tick -= std::time::Duration::from_secs(sec);
        ui.smtc.status = status.into();
        ui.update_active_play_session(be);
        ui.active_play_session.as_ref().unwrap().accumulated_sec.round()
    };
    assert_eq!(after(&mut ui, 2, "Playing"), 2.0);
    assert_eq!(after(&mut ui, 1, "Paused"), 3.0, "the second before the pause was heard");
    assert_eq!(after(&mut ui, 4, "Playing"), 3.0, "the pause was not");
    assert_eq!(after(&mut ui, 1, "Playing"), 4.0);
}

#[test]
fn play_after_the_sleep_timer_ended_a_song_starts_the_next_one() {
    let mut ui = ui_playing(PlaybackBackend::Local, &[], "local:a");
    ui.hybrid_queue = songs(&["local:a", "local:b"]);
    ui.hybrid_queue_active = true;
    let stop_at_end = |ui: &mut AppUi| {
        native_player::begin_track_transition_gen();
        native_player::end_song_for_test();
        ui.clear_playback_loading();
        ui.smtc.status = "Paused".to_string();
        ui.smtc.position_sec = ui.smtc.duration_sec;
    };
    ui.apply_repeat_mode(RepeatMode::One);
    stop_at_end(&mut ui);
    ui.execute_action(UiAction::TogglePlayPause);
    assert_eq!(ui.hybrid_queue_index, 0, "repeat one plays it again");
    ui.apply_repeat_mode(RepeatMode::Off);
    stop_at_end(&mut ui);
    ui.smtc.position_sec = 60.0;
    ui.execute_action(UiAction::TogglePlayPause);
    assert_eq!(ui.hybrid_queue_index, 0, "sought back into the song");
    stop_at_end(&mut ui);
    ui.execute_action(UiAction::TogglePlayPause);
    assert_eq!(ui.hybrid_queue_index, 1);
    stop_at_end(&mut ui);
    ui.execute_action(UiAction::TogglePlayPause);
    assert_eq!(ui.hybrid_queue_index, 1);
    assert_ne!(banner(&ui), "已是最后一首", "nothing follows: play the last one again");
    ui.apply_repeat_mode(RepeatMode::All);
    stop_at_end(&mut ui);
    ui.execute_action(UiAction::TogglePlayPause);
    assert_eq!(ui.hybrid_queue_index, 0, "the list starts over");
}

#[test]
fn the_sleep_timer_ends_a_song_on_repeat_one() {
    for be in [PlaybackBackend::Spotify, PlaybackBackend::AppleMusicWeb] {
        let mut ui = ui_playing(be, &["sp:1", "sp:2"], "sp:1");
        ui.apply_repeat_mode(RepeatMode::One);
        ui.set_sleep_timer(999);
        ui.on_playback_state_changed(state("sp:1", be, "Playing", 198.5, 200.0));
        assert!(ui.sleep_timer.is_active());
        ui.on_playback_state_changed(state("sp:1", be, "Playing", 0.4, 200.0));
        assert!(!ui.sleep_timer.is_active(), "{be:?} plays on all night");
        assert_eq!(ui.smtc.status, "Paused");

        // Going back to the start by hand is no end.
        let mut ui = ui_playing(be, &["sp:1", "sp:2"], "sp:1");
        ui.set_sleep_timer(999);
        ui.on_playback_state_changed(state("sp:1", be, "Playing", 198.5, 200.0));
        ui.control_player("seek", Some(0.0));
        ui.on_playback_state_changed(state("sp:1", be, "Playing", 0.4, 200.0));
        assert!(ui.sleep_timer.is_active());
    }
}

#[test]
fn unmuting_goes_back_to_the_volume_that_was_chosen() {
    let mut ui = AppUi::new(0);
    ui.execute_action(UiAction::SetVolumeRatio(0.6));
    ui.execute_action(UiAction::SetVolumeRatio(0.2));
    ui.execute_action(UiAction::ToggleMute);
    assert_eq!(ui.settings.playback_volume, 0.0);
    let saved = serde_json::to_string(&ui.settings).unwrap();
    ui.execute_action(UiAction::ToggleMute);
    assert_eq!(ui.settings.playback_volume, 0.2);
    // Pulled down to silence with the slider.
    ui.apply_volume_drag_ratio(0.07, false);
    ui.apply_volume_drag_ratio(0.0, true);
    ui.execute_action(UiAction::ToggleMute);
    assert_eq!(ui.settings.playback_volume, 0.2);
    // Muted when the app was closed.
    let mut later = AppUi::new(0);
    later.settings = serde_json::from_str(&saved).unwrap();
    later.smtc.volume = None;
    later.execute_action(UiAction::ToggleMute);
    assert_eq!(later.settings.playback_volume, 0.2);
}

#[test]
fn only_a_list_without_files_is_given_up_when_offline() {
    let mut ui = ui_playing(PlaybackBackend::NetEase, &["ne:1", "ne:2"], "ne:1");
    assert!(ui.list_needs_the_network());
    ui.play_next_queue = songs(&["local:a"]).into();
    assert!(!ui.list_needs_the_network());
    ui.play_next_queue.clear();
    ui.hybrid_queue = songs(&["ne:1", "local:a"]);
    ui.hybrid_queue_active = true;
    assert!(!ui.list_needs_the_network());
    let ui = ui_playing(PlaybackBackend::Local, &["local:a"], "local:a");
    assert!(!ui.list_needs_the_network(), "a missing file is no matter of the network");
}
