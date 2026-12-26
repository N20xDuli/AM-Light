use super::*;

fn sample_track(id: &str, catalog_id: Option<&str>, name: &str, artist: &str) -> AgentTrackInput {
    AgentTrackInput {
        id: id.to_string(),
        catalog_id: catalog_id.map(str::to_string),
        kind: Some("song".to_string()),
        name: name.to_string(),
        artist_name: artist.to_string(),
        album_name: "Album".to_string(),
        duration_sec: 210.0,
        artwork_url: None,
        audio_traits: Vec::new(),
    }
}

fn arm_play_expectation(
    snap: &mut SharedSnapshot,
    epoch: u64,
    req_id: &str,
    adam_id: &str,
    title: &str,
    artist: &str,
) {
    snap.cmd_epoch = epoch;
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
        cmd_epoch: epoch,
        command_id: 5000,
        expected_adam_id: adam_id.to_string(),
        expected_requested_id: req_id.to_string(),
        expected_library_item_id: None,
        expected_title: title.to_string(),
        expected_artist: artist.to_string(),
        sent_params_summary: format!("req={req_id}, adam={adam_id}"),
        sent_at: Instant::now(),
    });
}

#[test]
fn play_track_mismatch_detected_once_and_anti_false_positives_pass() {
    // 1. Real mismatch: requested Track A (1001), settled Track B (2002)
    let mut snap = SharedSnapshot::default();
    arm_play_expectation(&mut snap, 7, "1001", "1001", "Song Alpha", "Artist A");
    let rec = snap
        .evaluate_settled_play_track(
            Some("2002"),
            Some("Song Beta"),
            Some("Artist B"),
            Some(42),
            "playback_event",
        )
        .expect("Must detect play_track_mismatch");
    assert_eq!(rec.event.kind, "play_track_mismatch");
    assert_eq!(rec.event.command_name, "StartOrQueuePlayback");
    assert_eq!(rec.event.command_id, 5000);
    assert_eq!(rec.event.expected_adam_id, "1001");
    assert_eq!(rec.event.actual_adam_id, "2002");
    assert_eq!(snap.pending_mismatches.len(), 1);
    assert_eq!(snap.recent_mismatches.len(), 1);
    // Second call must NOT double-fire
    assert!(snap
        .evaluate_settled_play_track(
            Some("2002"),
            Some("Song Beta"),
            Some("Artist B"),
            Some(42),
            "sync_queue_state",
        )
        .is_none());

    // 2. Anti-FP: exact adam_id match
    let mut snap2 = SharedSnapshot::default();
    arm_play_expectation(&mut snap2, 8, "1001", "1001", "Song Alpha", "Artist A");
    assert!(snap2
        .evaluate_settled_play_track(
            Some("1001"),
            Some("Different Localized Title"),
            Some("Artist A"),
            Some(43),
            "playback_event",
        )
        .is_none());

    // 3. Anti-FP: library ID `i.xxxx` resolving to catalog storeAdamID without title yet
    let mut snap3 = SharedSnapshot::default();
    arm_play_expectation(
        &mut snap3,
        9,
        "i.AbCdEf123",
        "i.AbCdEf123",
        "My Library Track",
        "Artist C",
    );
    assert!(snap3
        .evaluate_settled_play_track(Some("99887766"), None, None, Some(44), "playback_event")
        .is_none());

    // 4. Anti-FP: storefront catalog ID remap with matching normalized title
    let mut snap4 = SharedSnapshot::default();
    arm_play_expectation(
        &mut snap4,
        10,
        "1001",
        "1001",
        "Bohemian Rhapsody (Remastered 2011)",
        "Queen",
    );
    assert!(snap4
        .evaluate_settled_play_track(
            Some("777777"),
            Some("Bohemian Rhapsody"),
            Some("Queen"),
            Some(45),
            "sync_queue_state",
        )
        .is_none());

    // 5. Anti-FP: empty packet without adam ID or title must NOT consume or trigger
    let mut snap5 = SharedSnapshot::default();
    arm_play_expectation(&mut snap5, 11, "1001", "1001", "Song Alpha", "Artist A");
    assert!(snap5
        .evaluate_settled_play_track(None, None, None, Some(46), "playback_event")
        .is_none());
    assert!(snap5.pending_expectation.is_some());

    // 6. Anti-FP: superseded cmd_epoch must NOT trigger
    let mut snap6 = SharedSnapshot::default();
    arm_play_expectation(&mut snap6, 12, "1001", "1001", "Song Alpha", "Artist A");
    snap6.cmd_epoch = 13;
    assert!(snap6
        .evaluate_settled_play_track(
            Some("2002"),
            Some("Song Beta"),
            Some("Artist B"),
            Some(47),
            "playback_event",
        )
        .is_none());
}

#[test]
fn skip_noop_detection_and_anti_false_positives() {
    let base_now = Instant::now();
    let after_delay = base_now + Duration::from_millis(1700);
    let before_delay = base_now + Duration::from_millis(800);

    let make_skip_snap = |action: &str,
                          from_pos: f64,
                          cur_pos: f64,
                          has_adj: bool,
                          saw_restart: bool,
                          transition_pending: bool| {
        let mut snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.cmd_epoch = 20;
        snap.pqi_id = Some(500);
        snap.adam_id = Some("1001".to_string());
        snap.title = "Track 1".to_string();
        snap.anchor_pos_sec = cur_pos;
        snap.anchor_instant = None;
        snap.transition_from_pqi = transition_pending.then_some(500);
        snap.pending_expectation = Some(PendingPlaybackExpectation::SkipTrack {
            cmd_epoch: 20,
            action: action.to_string(),
            command_id: if action == "next" { 5007 } else { 5006 },
            from_pqi: Some(500),
            from_adam_id: Some("1001".to_string()),
            from_title: "Track 1".to_string(),
            from_pos_sec: from_pos,
            has_adjacent_track: has_adj,
            expected_next_title: "Track 2".to_string(),
            expected_next_adam_id: "1002".to_string(),
            saw_backend_restart_pos: saw_restart,
            sent_at: base_now,
        });
        snap
    };

    // 1. Before 1.6s delay -> must NOT fire yet
    let mut s_early = make_skip_snap("next", 10.0, 10.8, true, false, true);
    assert!(s_early.evaluate_skip_noop(before_delay).is_none());
    assert!(s_early.pending_expectation.is_some());

    // 2. Real next no-op after 1.6s -> MUST fire skip_noop
    let rec = s_early
        .evaluate_skip_noop(after_delay)
        .expect("Must detect skip_noop for SkipNext");
    assert_eq!(rec.event.kind, "skip_noop");
    assert_eq!(rec.event.command_name, "SkipNext");
    assert_eq!(rec.event.command_id, 5007);
    assert_eq!(rec.event.expected_title, "Track 2");
    assert_eq!(rec.event.actual_title, "Track 1");

    // 3. Anti-FP: end of queue (`has_adjacent_track == false`) -> NO fire
    let mut s_end = make_skip_snap("next", 10.0, 11.6, false, false, true);
    assert!(s_end.evaluate_skip_noop(after_delay).is_none());

    // 4. Anti-FP: pqi changed -> cleared, NO fire
    let mut s_moved = make_skip_snap("next", 10.0, 0.5, true, false, false);
    s_moved.pqi_id = Some(501);
    assert!(s_moved.evaluate_skip_noop(after_delay).is_none());

    // 5. Anti-FP: prev restarting from > 3.0s back to < 2.5s -> NO fire
    let mut s_prev_restart = make_skip_snap("prev", 15.0, 1.2, true, true, false);
    assert!(s_prev_restart.evaluate_skip_noop(after_delay).is_none());

    // 6. Real prev no-op from > 3.0s where position stayed high (16.6s) -> MUST fire
    let mut s_prev_stuck_high = make_skip_snap("prev", 15.0, 16.6, true, false, false);
    let rec_prev = s_prev_stuck_high
        .evaluate_skip_noop(after_delay)
        .expect("Must detect SkipPrevious no-op when track did not restart or switch");
    assert_eq!(rec_prev.event.kind, "skip_noop");
    assert_eq!(rec_prev.event.command_name, "SkipPrevious");
    assert_eq!(rec_prev.event.command_id, 5006);

    // 7. Real prev no-op from > 3.0s where optimistic anchor was 0.0 but transition never cleared
    let mut s_prev_stuck_opt0 = make_skip_snap("prev", 15.0, 0.0, true, false, true);
    assert!(s_prev_stuck_opt0.evaluate_skip_noop(after_delay).is_some());

    // 8. Real prev no-op from <= 3.0s -> MUST fire
    let mut s_prev_early = make_skip_snap("prev", 1.5, 0.2, true, false, false);
    assert!(s_prev_early.evaluate_skip_noop(after_delay).is_some());

    // 9. Anti-FP: player stopped -> NO fire
    let mut s_stopped = make_skip_snap("next", 10.0, 0.0, true, false, false);
    s_stopped.status = "Stopped".to_string();
    assert!(s_stopped.evaluate_skip_noop(after_delay).is_none());

    // 10. Anti-FP: superseded cmd_epoch -> NO fire
    let mut s_superseded = make_skip_snap("next", 10.0, 11.6, true, false, true);
    s_superseded.cmd_epoch = 21;
    assert!(s_superseded.evaluate_skip_noop(after_delay).is_none());
}

#[test]
fn command_error_recording_ring_cap_and_adjacent_queue_lookup() {
    let mut snap = SharedSnapshot::default();
    snap.title = "Now Playing".to_string();
    snap.adam_id = Some("3003".to_string());
    for i in 0..15 {
        let rec = snap.record_command_error_mismatch(
            "SkipNext",
            5007,
            -50 - i,
            "Expected".to_string(),
            "4004".to_string(),
            "action=next".to_string(),
        );
        assert_eq!(rec.event.kind, "command_error");
        assert_eq!(rec.event.err_code, -50 - i);
        assert_eq!(rec.event.command_id, 5007);
    }
    assert_eq!(snap.recent_mismatches.len(), RECENT_MISMATCH_RING_CAP);
    assert_eq!(snap.recent_mismatches.front().unwrap().err_code, -55);
    assert_eq!(snap.recent_mismatches.back().unwrap().err_code, -64);

    let q = vec![
        sample_track("i.1", Some("101"), "First", "A"),
        sample_track("i.2", Some("102"), "Second", "B"),
        sample_track("i.3", Some("103"), "Third", "C"),
    ];
    assert_eq!(
        find_adjacent_queue_track(&q, Some("101"), None, "prev"),
        None
    );
    assert_eq!(
        find_adjacent_queue_track(&q, Some("101"), None, "next"),
        Some(("Second".to_string(), "102".to_string()))
    );
    assert_eq!(
        find_adjacent_queue_track(&q, None, Some("i.2"), "prev"),
        Some(("First".to_string(), "101".to_string()))
    );
    assert_eq!(
        find_adjacent_queue_track(&q, Some("103"), None, "next"),
        None
    );
}

#[cfg(target_os = "windows")]
static TEST_SHARED_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn transient_playback_placeholder_title_matches_known_locales_only() {
    for placeholder in [
        "正在连接…",
        "正在连接...",
        "  正在連線…  ",
        "正在加载。",
        "正在载入·",
        "加载中…",
        "載入中",
        "连接中...",
        "連線中",
        "缓冲中…",
        "緩衝中",
        "准备中…",
        "準備中",
        "Connecting…",
        "CONNECTING...",
        "  loading  ",
        "Buffering…",
        "Preparing.",
        "接続中…",
        "読み込み中",
        "読込中...",
        "연결 중…",
        "로딩 중",
        "불러오는 중…",
        "Verbinden…",
        "Laden...",
        "Connexion…",
        "Chargement",
        "Conectando…",
        "Cargando...",
    ] {
        assert!(
            is_transient_playback_placeholder_title(placeholder),
            "expected placeholder title to match: {placeholder:?}"
        );
    }

    for real_or_unknown in [
        "",
        "   ",
        "…",
        "...",
        "海鸥",
        "Bohemian Rhapsody",
        "Connecting People",
        "Łączenie…",
    ] {
        assert!(
            !is_transient_playback_placeholder_title(real_or_unknown),
            "expected non-placeholder title NOT to match static table: {real_or_unknown:?}"
        );
    }
}

#[test]
fn unknown_locale_connecting_placeholder_waits_then_detects_wrong_track() {
    // 1. Unknown-locale connecting placeholder (`Łączenie…`, no adam ID, no artist, awaiting onset)
    // must NOT trigger mismatch and must leave `pending_expectation` armed.
    let mut snap = SharedSnapshot::default();
    snap.title = "海鸥".to_string();
    snap.adam_id = Some("1440857781".to_string());
    snap.duration_sec = 240.0;
    snap.can_be_positioned = true;
    snap.scrubber_indeterminate = false;
    snap.awaiting_audio_onset = true;
    arm_play_expectation(&mut snap, 31, "1440857781", "1440857781", "海鸥", "逃跑计划");

    assert!(snap
        .evaluate_settled_play_track(
            None,
            Some("Łączenie…"),
            None,
            Some(11109),
            "playback_event",
        )
        .is_none());
    assert!(
        snap.pending_expectation.is_some(),
        "pending_expectation must stay armed past unknown-locale connecting placeholder"
    );

    // 2. Subsequent WRONG real track carrying storeAdamID MUST trigger `play_track_mismatch`.
    let rec = snap
        .evaluate_settled_play_track(
            Some("99999999"),
            Some("Wrong Track"),
            None,
            Some(11109),
            "playback_event",
        )
        .expect("Must detect play_track_mismatch on subsequent wrong real track");
    assert_eq!(rec.event.kind, "play_track_mismatch");
    assert_eq!(rec.event.expected_adam_id, "1440857781");
    assert_eq!(rec.event.actual_adam_id, "99999999");
    assert_eq!(rec.event.actual_title, "Wrong Track");
    assert!(snap.pending_expectation.is_none());

    // 3. Real wrong track without adam ID but with settled artist still triggers mismatch.
    let mut snap_artist = SharedSnapshot::default();
    snap_artist.awaiting_audio_onset = true;
    arm_play_expectation(
        &mut snap_artist,
        32,
        "1440857781",
        "1440857781",
        "海鸥",
        "逃跑计划",
    );
    let rec_artist = snap_artist
        .evaluate_settled_play_track(
            None,
            Some("Wrong Track"),
            Some("Wrong Artist"),
            Some(11110),
            "playback_event",
        )
        .expect("Real wrong track with artist must still trigger mismatch");
    assert_eq!(rec_artist.event.kind, "play_track_mismatch");

    // 4. Real wrong track without adam ID or artist still triggers once playback is settled.
    let mut snap_settled = SharedSnapshot::default();
    snap_settled.scrubber_indeterminate = false;
    snap_settled.awaiting_audio_onset = false;
    snap_settled.can_be_positioned = true;
    snap_settled.duration_sec = 215.0;
    arm_play_expectation(
        &mut snap_settled,
        33,
        "1440857781",
        "1440857781",
        "海鸥",
        "逃跑计划",
    );
    let rec_settled = snap_settled
        .evaluate_settled_play_track(
            None,
            Some("Wrong Track"),
            None,
            Some(11111),
            "playback_event",
        )
        .expect("Settled real wrong track must still trigger mismatch");
    assert_eq!(rec_settled.event.kind, "play_track_mismatch");
}

#[cfg(target_os = "windows")]
#[test]
fn connecting_placeholder_plist_sequence_and_unknown_locale_wrong_track_e2e() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();

    // Scenario A: Real AMPLibraryAgent plist sequence (`pending_play_tracks = true`):
    // pb_invoke(pqiID=11109, line1="正在连接…", no descriptor) -> 0 mismatch, stays armed,
    // snap.title & snap.adam_id preserved -> subsequent pb_invoke with matching storeAdamID
    // -> 0 mismatch, pending_expectation cleared.
    let epoch_a = 9101u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch_a;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = true;
        snap.pqi_id = Some(11108);
        snap.transition_from_pqi = Some(11108);
        snap.adam_id = Some("1440857781".to_string());
        snap.title = "海鸥".to_string();
        snap.artist = "逃跑计划".to_string();
        snap.duration_sec = 240.0;
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch_a,
            command_id: 5000,
            expected_adam_id: "1440857781".to_string(),
            expected_requested_id: "1440857781".to_string(),
            expected_library_item_id: None,
            expected_title: "海鸥".to_string(),
            expected_artist: "逃跑计划".to_string(),
            sent_params_summary: "test_connecting_seq".to_string(),
            sent_at: Instant::now(),
        });
    }

    let connecting_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11109)),
            ("line1", PlistValue::String("正在连接…".to_string())),
        ]),
    )]);
    dispatch_playback_event_plist(&connecting_pkt);

    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert!(
            snap.pending_expectation.is_some(),
            "pending_expectation must stay armed after connecting placeholder"
        );
        assert_eq!(snap.title, "海鸥");
        assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
        assert_eq!(snap.pqi_id, Some(11109));
    }

    let settled_match_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11109)),
            ("line1", PlistValue::String("海鸥".to_string())),
            ("line2", PlistValue::String("逃跑计划 — 世界".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::String("1440857781".to_string()))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&settled_match_pkt);

    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert!(
            snap.pending_expectation.is_none(),
            "pending_expectation must clear cleanly on matching storeAdamID"
        );
        assert_eq!(snap.title, "海鸥");
        assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
    }

    // Scenario B: `pqi_switched` with `pending_play_tracks = false` + `正在连接…` (no descriptor)
    // must NOT overwrite snap.title or wipe snap.adam_id, and subsequent `sync_queue_state`
    // with matching storeAdamID clears `pending_expectation` cleanly.
    let epoch_b = 9102u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch_b;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = false;
        snap.pqi_id = Some(11108);
        snap.adam_id = Some("1440857781".to_string());
        snap.title = "海鸥".to_string();
        snap.artist = "逃跑计划".to_string();
        snap.duration_sec = 240.0;
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch_b,
            command_id: 5000,
            expected_adam_id: "1440857781".to_string(),
            expected_requested_id: "1440857781".to_string(),
            expected_library_item_id: None,
            expected_title: "海鸥".to_string(),
            expected_artist: "逃跑计划".to_string(),
            sent_params_summary: "test_pqi_switched_placeholder".to_string(),
            sent_at: Instant::now(),
        });
    }
    dispatch_playback_event_plist(&connecting_pkt);

    assert!(take_pending_playback_mismatches().is_empty());
    {
        let mut snap = SHARED.write().unwrap();
        assert!(snap.pending_expectation.is_some());
        assert_eq!(snap.title, "海鸥");
        assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
        assert_eq!(snap.duration_sec, 240.0);
        assert!(snap
            .evaluate_settled_play_track(
                Some("1440857781"),
                Some("海鸥"),
                Some("逃跑计划"),
                Some(11109),
                "sync_queue_state",
            )
            .is_none());
        assert!(snap.pending_expectation.is_none());
    }

    // Scenario C: Unknown-locale connecting placeholder (`Łączenie…`, no adam ID, no artist,
    // `awaiting_audio_onset = true`) -> 0 mismatch, stays armed, title/adam_id preserved ->
    // followed by WRONG real track (`storeAdamID="99999999"`, `line1="Wrong Track"`) ->
    // DOES emit `play_track_mismatch`.
    let epoch_c = 9103u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch_c;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = false;
        snap.pqi_id = Some(11108);
        snap.adam_id = Some("1440857781".to_string());
        snap.title = "海鸥".to_string();
        snap.artist = "逃跑计划".to_string();
        snap.duration_sec = 240.0;
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = false;
        snap.can_be_positioned = true;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch_c,
            command_id: 5000,
            expected_adam_id: "1440857781".to_string(),
            expected_requested_id: "1440857781".to_string(),
            expected_library_item_id: None,
            expected_title: "海鸥".to_string(),
            expected_artist: "逃跑计划".to_string(),
            sent_params_summary: "test_unknown_locale_placeholder".to_string(),
            sent_at: Instant::now(),
        });
    }

    let unknown_locale_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11109)),
            ("line1", PlistValue::String("Łączenie…".to_string())),
        ]),
    )]);
    dispatch_playback_event_plist(&unknown_locale_pkt);

    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert!(snap.pending_expectation.is_some());
        assert_eq!(snap.title, "海鸥");
        assert_eq!(snap.adam_id.as_deref(), Some("1440857781"));
    }

    let wrong_real_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11109)),
            ("line1", PlistValue::String("Wrong Track".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "storeAdamID",
                        PlistValue::String("99999999".to_string()),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&wrong_real_pkt);

    let pending = take_pending_playback_mismatches();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "play_track_mismatch");
    assert_eq!(pending[0].expected_adam_id, "1440857781");
    assert_eq!(pending[0].actual_adam_id, "99999999");
    assert_eq!(pending[0].actual_title, "Wrong Track");
    {
        let snap = SHARED.read().unwrap();
        assert!(snap.pending_expectation.is_none());
        assert_eq!(snap.adam_id.as_deref(), Some("99999999"));
        assert_eq!(snap.title, "Wrong Track");
    }

    clear_playback_mismatches();
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[cfg(target_os = "windows")]
#[test]
fn public_mismatch_queue_and_dispatch_playback_event_plist_end_to_end() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();
    let rep = get_compat_report();
    assert!(!rep.core_cmd_summary().is_empty());

    let epoch = 9001u64;
    if let Ok(mut snap) = SHARED.write() {
        snap.cmd_epoch = epoch;
        snap.active = true;
        snap.pending_play_tracks = true;
        snap.transition_from_pqi = Some(10);
        snap.adam_id = Some("11111".to_string());
        snap.title = "Expected Song".to_string();
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch,
            command_id: 5000,
            expected_adam_id: "11111".to_string(),
            expected_requested_id: "11111".to_string(),
            expected_library_item_id: None,
            expected_title: "Expected Song".to_string(),
            expected_artist: "Expected Artist".to_string(),
            sent_params_summary: "test".to_string(),
            sent_at: Instant::now(),
        });
    }

    // Stale outgoing pqi=10 must be rejected without triggering a false mismatch
    let stale_pkt = PlistValue::dict([
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::UInt(10)),
                ("line1", PlistValue::String("Outgoing Song".to_string())),
                (
                    "descriptor",
                    PlistValue::dict([(
                        "identifiers",
                        PlistValue::dict([("storeAdamID", PlistValue::Int(99999))]),
                    )]),
                ),
            ]),
        ),
        ("currentTime", PlistValue::Real(45.0)),
    ]);
    dispatch_playback_event_plist(&stale_pkt);
    assert!(take_pending_playback_mismatches().is_empty());

    // New pqi=20 settling on a genuinely wrong track -> MUST emit play_track_mismatch
    let wrong_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(20)),
            ("line1", PlistValue::String("Completely Different Song".to_string())),
            ("artist", PlistValue::String("Other Artist".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::Int(22222))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&wrong_pkt);

    let pending = take_pending_playback_mismatches();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "play_track_mismatch");
    assert_eq!(pending[0].expected_adam_id, "11111");
    assert_eq!(pending[0].actual_adam_id, "22222");
    assert_eq!(recent_playback_mismatches().len(), 1);
    assert!(take_pending_playback_mismatches().is_empty());

    clear_playback_mismatches();
    assert!(recent_playback_mismatches().is_empty());
    if let Ok(mut snap) = SHARED.write() {
        snap.pending_expectation = None;
        snap.pending_play_tracks = false;
        snap.transition_from_pqi = None;
        snap.active = false;
    }
}

#[test]
fn should_alias_cached_track_meta_enforces_edition_parity_and_numeric_strictness() {
    let studio_meta = CachedTrackMeta {
        title: "safety net (feat. Ty Dolla $ign)".to_string(),
        artist: "Ariana Grande".to_string(),
        album: "Positions".to_string(),
        duration_sec: 208.5,
        artwork_url: Some("https://is1-ssl.mzstatic.com/studio/600x600bb.jpg".to_string()),
        audio_quality: None,
    };
    let live_meta = CachedTrackMeta {
        title: "safety net (feat. Ty Dolla $ign) [live from Vevo]".to_string(),
        artist: "Ariana Grande".to_string(),
        album: "Positions (Vevo Live Performances) - EP".to_string(),
        duration_sec: 211.9,
        artwork_url: Some("https://is1-ssl.mzstatic.com/live/600x600bb.jpg".to_string()),
        audio_quality: None,
    };

    // Issue #2 regression: studio 1537476955 <-> live 1849204391 MUST NEVER alias in either direction
    assert!(!should_alias_cached_track_meta(
        "1537476955",
        "1849204391",
        &studio_meta,
        Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
        Some("Ariana Grande"),
    ));
    assert!(!should_alias_cached_track_meta(
        "1849204391",
        "1537476955",
        &live_meta,
        Some("safety net (feat. Ty Dolla $ign)"),
        Some("Ariana Grande"),
    ));
    // Even library ID -> catalog ID must reject studio <-> live mismatch
    assert!(!should_alias_cached_track_meta(
        "i.lib_studio",
        "1849204391",
        &studio_meta,
        Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
        Some("Ariana Grande"),
    ));

    // Other edition mismatches (acoustic, remix, CJK live/伴奏) blocked bidirectionally
    assert!(!should_alias_cached_track_meta(
        "1001",
        "2002",
        &CachedTrackMeta {
            title: "晴天".to_string(),
            artist: "周杰伦".to_string(),
            ..CachedTrackMeta::default()
        },
        Some("晴天 (现场)"),
        Some("周杰伦"),
    ));
    assert!(!should_alias_cached_track_meta(
        "1001",
        "2002",
        &CachedTrackMeta {
            title: "Hello (Acoustic)".to_string(),
            artist: "Adele".to_string(),
            ..CachedTrackMeta::default()
        },
        Some("Hello"),
        Some("Adele"),
    ));

    // Substring & edition qualifier drift between two distinct numeric IDs MUST NOT alias
    assert!(!should_alias_cached_track_meta(
        "1001",
        "2002",
        &CachedTrackMeta {
            title: "Love".to_string(),
            artist: "Artist A".to_string(),
            ..CachedTrackMeta::default()
        },
        Some("Love Story"),
        Some("Artist A"),
    ));
    assert!(!should_alias_cached_track_meta(
        "1001",
        "2002",
        &CachedTrackMeta {
            title: "All Too Well (10 Minute Version)".to_string(),
            artist: "Taylor Swift".to_string(),
            ..CachedTrackMeta::default()
        },
        Some("All Too Well"),
        Some("Taylor Swift"),
    ));

    // Legitimate aliases still work: exact same recording storefront remap & library -> catalog
    assert!(should_alias_cached_track_meta(
        "1537476955",
        "1553944299",
        &studio_meta,
        Some("safety net (feat. Ty Dolla $ign)"),
        Some("Ariana Grande"),
    ));
    assert!(should_alias_cached_track_meta(
        "i.lib_live",
        "1849204391",
        &live_meta,
        Some("safety net (feat. Ty Dolla $ign) [live from Vevo]"),
        Some("Ariana Grande"),
    ));
}

/// Live tests use the real login and library. Only the person who starts them can allow that: a
/// variable set here would take the sandbox away from every test running at the same time.
#[cfg(target_os = "windows")]
fn live_data_allowed() -> bool {
    let allowed = std::env::var_os("AM_LIGHT_LIVE_DATA").is_some();
    if !allowed {
        eprintln!("skipped: set AM_LIGHT_LIVE_DATA=1 to run this live test");
    }
    allowed
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Live AMPLibraryAgent IPC verification; set AM_LIGHT_LIVE_DATA=1 and run this test alone with --ignored --nocapture"]
fn live_amp_library_agent_compat_ipc_verification() {
    if !live_data_allowed() {
        return;
    }
    let _ = init_process_com_security();
    let report = inspect_and_log_command_table(true)
        .expect("inspect_and_log_command_table(true) should connect and probe live agent");
    println!(
        "[LIVE COMPAT] {} | profile={:?} source={:?} live_verified={} probe={:?} cmds={}",
        report.version_display(),
        report.profile_id,
        report.resolution_source,
        report.live_verified,
        report.live_probe_note,
        report.core_cmd_summary()
    );
    assert!(
        report.live_verified,
        "Live GetPrefs & GetPlayQueueState probes must succeed: {:?}",
        report.live_probe_note
    );
    let prefs = get_audio_prefs(true)
        .expect("get_audio_prefs(true) must succeed with resolved command table");
    println!("[LIVE PREFS] {:?}", prefs);
    let _ = disconnect_agent();
}

#[test]
fn parse_db_item_identifier_40b_and_format_library_item_id() {
    let mut buf = Vec::new();

    // Record 0: eSong (itemKind = 5), bit-63 set on dbid, leading zeros on pid, ppid/pipid = 0
    let mut rec0 = [0u8; DB_ITEM_IDENTIFIER_SIZE];
    rec0[0x00..0x08].copy_from_slice(&0x91ab_cdef_0123_4567u64.to_le_bytes());
    rec0[0x08..0x10].copy_from_slice(&0x0000_0000_00ab_cdefu64.to_le_bytes());
    rec0[0x10] = 5; // eSong
    rec0[0x14..0x18].copy_from_slice(&0x0000_0002u32.to_le_bytes());
    rec0[0x18..0x20].copy_from_slice(&0u64.to_le_bytes());
    rec0[0x20..0x28].copy_from_slice(&0u64.to_le_bytes());
    buf.extend_from_slice(&rec0);

    // Record 1: eMusicVideo (itemKind = 6) with non-zero ppid & pipid
    let mut rec1 = [0u8; DB_ITEM_IDENTIFIER_SIZE];
    rec1[0x00..0x08].copy_from_slice(&0x0011_2233_4455_6677u64.to_le_bytes());
    rec1[0x08..0x10].copy_from_slice(&0x8899_aabb_ccdd_eeffu64.to_le_bytes());
    rec1[0x10] = 6; // eMusicVideo
    rec1[0x14..0x18].copy_from_slice(&0x0000_0001u32.to_le_bytes());
    rec1[0x18..0x20].copy_from_slice(&0x1234u64.to_le_bytes());
    rec1[0x20..0x28].copy_from_slice(&0x56u64.to_le_bytes());
    buf.extend_from_slice(&rec1);

    // Trailing partial bytes (must be safely ignored)
    buf.extend_from_slice(&[0xFF; 13]);

    let parsed = parse_db_item_identifiers_buffer(&buf, 5);
    assert_eq!(parsed.len(), 2);

    assert_eq!(parsed[0].dbid, 0x91ab_cdef_0123_4567);
    assert_eq!(parsed[0].pid, 0x0000_0000_00ab_cdef);
    assert_eq!(parsed[0].item_kind, 5);
    assert_eq!(parsed[0].sub_kind, 2);
    assert_eq!(parsed[0].ppid, 0);
    assert_eq!(parsed[0].pipid, 0);
    assert_eq!(
        parsed[0].to_library_item_id().as_deref(),
        Some("DBID:0x91abcdef01234567-PID:0x0000000000abcdef-PPID:0x0-PIPID:0x0-IKIND:eSong")
    );

    assert_eq!(parsed[1].item_kind, 6);
    assert_eq!(parsed[1].sub_kind, 1);
    assert_eq!(
        parsed[1].to_library_item_id().as_deref(),
        Some("DBID:0x0011223344556677-PID:0x8899aabbccddeeff-PPID:0x1234-PIPID:0x56-IKIND:eMusicVideo")
    );

    // Invalid dbid=0 / pid=0 / unknown itemKind must return None
    assert_eq!(format_library_item_id(0, 1, 0, 0, 5), None);
    assert_eq!(format_library_item_id(1, 0, 0, 0, 5), None);
    assert_eq!(format_library_item_id(1, 2, 0, 0, 99), None);

    // Persistent DBID extraction (UInt, positive Int, bit-63 signed Int, zero -> None)
    let plist_uint = PlistValue::dict([(
        "responseDict",
        PlistValue::dict([("persistent-id", PlistValue::UInt(0x1234_5678_9abc_def0))]),
    )]);
    assert_eq!(
        extract_library_dbid_from_plist(&plist_uint),
        Some(0x1234_5678_9abc_def0)
    );
    let plist_pos_int = PlistValue::dict([(
        "responseDict",
        PlistValue::dict([("persistent-id", PlistValue::Int(0x0012_3456_789a_bcde))]),
    )]);
    assert_eq!(
        extract_library_dbid_from_plist(&plist_pos_int),
        Some(0x0012_3456_789a_bcde)
    );
    let high_bit_u64: u64 = 0x8000_1234_5678_9abc;
    let plist_neg_int = PlistValue::dict([(
        "responseDict",
        PlistValue::dict([("persistent-id", PlistValue::Int(high_bit_u64 as i64))]),
    )]);
    assert_eq!(
        extract_library_dbid_from_plist(&plist_neg_int),
        Some(high_bit_u64)
    );
    let plist_zero = PlistValue::dict([(
        "responseDict",
        PlistValue::dict([("persistent-id", PlistValue::Int(0))]),
    )]);
    assert_eq!(extract_library_dbid_from_plist(&plist_zero), None);

    // Request plist schema matches verified eFindLibraryItems (0x6d) wire format
    let req = build_find_library_items_request_plist(
        0x1122_3344_5566_7788,
        7,
        3,
        "i.JL1aExKS86bMzEe",
        Some("song"),
    );
    assert_eq!(req.get("dbid").and_then(PlistValue::as_u64), Some(0x1122_3344_5566_7788));
    assert_eq!(req.get("fid").and_then(PlistValue::as_u64), Some(7));
    assert_eq!(req.get("seqid").and_then(PlistValue::as_u64), Some(3));
    assert_eq!(req.get("media-domains").and_then(PlistValue::as_u64), Some(1));
    assert_eq!(req.get("fetch-kind").and_then(PlistValue::as_u64), Some(0x6d));
    assert_eq!(req.get("fetch-options").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(req.get("fetch-props-setting").and_then(PlistValue::as_u64), Some(1));
    assert_eq!(req.get("range-start").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(req.get("range-count").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(req.get("scoped-playlist-pid").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(req.get("filter-string").and_then(PlistValue::as_str), Some(""));
    let descs = req
        .get("[scoped-descriptors]")
        .and_then(PlistValue::as_array)
        .expect("[scoped-descriptors] must be an array");
    assert_eq!(descs.len(), 1);
    assert_eq!(descs[0].get("kind").and_then(PlistValue::as_str), Some("song"));
    assert_eq!(
        descs[0]
            .get("identifiers")
            .and_then(|i| i.get("cloudUniversalLibraryID"))
            .and_then(PlistValue::as_str),
        Some("i.JL1aExKS86bMzEe")
    );

    let mv_desc = build_library_item_descriptor(
        "DBID:0x0011223344556677-PID:0x8899aabbccddeeff-PPID:0x0-PIPID:0x0-IKIND:eMusicVideo",
        Some("song"),
    );
    assert_eq!(mv_desc.get("kind").and_then(PlistValue::as_str), Some("musicVideo"));

    // Verify `build_library_playback_params` matches disassembled `AMP.Services.dll` &
    // `AMPLibraryAgent.exe::StartLibraryPlayback`: `action`, `items`, `shuffle`, `queueAfterID`
    // MUST all live INSIDE `"libraryParams"` (NOT at top level!).
    let play_params = build_library_playback_params(vec![mv_desc.clone()], "play");
    assert!(
        play_params.get("action").is_none(),
        "action must NOT be at top level for libraryParams"
    );
    let lp_play = play_params
        .get("libraryParams")
        .expect("libraryParams dict must exist");
    assert_eq!(lp_play.get("action").and_then(PlistValue::as_str), Some("play"));
    assert_eq!(lp_play.get("shuffle").and_then(PlistValue::as_str), Some("off"));
    assert_eq!(lp_play.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(
        lp_play.get("items").and_then(PlistValue::as_array).map(|a| a.len()),
        Some(1)
    );

    let song_desc = build_library_item_descriptor(
        "DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong",
        Some("song"),
    );
    let q_params =
        build_library_playback_params(vec![song_desc.clone(), mv_desc.clone()], "queueLater");
    assert!(q_params.get("action").is_none());
    let lp_q = q_params
        .get("libraryParams")
        .expect("libraryParams dict must exist");
    assert_eq!(
        lp_q.get("action").and_then(PlistValue::as_str),
        Some("queueLater")
    );
    assert_eq!(lp_q.get("shuffle").and_then(PlistValue::as_str), Some("off"));
    assert_eq!(lp_q.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
    assert_eq!(
        lp_q.get("items").and_then(PlistValue::as_array).map(|a| a.len()),
        Some(2)
    );

    // Inline `resultsArray` (`useSMB: false`) with signed 64-bit bit-63 PID preserves exact hex bits
    let inline_results = vec![PlistValue::dict([
        ("itemKind", PlistValue::Int(5)),
        ("pid", PlistValue::Int(-7_627_562_829_017_402_487i64)),
        ("runtimeID", PlistValue::Int(6759)),
    ])];
    let inline_parsed =
        parse_fetch_results_array_identifiers(&inline_results, 0x1c5b_ff6f_d121_747b);
    assert_eq!(inline_parsed.len(), 1);
    assert_eq!(
        inline_parsed[0].to_library_item_id().as_deref(),
        Some("DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong")
    );

    // Shared-memory bounds validation rejects zero, undersized, overflowing, and > isize::MAX buffers
    assert!(validate_db_item_identifiers_shm_bounds(0, 40).is_err());
    assert!(validate_db_item_identifiers_shm_bounds(1, 0).is_err());
    assert!(validate_db_item_identifiers_shm_bounds(2, 79).is_err());
    assert!(validate_db_item_identifiers_shm_bounds(usize::MAX, 40).is_err());
    assert!(validate_db_item_identifiers_shm_bounds(1, (isize::MAX as usize) + 1).is_err());
    assert_eq!(validate_db_item_identifiers_shm_bounds(2, 80), Ok(80));
    assert_eq!(validate_db_item_identifiers_shm_bounds(2, 128), Ok(80));
}

#[test]
fn mixed_queue_run_planner_splits_catalog_and_library_runs_cleanly() {
    let t_cat1 = sample_track("1001", Some("1001"), "Cat 1", "A");
    let t_cat2 = sample_track("1002", Some("1002"), "Cat 2", "A");
    let t_cat3 = sample_track("2001", Some("2001"), "Cat 3", "B");
    let t_cat4 = sample_track("2002", Some("2002"), "Cat 4", "B");
    let t_lib1 = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "Artist");
    let t_lib2 = sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "Billie");
    let t_lib3 = sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", "Upload");

    // 1. Pure catalog fast path -> single Store segment starting at selected track (selected_index == 0)
    let pure_cat = vec![t_cat1.clone(), t_cat2.clone(), t_cat3.clone()];
    let plan_fast = plan_window_playback(&pure_cat, 1, RepeatMode::Off).expect("plan");
    assert!(!plan_fast.started_via_library_params);
    assert_eq!(plan_fast.loaded_prefix_offset, 1);
    assert_eq!(plan_fast.loaded_initial_end_offset, 2);
    assert!(plan_fast.queue_later.is_empty());
    assert_eq!(
        plan_fast.initial,
        PlannedPlaybackSegment::Store {
            tracks: vec![t_cat2.clone(), t_cat3.clone()],
            selected_index: 0,
        }
    );

    // 2. Mixed queue with chosen = i.* -> strict single-item Library play + contiguous queueLater runs
    let mixed = vec![
        t_cat1.clone(),
        t_cat2.clone(),
        t_lib1.clone(),
        t_lib2.clone(),
        t_cat3.clone(),
        t_cat4.clone(),
        t_lib3.clone(),
    ];
    let plan_lib = plan_window_playback(&mixed, 2, RepeatMode::Off).expect("plan_lib");
    assert!(plan_lib.started_via_library_params);
    assert_eq!(plan_lib.loaded_prefix_offset, 2);
    assert_eq!(plan_lib.loaded_initial_end_offset, 2);
    assert_eq!(
        plan_lib.initial,
        PlannedPlaybackSegment::Library {
            tracks: vec![t_lib1.clone()],
        }
    );
    assert_eq!(
        plan_lib.queue_later,
        vec![
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib2.clone()],
            },
            PlannedPlaybackSegment::Store {
                tracks: vec![t_cat3.clone(), t_cat4.clone()],
                selected_index: 0,
            },
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib3.clone()],
            },
        ]
    );

    // 3. Mixed queue with chosen = numeric catalog inside a middle run -> starts at selected track (selected_index == 0)
    let mixed_mid = vec![
        t_lib1.clone(),
        t_cat1.clone(),
        t_cat2.clone(),
        t_lib2.clone(),
        t_cat3.clone(),
    ];
    let plan_mid = plan_window_playback(&mixed_mid, 2, RepeatMode::Off).expect("plan_mid");
    assert!(!plan_mid.started_via_library_params);
    assert_eq!(plan_mid.loaded_prefix_offset, 2);
    assert_eq!(plan_mid.loaded_initial_end_offset, 2);
    assert_eq!(
        plan_mid.initial,
        PlannedPlaybackSegment::Store {
            tracks: vec![t_cat2.clone()],
            selected_index: 0,
        }
    );
    assert_eq!(
        plan_mid.queue_later,
        vec![
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib2.clone()],
            },
            PlannedPlaybackSegment::Store {
                tracks: vec![t_cat3.clone()],
                selected_index: 0,
            },
        ]
    );

    // 4. Queue position lookup resolves uploaded tracks via cloud_lib_cache even with libraryItemID only,
    //    and live descriptor `libraryItemID` takes precedence over a stale `req_id` from the previous track!
    let mut cache = HashMap::new();
    cache.insert(
        "i.WmYR0bvC6expdBq".to_string(),
        "DBID:0x0000000000000001-PID:0x0000000000000011-PPID:0x0-PIPID:0x0-IKIND:eSong"
            .to_string(),
    );
    cache.insert(
        "i.JL1aExKS86bMzEe".to_string(),
        "DBID:0x0000000000000001-PID:0x0000000000000099-PPID:0x0-PIPID:0x0-IKIND:eSong"
            .to_string(),
    );
    assert_eq!(
        find_track_pos_in_queue(
            &mixed,
            None,
            None,
            Some("i.WmYR0bvC6expdBq"), // stale previous track requested_track_id
            Some("DBID:0x0000000000000001-PID:0x0000000000000099-PPID:0x0-PIPID:0x0-IKIND:eSong"),
            &cache,
        ),
        Some(6)
    );
}

#[test]
fn descriptor_identity_and_localized_cloud_title_no_false_mismatch() {
    // 1. Extract storeAdamID, cloudUniversalLibraryID, storeCloudID, and libraryItemID
    let localized_desc = PlistValue::dict([(
        "identifiers",
        PlistValue::dict([
            ("storeAdamID", PlistValue::String("6807271454".to_string())),
            (
                "cloudUniversalLibraryID",
                PlistValue::String("i.WmYR0bvC6expdBq".to_string()),
            ),
            (
                "libraryItemID",
                PlistValue::String(
                    "DBID:0x1111222233334444-PID:0x000000000000abcd-PPID:0x0-PIPID:0x0-IKIND:eSong"
                        .to_string(),
                ),
            ),
        ]),
    )]);
    let ids_loc = extract_track_identities_from_desc(Some(&localized_desc));
    assert_eq!(ids_loc.primary_id.as_deref(), Some("6807271454"));
    assert_eq!(
        ids_loc.cloud_universal_id.as_deref(),
        Some("i.WmYR0bvC6expdBq")
    );
    assert_eq!(
        ids_loc.library_item_id.as_deref(),
        Some("DBID:0x1111222233334444-PID:0x000000000000abcd-PPID:0x0-PIPID:0x0-IKIND:eSong")
    );

    let pure_upload_desc = PlistValue::dict([(
        "identifiers",
        PlistValue::dict([(
            "libraryItemID",
            PlistValue::String(
                "DBID:0x1111222233334444-PID:0x0000000000009999-PPID:0x0-PIPID:0x0-IKIND:eSong"
                    .to_string(),
            ),
        )]),
    )]);
    let ids_up = extract_track_identities_from_desc(Some(&pure_upload_desc));
    assert_eq!(
        ids_up.primary_id.as_deref(),
        Some("DBID:0x1111222233334444-PID:0x0000000000009999-PPID:0x0-PIPID:0x0-IKIND:eSong")
    );
    assert_eq!(ids_up.cloud_universal_id, None);
    assert_eq!(ids_up.library_item_id, ids_up.primary_id);

    // 2. Regression for 12:52:47 false mismatch: `人是猫` (i.WmYR0bvC6expdBq) -> `Humans Are Cats` (6807271454)
    //    with matching cloudUniversalLibraryID => 0 mismatch AND authoritative metadata aliasing!
    let mut snap_loc = SharedSnapshot::default();
    arm_play_expectation(
        &mut snap_loc,
        101,
        "i.WmYR0bvC6expdBq",
        "i.WmYR0bvC6expdBq",
        "人是猫",
        "Artist",
    );
    assert!(snap_loc
        .evaluate_settled_play_track_with_identities(
            ids_loc.primary_id.as_deref(),
            ids_loc.cloud_universal_id.as_deref(),
            ids_loc.library_item_id.as_deref(),
            Some("Humans Are Cats"),
            Some("Artist"),
            Some(11416),
            "playback_event",
        )
        .is_none());
    assert!(snap_loc.pending_expectation.is_none());

    let cn_meta = CachedTrackMeta {
        title: "人是猫".to_string(),
        artist: "Artist".to_string(),
        artwork_url: Some("https://example.com/cat.jpg".to_string()),
        ..CachedTrackMeta::default()
    };
    assert!(should_alias_cached_track_meta_with_identities(
        "i.WmYR0bvC6expdBq",
        "6807271454",
        &cn_meta,
        Some("Humans Are Cats"),
        Some("Artist"),
        Some("i.WmYR0bvC6expdBq"),
        ids_loc.library_item_id.as_deref(),
        Some("i.WmYR0bvC6expdBq"),
        None,
    ));

    // 3. Pure uploaded track played via libraryParams (`expected_library_item_id` matches `libraryItemID`)
    //    => 0 mismatch & authoritative aliasing even without storeAdamID or cloudUniversalLibraryID!
    let mut snap_up = SharedSnapshot::default();
    snap_up.cmd_epoch = 102;
    snap_up.active = true;
    snap_up.status = "Playing".to_string();
    snap_up.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
        cmd_epoch: 102,
        command_id: 5000,
        expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_library_item_id: ids_up.library_item_id.clone(),
        expected_title: "不是总有人陪你到终点".to_string(),
        expected_artist: "Upload Artist".to_string(),
        sent_params_summary: "mode=library".to_string(),
        sent_at: Instant::now(),
    });
    assert!(snap_up
        .evaluate_settled_play_track_with_identities(
            ids_up.primary_id.as_deref(),
            ids_up.cloud_universal_id.as_deref(),
            ids_up.library_item_id.as_deref(),
            Some("不是总有人陪你到终点"),
            Some("Upload Artist"),
            Some(11420),
            "playback_event",
        )
        .is_none());
    assert!(snap_up.pending_expectation.is_none());

    // 4. Genuine mismatch STILL detected (e.g. uploaded track erroneously falls back to `500 MILES` 1715979014)
    let mut snap_bad = SharedSnapshot::default();
    snap_bad.cmd_epoch = 103;
    snap_bad.active = true;
    snap_bad.status = "Playing".to_string();
    snap_bad.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
        cmd_epoch: 103,
        command_id: 5000,
        expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_library_item_id: ids_up.library_item_id.clone(),
        expected_title: "不是总有人陪你到终点".to_string(),
        expected_artist: "Upload Artist".to_string(),
        sent_params_summary: "mode=library".to_string(),
        sent_at: Instant::now(),
    });
    let mismatch = snap_bad
        .evaluate_settled_play_track_with_identities(
            Some("1715979014"),
            None,
            Some("DBID:0x1111222233334444-PID:0x0000000000000001-PPID:0x0-PIPID:0x0-IKIND:eSong"),
            Some("500 MILES"),
            Some("Other Artist"),
            Some(11421),
            "playback_event",
        )
        .expect("Real track mismatch must still be detected");
    assert_eq!(mismatch.event.kind, "play_track_mismatch");
    assert_eq!(mismatch.event.actual_adam_id, "1715979014");
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Live read-only AMPLibraryAgent eFindLibraryItems IPC verification; set AM_LIGHT_LIVE_DATA=1 and run this test alone with --ignored --nocapture"]
fn live_resolve_uploaded_cloud_library_item_id() {
    if !live_data_allowed() {
        return;
    }
    let _ = init_process_com_security();
    let targets: [(&str, Option<&str>); 3] = [
        ("i.JL1aExKS86bMzEe", Some("song")),
        ("i.4YBN6lNTxl2kX64", Some("song")),
        ("i.WmYR0bvC6expdBq", Some("song")),
    ];
    let (dbid_opt, resolved) = win::live_resolve_cloud_library_items_readonly(&targets)
        .expect("live_resolve_cloud_library_items_readonly must connect to AMPLibraryAgent");
    println!(
        "[LIVE CLOUD RESOLVE] library_dbid={:?}",
        dbid_opt.map(|d| format!("0x{d:016x}"))
    );
    assert!(
        dbid_opt.is_some(),
        "AgentSession::connect() must capture non-zero library_dbid from AMPLibraryAgent"
    );
    for (cid, _) in &targets {
        let val = resolved.get(*cid);
        println!("[LIVE CLOUD RESOLVE] {cid} -> {val:?}");
        if let Some(lib_id) = val {
            assert!(
                lib_id.starts_with("DBID:0x")
                    && lib_id.contains("-PID:0x")
                    && lib_id.contains("-PPID:0x")
                    && lib_id.contains("-PIPID:0x")
                    && lib_id.contains("-IKIND:e"),
                "Malformed libraryItemID: {lib_id}"
            );
        }
    }
    assert!(
        !resolved.is_empty(),
        "Expected at least one uploaded cloudUniversalLibraryID to resolve on this machine"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn transient_connecting_placeholder_with_dbid1_produces_zero_mismatch_and_zero_corruption() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();

    // Exact reproduction of 17:26:14 amlight.log regression:
    // expected=(title='Aoi' id='604748207')
    // actual=(title='正在连接…' id='DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong' pqi=Some(11608))
    let dummy_dbid1 =
        "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong";
    let epoch = 9201u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = true;
        snap.pqi_id = Some(11607);
        snap.transition_from_pqi = Some(11607);
        snap.adam_id = Some("604748207".to_string());
        snap.requested_track_id = Some("604748207".to_string());
        snap.requested_library_item_id = None;
        snap.title = "Aoi".to_string();
        snap.artist = "サカナクション".to_string();
        snap.artwork_url = Some("https://example.com/aoi.jpg".to_string());
        snap.duration_sec = 255.0;
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch,
            command_id: 5000,
            expected_adam_id: "604748207".to_string(),
            expected_requested_id: "604748207".to_string(),
            expected_library_item_id: None,
            expected_title: "Aoi".to_string(),
            expected_artist: "サカナクション".to_string(),
            sent_params_summary: "mode=store, title='Aoi'".to_string(),
            sent_at: Instant::now(),
        });
    }

    let connecting_with_dbid1 = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11608)),
            ("line1", PlistValue::String("正在连接…".to_string())),
            (
                "descriptor",
                PlistValue::dict([
                    ("kind", PlistValue::String("song".to_string())),
                    (
                        "identifiers",
                        PlistValue::dict([(
                            "libraryItemID",
                            PlistValue::String(dummy_dbid1.to_string()),
                        )]),
                    ),
                ]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&connecting_with_dbid1);

    assert!(
        take_pending_playback_mismatches().is_empty(),
        "正在连接… + DBID:0x0000000000000001 must NOT trigger play_track_mismatch"
    );
    {
        let snap = SHARED.read().unwrap();
        assert!(
            snap.pending_expectation.is_some(),
            "pending_expectation must remain armed past connecting DBID=1 packet"
        );
        assert_eq!(snap.title, "Aoi", "snap.title must NOT be overwritten by 正在连接…");
        assert_eq!(
            snap.adam_id.as_deref(),
            Some("604748207"),
            "snap.adam_id must NOT be overwritten by dummy DBID=1"
        );
        assert_eq!(
            snap.artwork_url.as_deref(),
            Some("https://example.com/aoi.jpg"),
            "snap.artwork_url must NOT be wiped by dummy DBID=1"
        );
        assert!(
            snap.current_descriptor.is_none(),
            "snap.current_descriptor must NOT be overwritten by dummy DBID=1"
        );
        assert_eq!(snap.pqi_id, Some(11608));
    }

    // Second connecting callback on same pqiID (including unknown-locale title + dummy DBID=1)
    // must STILL defer and preserve Aoi metadata!
    let unknown_locale_dbid1 = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11608)),
            ("line1", PlistValue::String("Łączenie…".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "libraryItemID",
                        PlistValue::String(dummy_dbid1.to_string()),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&unknown_locale_dbid1);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert!(snap.pending_expectation.is_some());
        assert_eq!(snap.title, "Aoi");
        assert_eq!(snap.adam_id.as_deref(), Some("604748207"));
    }

    // Real settled Aoi packet arrives with storeAdamID=604748207 -> clears cleanly, 0 mismatch!
    let settled_aoi = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11608)),
            ("line1", PlistValue::String("Aoi".to_string())),
            ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([
                        ("storeAdamID", PlistValue::String("604748207".to_string())),
                        ("libraryItemID", PlistValue::String(dummy_dbid1.to_string())),
                    ]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&settled_aoi);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert!(snap.pending_expectation.is_none());
        assert_eq!(snap.title, "Aoi");
        assert_eq!(snap.adam_id.as_deref(), Some("604748207"));
        assert!(snap.current_descriptor.is_some());
    }

    // Also confirm `pqi_switched` placeholder with DBID=1 preserves `requested_library_item_id`
    let real_lib_id =
        "DBID:0x1c5bff6fd121747b-PID:0x962574050271b389-PPID:0x0-PIPID:0x0-IKIND:eSong";
    let mut snap_lib = SharedSnapshot::default();
    snap_lib.cmd_epoch = 9202;
    snap_lib.requested_library_item_id = Some(real_lib_id.to_string());
    snap_lib.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
        cmd_epoch: 9202,
        command_id: 5000,
        expected_adam_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_requested_id: "i.JL1aExKS86bMzEe".to_string(),
        expected_library_item_id: Some(real_lib_id.to_string()),
        expected_title: "不是总有人陪你到终点".to_string(),
        expected_artist: "Upload Artist".to_string(),
        sent_params_summary: "mode=library".to_string(),
        sent_at: Instant::now(),
    });
    assert!(snap_lib.is_unsettled_placeholder_metadata(
        Some(dummy_dbid1),
        Some("正在连接…"),
        None,
    ));
    assert!(snap_lib
        .evaluate_settled_play_track_with_identities(
            Some(dummy_dbid1),
            None,
            Some(dummy_dbid1),
            Some("正在连接…"),
            None,
            Some(11609),
            "playback_event",
        )
        .is_none());
    assert!(snap_lib.pending_expectation.is_some());
    // Genuine wrong real catalog track STILL triggers mismatch even when descriptor also carries DBID=1
    let bad = snap_lib
        .evaluate_settled_play_track_with_identities(
            Some("604748207"),
            None,
            Some(dummy_dbid1),
            Some("Aoi"),
            Some("サカナクション"),
            Some(11609),
            "sync_queue_state",
        )
        .expect("Real wrong catalog track must still emit mismatch");
    assert_eq!(bad.event.kind, "play_track_mismatch");
    assert_eq!(bad.event.actual_adam_id, "604748207");

    clear_playback_mismatches();
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[cfg(target_os = "windows")]
#[test]
fn deferred_pending_queue_later_waits_for_settled_primary_and_cancels_stale_epoch() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();

    let t_lib1 = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依");
    let t_lib2 = sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "小心鱼");
    let t_cat = sample_track("604748207", Some("604748207"), "Aoi", "サカナクション");

    let now = Instant::now();
    // 1. `storeParams` start preserves FIFO order with `"queueLater"`
    let p_store = PendingQueueLater::new(
        701,
        vec![
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib1.clone()],
            },
            PlannedPlaybackSegment::Store {
                tracks: vec![t_cat.clone()],
                selected_index: 0,
            },
        ],
        false,
        now,
    )
    .expect("store pending queue");
    assert_eq!(p_store.queue_action, "queueLater");
    assert!(matches!(
        p_store.runs.front(),
        Some(PlannedPlaybackSegment::Library { .. })
    ));

    // 2. `libraryParams` start reverses runs with `"queueNext"` so prepends keep exact order
    let mut p_lib = PendingQueueLater::new(
        702,
        vec![
            PlannedPlaybackSegment::Library {
                tracks: vec![t_lib2.clone()],
            },
            PlannedPlaybackSegment::Store {
                tracks: vec![t_cat.clone()],
                selected_index: 0,
            },
        ],
        true,
        now,
    )
    .expect("library pending queue");
    assert_eq!(p_lib.queue_action, "queueNext");
    assert!(matches!(
        p_lib.runs.front(),
        Some(PlannedPlaybackSegment::Store { .. })
    ));

    // 3. Drive real `dispatch_playback_event_plist`: must WAIT across outgoing pqi AND
    //    `"正在连接…"` + `DBID:0x1` placeholder, and ONLY emit DispatchNext after settled `Aoi`!
    let epoch = 701u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch;
        snap.resolved_epoch = epoch;
        snap.settled_play_epoch = 0;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = true;
        snap.pqi_id = Some(11195);
        snap.transition_from_pqi = Some(11195);
        snap.adam_id = Some("604748207".to_string());
        snap.requested_track_id = Some("604748207".to_string());
        snap.title = "Aoi".to_string();
        snap.track_started_at = Some(now);
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch,
            command_id: 5000,
            expected_adam_id: "604748207".to_string(),
            expected_requested_id: "604748207".to_string(),
            expected_library_item_id: None,
            expected_title: "Aoi".to_string(),
            expected_artist: "サカナクション".to_string(),
            sent_params_summary: "mode=store".to_string(),
            sent_at: now,
        });
    }
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(
            p_store.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::Wait,
            "Must wait while pending_play_tracks is still true"
        );
    }

    // Stale outgoing callback for `人是猫` (pqi=11195) must be ignored & keep waiting!
    let stale_outgoing = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11195)),
            ("line1", PlistValue::String("人是猫".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "cloudUniversalLibraryID",
                        PlistValue::String("i.WmYR0bvC6expdBq".to_string()),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&stale_outgoing);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.settled_play_epoch, 0);
        assert_eq!(
            p_store.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::Wait
        );
    }

    // Intermediate `"正在连接…"` + `DBID=1` on fresh pqi=11200 must STILL keep waiting!
    let placeholder_evt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11200)),
            ("line1", PlistValue::String("正在连接…".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "libraryItemID",
                        PlistValue::String(
                            "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong"
                                .to_string(),
                        ),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&placeholder_evt);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.pqi_id, Some(11200));
        assert_eq!(snap.settled_play_epoch, 0);
        assert_eq!(
            p_store.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::Wait,
            "Must NOT flush queueLater while primary track is still 正在连接…"
        );
    }

    // Settled `Aoi` arrives on pqi=11200 -> settled_play_epoch advances & DispatchNext fires!
    let settled_evt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(11200)),
            ("line1", PlistValue::String("Aoi".to_string())),
            ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::String("604748207".to_string()))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&settled_evt);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.settled_play_epoch, epoch);
        assert_eq!(
            p_store.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::DispatchNext,
            "Must flush queueLater once primary track has truly settled"
        );
    }

    // 4. Rapid re-click bumps cmd_epoch -> old epoch is IMMEDIATELY discarded!
    {
        let mut snap = SHARED.write().unwrap();
        snap.cmd_epoch = epoch + 1;
        assert_eq!(
            p_store.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::Discard,
            "Stale cmd_epoch must be discarded immediately after rapid re-click"
        );

        // Stopped / inactive snapshot -> discarded!
        snap.cmd_epoch = 702;
        snap.resolved_epoch = 702;
        snap.settled_play_epoch = 702;
        snap.status = "Stopped".to_string();
        assert_eq!(
            p_lib.evaluate(&snap, Some(0), now),
            PendingQueueLaterAction::Discard
        );

        // Multi-segment async store wait: waits until up_next grows or step timeout elapses
        snap.status = "Playing".to_string();
        snap.active = true;
        p_lib.awaiting_store_run_since = Some((now, 2));
        assert_eq!(
            p_lib.evaluate(&snap, Some(2), now + Duration::from_millis(100)),
            PendingQueueLaterAction::Wait
        );
        assert_eq!(
            p_lib.evaluate(&snap, Some(3), now + Duration::from_millis(100)),
            PendingQueueLaterAction::DispatchNext
        );
        assert_eq!(
            p_lib.evaluate(
                &snap,
                Some(2),
                now + PENDING_QUEUE_LATER_STORE_STEP_WAIT + Duration::from_millis(10)
            ),
            PendingQueueLaterAction::DispatchNext
        );

        // Expired armed_at -> discarded!
        p_lib.awaiting_store_run_since = None;
        assert_eq!(
            p_lib.evaluate(
                &snap,
                Some(0),
                now + PENDING_QUEUE_LATER_MAX_AGE + Duration::from_millis(1)
            ),
            PendingQueueLaterAction::Discard
        );
    }

    clear_playback_mismatches();
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Live SILENT AMPLibraryAgent libraryParams playback verification; set AM_LIGHT_LIVE_DATA=1 and run this test alone with --ignored --nocapture"]
fn live_play_uploaded_cloud_library_track_verify() {
    if !live_data_allowed() {
        return;
    }
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = init_process_com_security();

    let tracks = vec![
        sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", ""),
        sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", ""),
        sample_track("i.WmYR0bvC6expdBq", None, "人是猫", ""),
        sample_track("604748207", Some("604748207"), "Aoi", "サカナクション"),
    ];

    let steps = win::live_play_uploaded_cloud_library_verify(
        &tracks,
        &[(0, "不是总有人陪你到终点"), (1, "my strange addiction")],
    )
    .expect("live_play_uploaded_cloud_library_verify must connect and run cleanly");

    assert_eq!(steps.len(), 2);

    // Step 1: Start on `i.JL1aExKS86bMzEe` (`不是总有人陪你到终点`), queue remaining tracks
    let step0 = &steps[0];
    println!(
        "[LIVE LIBRARY PLAY STEP 0] req={} resolved={:?} play_err={} queue_later_errs={:?}",
        step0.requested_id,
        step0.resolved_library_item_id,
        step0.play_err,
        step0.queue_later_errs
    );
    println!("[LIVE LIBRARY PLAY STEP 0] current={:?}", step0.current);
    println!("[LIVE LIBRARY PLAY STEP 0] up_next={:?}", step0.up_next);

    assert_eq!(step0.play_err, 0, "StartOrQueuePlayback(play) must return err=0");
    assert!(
        !step0.queue_later_errs.is_empty(),
        "Expected queueLater calls for remaining tracks"
    );
    for &(mode, len, err) in &step0.queue_later_errs {
        assert_eq!(
            err, 0,
            "queueLater ({mode}, len={len}) returned err={err} (expected 0!)"
        );
    }
    let cur0 = step0
        .current
        .as_ref()
        .expect("GetPlayQueueState must return a current item for step 0");
    let step0_matched = cur0.line1.contains("不是总有人陪你到终点")
        || step0
            .resolved_library_item_id
            .as_deref()
            .is_some_and(|el| cur0.library_item_id.as_deref() == Some(el))
        || cur0.cloud_id.as_deref() == Some("i.JL1aExKS86bMzEe");
    assert!(
        step0_matched,
        "current item must actually be 不是总有人陪你到终点 (got {:?})",
        cur0
    );
    assert!(
        !cur0.line1.eq_ignore_ascii_case("Aoi")
            && !cur0.line1.eq_ignore_ascii_case("500 MILES"),
        "current item must NOT remain stuck on previous track (got {:?})",
        cur0
    );
    assert!(
        !step0.up_next.is_empty(),
        "upNext must contain remaining queued tracks after queueLater"
    );
    let up_next_has_addiction = step0.up_next.iter().any(|u| {
        u.line1.to_lowercase().contains("my strange addiction")
            || u.cloud_id.as_deref() == Some("i.4YBN6lNTxl2kX64")
    });
    assert!(
        up_next_has_addiction,
        "upNext should contain my strange addiction (got {:?})",
        step0.up_next
    );

    // Step 2: Switch directly to `i.4YBN6lNTxl2kX64` (`my strange addiction`)
    let step1 = &steps[1];
    println!(
        "[LIVE LIBRARY PLAY STEP 1] req={} resolved={:?} play_err={} queue_later_errs={:?}",
        step1.requested_id,
        step1.resolved_library_item_id,
        step1.play_err,
        step1.queue_later_errs
    );
    println!("[LIVE LIBRARY PLAY STEP 1] current={:?}", step1.current);
    println!("[LIVE LIBRARY PLAY STEP 1] up_next={:?}", step1.up_next);

    assert_eq!(
        step1.play_err, 0,
        "StartOrQueuePlayback(play) for step 1 must return err=0"
    );
    for &(mode, len, err) in &step1.queue_later_errs {
        assert_eq!(
            err, 0,
            "step 1 queueLater ({mode}, len={len}) returned err={err}"
        );
    }
    let cur1 = step1
        .current
        .as_ref()
        .expect("GetPlayQueueState must return a current item for step 1");
    let step1_matched = cur1.line1.to_lowercase().contains("my strange addiction")
        || step1
            .resolved_library_item_id
            .as_deref()
            .is_some_and(|el| cur1.library_item_id.as_deref() == Some(el))
        || cur1.cloud_id.as_deref() == Some("i.4YBN6lNTxl2kX64");
    assert!(
        step1_matched,
        "current item must switch to my strange addiction (got {:?})",
        cur1
    );
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Live SILENT bidirectional mixed-playlist switching E2E verification; set AM_LIGHT_LIVE_DATA=1 and run this test alone with --ignored --nocapture"]
fn live_mixed_playlist_bidirectional_switch_verify() {
    if !live_data_allowed() {
        return;
    }
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = init_process_com_security();
    clear_playback_mismatches();

    struct SilentWorkerGuard {
        prev_vol: f64,
    }
    impl Drop for SilentWorkerGuard {
        fn drop(&mut self) {
            let _ = control("stop", None);
            let _ = control("volume", Some(self.prev_vol.clamp(0.0, 1.0)));
            let _ = disconnect_agent();
            set_saved_volume(self.prev_vol);
        }
    }

    let prev_vol = get_saved_volume();
    // Mute BEFORE connect so AMPLibraryAgent starts completely silent.
    set_saved_volume(0.0);
    let _silent = SilentWorkerGuard { prev_vol };

    let status0 = ensure_agent_connected().expect("ensure_agent_connected must succeed");
    let _ = control("volume", Some(0.0)).expect("SetVolume(0.0) must succeed");
    println!(
        "[LIVE MIXED SWITCH] Connected pid={:?} client_id={} vol={:.2}",
        status0.agent_pid, status0.client_id, status0.volume
    );

    let playlist = vec![
        sample_track("1715979014", Some("1715979014"), "500 MILES", "The Journeymen"),
        sample_track("1731472752", Some("1731472752"), "The Finals", "Embroidery"),
        sample_track("1795905600", Some("1795905600"), "怪獣", "サカナクション"),
        sample_track("1542182776", Some("1542182776"), "夜に駆ける", "YOASOBI"),
        sample_track("1857545617", Some("1857545617"), "起风了", "买辣椒也用券"),
        sample_track("604748207", Some("604748207"), "Aoi", "サカナクション"),
        sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依"),
        sample_track("i.4YBN6lNTxl2kX64", None, "my strange addiction", "小心鱼"),
        sample_track("i.JL1aExKS86bMzEe", None, "不是总有人陪你到终点", "小心鱼"),
    ];

    let item_matches = |item: &win::LiveQueueItemSnapshot,
                        expected_id: &str,
                        expected_title: &str|
     -> bool {
        if is_transient_playback_placeholder_title(&item.line1) {
            return false;
        }
        if item.primary_id.as_deref() == Some(expected_id)
            || item.cloud_id.as_deref() == Some(expected_id)
        {
            return true;
        }
        let l1 = item.line1.to_lowercase();
        let et = expected_title.to_lowercase();
        !et.is_empty() && l1.contains(&et)
    };

    let wait_settled = |expected_id: &str,
                        expected_title: &str,
                        expect_up_next_ids: &[(&str, &str)],
                        timeout_ms: u64|
     -> (Option<win::LiveQueueItemSnapshot>, Vec<win::LiveQueueItemSnapshot>) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut latest_cur = None;
        let mut latest_up = Vec::new();
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(180));
            if let Ok((cur, up)) = win::test_query_live_queue_sections() {
                let cur_ok = cur
                    .as_ref()
                    .is_some_and(|c| item_matches(c, expected_id, expected_title));
                let up_ok = expect_up_next_ids.iter().all(|&(eid, et)| {
                    up.iter().any(|u| item_matches(u, eid, et))
                });
                latest_cur = cur;
                latest_up = up;
                if cur_ok && up_ok {
                    break;
                }
            }
        }
        (latest_cur, latest_up)
    };

    let mut failures: Vec<String> = Vec::new();

    // Case 1: Start on AM catalog (`Aoi`, index 5) -> current IS `Aoi`, up_next has uploaded tail
    let _ = play_tracks(playlist.clone(), 5).expect("Case 1 play_tracks(Aoi) failed");
    let (cur1, up1) = wait_settled(
        "604748207",
        "Aoi",
        &[
            ("i.WmYR0bvC6expdBq", "人是猫"),
            ("i.4YBN6lNTxl2kX64", "my strange addiction"),
            ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
        ],
        5500,
    );
    println!("[CASE 1: AM Aoi (idx 5)] current={cur1:?}");
    println!("[CASE 1: AM Aoi (idx 5)] up_next={up1:?}");
    if !cur1
        .as_ref()
        .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
    {
        failures.push(format!("Case 1 current expected Aoi(604748207), got {cur1:?}"));
    }
    for &(eid, et) in &[
        ("i.WmYR0bvC6expdBq", "人是猫"),
        ("i.4YBN6lNTxl2kX64", "my strange addiction"),
        ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
    ] {
        if !up1.iter().any(|u| item_matches(u, eid, et)) {
            failures.push(format!("Case 1 up_next missing {et}({eid}), got {up1:?}"));
        }
    }

    // Case 2: Immediately switch in SAME session to Uploaded (`人是猫`, index 6)
    let _ = play_tracks(playlist.clone(), 6).expect("Case 2 play_tracks(人是猫) failed");
    let (cur2, up2) = wait_settled(
        "i.WmYR0bvC6expdBq",
        "人是猫",
        &[
            ("i.4YBN6lNTxl2kX64", "my strange addiction"),
            ("i.JL1aExKS86bMzEe", "不是总有人陪你到终点"),
        ],
        5500,
    );
    // Also allow a brief settle tick so deferred `queueNext` places the playlist tail at up_next[0..2]
    let (cur2, up2) = {
        let deadline2 = Instant::now() + Duration::from_millis(1500);
        let mut c = cur2;
        let mut u = up2;
        while Instant::now() < deadline2 {
            let head_ok = u.first().is_some_and(|x| {
                item_matches(x, "i.4YBN6lNTxl2kX64", "my strange addiction")
            }) && u.get(1).is_some_and(|x| {
                item_matches(x, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点")
            });
            if head_ok {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
            if let Ok((nc, nu)) = win::test_query_live_queue_sections() {
                c = nc;
                u = nu;
            }
        }
        (c, u)
    };
    println!("[CASE 2: Uploaded 人是猫 (idx 6)] current={cur2:?}");
    println!(
        "[CASE 2: Uploaded 人是猫 (idx 6)] up_next_head={:?} (total={})",
        &up2[..up2.len().min(4)],
        up2.len()
    );
    if !cur2
        .as_ref()
        .is_some_and(|c| item_matches(c, "i.WmYR0bvC6expdBq", "人是猫"))
    {
        failures.push(format!(
            "Case 2 current expected 人是猫(i.WmYR0bvC6expdBq), got {cur2:?}"
        ));
    }
    if !up2.first().is_some_and(|u| {
        item_matches(u, "i.4YBN6lNTxl2kX64", "my strange addiction")
    }) || !up2.get(1).is_some_and(|u| {
        item_matches(u, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点")
    }) {
        failures.push(format!(
            "Case 2 up_next[0..2] expected [my strange addiction, 不是总有人陪你到终点], got {:?}",
            &up2[..up2.len().min(4)]
        ));
    }

    // Case 3: Immediately switch in SAME session back to AM catalog (`500 MILES`, index 0)
    let _ = play_tracks(playlist.clone(), 0).expect("Case 3 play_tracks(500 MILES) failed");
    let (cur3, up3) = wait_settled(
        "1715979014",
        "500 MILES",
        &[("i.WmYR0bvC6expdBq", "人是猫")],
        5500,
    );
    println!("[CASE 3: AM 500 MILES (idx 0)] current={cur3:?}");
    println!("[CASE 3: AM 500 MILES (idx 0)] up_next_len={}", up3.len());
    if !cur3
        .as_ref()
        .is_some_and(|c| item_matches(c, "1715979014", "500 MILES"))
    {
        failures.push(format!(
            "Case 3 current expected 500 MILES(1715979014), got {cur3:?}"
        ));
    }

    // Case 4: Immediately switch in SAME session back to Uploaded (`不是总有人陪你到终点`, index 8)
    let _ = play_tracks(playlist.clone(), 8)
        .expect("Case 4 play_tracks(不是总有人陪你到终点) failed");
    let (cur4, up4) = wait_settled("i.JL1aExKS86bMzEe", "不是总有人陪你到终点", &[], 5500);
    println!("[CASE 4: Uploaded 不是总有人陪你到终点 (idx 8)] current={cur4:?}");
    println!("[CASE 4: Uploaded 不是总有人陪你到终点 (idx 8)] up_next={up4:?}");
    if !cur4
        .as_ref()
        .is_some_and(|c| item_matches(c, "i.JL1aExKS86bMzEe", "不是总有人陪你到终点"))
    {
        failures.push(format!(
            "Case 4 current expected 不是总有人陪你到终点(i.JL1aExKS86bMzEe), got {cur4:?}"
        ));
    }

    // Case 5: Switch to AM catalog (`Aoi`, index 5), wait for settle + deferred queueLater flush,
    // then send SkipNext (5007) -> verify seamless advance from AM catalog Aoi to Uploaded 人是猫!
    let _ = play_tracks(playlist.clone(), 5).expect("Case 5 play_tracks(Aoi) failed");
    let (cur5a, up5a) = wait_settled(
        "604748207",
        "Aoi",
        &[("i.WmYR0bvC6expdBq", "人是猫")],
        5500,
    );
    println!("[CASE 5a: AM Aoi settled before SkipNext] current={cur5a:?} up_next_len={}", up5a.len());
    if !cur5a
        .as_ref()
        .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
    {
        failures.push(format!(
            "Case 5a current expected Aoi(604748207) before SkipNext, got {cur5a:?}"
        ));
    }
    let _ = control("next", None).expect("Case 5 SkipNext failed");
    let (cur5b, up5b) = wait_settled("i.WmYR0bvC6expdBq", "人是猫", &[], 5500);
    println!("[CASE 5b: SkipNext -> Uploaded 人是猫] current={cur5b:?} up_next_len={}", up5b.len());
    if !cur5b
        .as_ref()
        .is_some_and(|c| item_matches(c, "i.WmYR0bvC6expdBq", "人是猫"))
    {
        failures.push(format!(
            "Case 5b SkipNext expected 人是猫(i.WmYR0bvC6expdBq), got {cur5b:?}"
        ));
    }

    // Case 6: From Uploaded `人是猫` (with pos <= 3.0s), send SkipPrevious -> seamlessly goes back to `Aoi`!
    let _ = control("prev", None).expect("Case 6 SkipPrevious failed");
    let (cur6, up6) = wait_settled("604748207", "Aoi", &[], 5500);
    println!("[CASE 6: SkipPrevious -> AM Aoi] current={cur6:?} up_next_len={}", up6.len());
    if !cur6
        .as_ref()
        .is_some_and(|c| item_matches(c, "604748207", "Aoi"))
    {
        failures.push(format!(
            "Case 6 SkipPrevious expected Aoi(604748207), got {cur6:?}"
        ));
    }

    let status_end = get_agent_status();
    let mismatches = take_pending_playback_mismatches();
    println!(
        "[LIVE MIXED SWITCH SUMMARY] end_pid={:?} client_id={} mismatch_count={} mismatches={:?}",
        status_end.agent_pid,
        status_end.client_id,
        mismatches.len(),
        mismatches
    );

    assert_eq!(
        status_end.agent_pid, status0.agent_pid,
        "All 6 cases must stay in ONE single AMPLibraryAgent session without restart"
    );
    assert!(
        failures.is_empty(),
        "Bidirectional switch failures:\n{}",
        failures.join("\n")
    );
    assert!(
        mismatches.is_empty(),
        "Expected 0 playback mismatches across all 6 cases, got: {:?}",
        mismatches
    );
}

#[test]
fn insert_track_after_current_in_queue_semantics() {
    let cur = sample_track("100", Some("100"), "Current", "Artist");
    let t1 = sample_track("101", Some("101"), "Track 1", "Artist");
    let t2 = sample_track("102", Some("102"), "Track 2", "Artist");
    let t3 = sample_track("103", Some("103"), "Track 3", "Artist");
    let t4 = sample_track("104", Some("104"), "Track 4", "Artist");
    let a = sample_track("201", Some("201"), "Next A", "Artist A");
    let b = sample_track("202", Some("202"), "Next B", "Artist B");

    // 1. Insert after index 0
    let mut q = vec![cur.clone(), t1.clone(), t2.clone()];
    let idx = insert_track_after_current_in_queue(&mut q, a.clone(), Some(0), None);
    assert_eq!(idx, 1);
    assert_eq!(
        q.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "201", "101", "102"]
    );

    // 2. Insert mid-queue at index 3
    let mut q_mid = vec![cur.clone(), t1.clone(), t2.clone(), t3.clone(), t4.clone()];
    let idx_mid = insert_track_after_current_in_queue(&mut q_mid, a.clone(), Some(3), None);
    assert_eq!(idx_mid, 4);
    assert_eq!(
        q_mid.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "102", "103", "201", "104"]
    );

    // 3. Two consecutive Play Next insertions -> LIFO-at-head `[cur, B, A, old_next]`
    let mut q_lifo = vec![cur.clone(), t1.clone()];
    assert_eq!(
        insert_track_after_current_in_queue(&mut q_lifo, a.clone(), Some(0), None),
        1
    );
    assert_eq!(
        insert_track_after_current_in_queue(&mut q_lifo, b.clone(), Some(0), None),
        1
    );
    assert_eq!(
        q_lifo.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "202", "201", "101"]
    );

    // 4. Non-empty queue with `cur_pos = None` inserts at `1.min(len)`
    let mut q_none = vec![cur.clone(), t1.clone()];
    let idx_none = insert_track_after_current_in_queue(&mut q_none, a.clone(), None, None);
    assert_eq!(idx_none, 1);
    assert_eq!(
        q_none.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "201", "101"]
    );

    // 5. Empty queue WITH valid `current_fallback` pushes `[cur, track]` and returns 1
    let mut q_empty_fb = Vec::new();
    let idx_fb =
        insert_track_after_current_in_queue(&mut q_empty_fb, a.clone(), None, Some(cur.clone()));
    assert_eq!(idx_fb, 1);
    assert_eq!(
        q_empty_fb.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "201"]
    );

    // 6. Empty queue with whitespace-only fallback title or `None` pushes `[track]` and returns 0
    let blank_cur = sample_track("999", None, "   ", "Artist");
    let mut q_empty_blank = Vec::new();
    assert_eq!(
        insert_track_after_current_in_queue(&mut q_empty_blank, a.clone(), None, Some(blank_cur)),
        0
    );
    assert_eq!(
        q_empty_blank.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["201"]
    );

    let mut q_empty_none = Vec::new();
    assert_eq!(
        insert_track_after_current_in_queue(&mut q_empty_none, a.clone(), None, None),
        0
    );
    assert_eq!(
        q_empty_none.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["201"]
    );
}

#[test]
fn find_track_pos_meta_fallback_and_shared_snapshot_queue_next() {
    let mut t0 = sample_track("100", Some("100"), "First Song", "Artist One");
    t0.audio_traits = vec!["lossless".to_string()];
    let t1 = sample_track("101", Some("101"), "Aoi (Remastered)", "サカナクション");
    let t2 = sample_track("102", Some("102"), "Third Song", "Artist Three");
    let mut next_tr = sample_track("i.libWithCat", Some("604748207"), "Queued Next", "Next Artist");
    next_tr.audio_traits = vec!["hi-res-lossless".to_string(), "lossless".to_string()];
    next_tr.artwork_url = Some("https://example.com/art.jpg".to_string());

    let queue = vec![t0.clone(), t1.clone(), t2.clone()];
    let empty_cache = HashMap::new();

    // Fallback matches normalized title + artist when IDs aren't matched yet
    let matched = find_track_pos_in_queue_with_meta_fallback(
        &queue,
        Some("999999"),
        None,
        None,
        None,
        "aoi",
        "サカナクション",
        &empty_cache,
    );
    assert_eq!(matched, Some(1));

    // Apply to SharedSnapshot with existing queue -> inserts after index 1, caches meta & traits
    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.title = "Aoi".to_string();
    snap.artist = "サカナクション".to_string();
    snap.queue_tracks = queue;

    let seq_before = state_seq();
    let (ins_idx, smtc) = apply_queue_next_to_shared_snapshot(
        &mut snap,
        next_tr.clone(),
        &empty_cache,
        None,
    );
    bump_state_seq();
    assert!(state_seq() > seq_before, "bump_state_seq must advance state_seq");
    assert_eq!(ins_idx, 2);
    assert_eq!(smtc.title, "Aoi");
    assert_eq!(
        snap.queue_tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["100", "101", "i.libWithCat", "102"]
    );
    assert!(snap.track_cache.contains_key("604748207"));
    assert!(snap.track_cache.contains_key("i.libWithCat"));
    assert_eq!(
        snap.track_traits_cache.get("604748207").map(Vec::as_slice),
        Some(&["hi-res-lossless".to_string(), "lossless".to_string()][..])
    );

    // Apply to SharedSnapshot when `queue_tracks` was empty (external live queue seeded)
    let mut ext_snap = SharedSnapshot::default();
    ext_snap.active = true;
    ext_snap.status = "Playing".to_string();
    ext_snap.adam_id = Some("100".to_string());
    ext_snap.title = "First Song".to_string();
    ext_snap.artist = "Artist One".to_string();
    let (ext_idx, _) = apply_queue_next_to_shared_snapshot(
        &mut ext_snap,
        next_tr.clone(),
        &empty_cache,
        Some(vec![t0.clone(), t2.clone()]),
    );
    assert_eq!(ext_idx, 1);
    assert_eq!(
        ext_snap
            .queue_tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["100", "i.libWithCat", "102"]
    );
}

#[test]
fn build_queue_next_segment_and_plist_structure() {
    // 1. Catalog track -> `storeParams` with top-level `"action": "queueNext"`
    let mut cat = sample_track("604748207", Some("604748207"), "Aoi", "サカナクション");
    cat.audio_traits = vec!["lossless".to_string()];
    assert!(matches!(
        build_queue_next_segment(&cat),
        PlannedPlaybackSegment::Store { ref tracks, selected_index: 0 } if tracks.len() == 1
    ));
    let store_plist =
        build_queue_next_plist(&cat, None).expect("catalog queueNext plist must build");
    assert_eq!(
        store_plist.get("action").and_then(PlistValue::as_str),
        Some("queueNext"),
        "storeParams queueNext MUST carry top-level action=queueNext"
    );
    assert!(
        store_plist.get("libraryParams").is_none(),
        "storeParams queueNext must NOT carry libraryParams"
    );
    let store_items = store_plist
        .get("storeParams")
        .and_then(|d| d.get("items"))
        .and_then(PlistValue::as_array)
        .expect("storeParams.items array");
    assert_eq!(store_items.len(), 1);
    assert_eq!(
        store_items[0].get("id").and_then(PlistValue::as_str),
        Some("604748207")
    );
    assert!(
        store_items[0]
            .get("attributes")
            .and_then(|a| a.get("audioTraits"))
            .and_then(PlistValue::as_array)
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("lossless"))),
        "storeParams item must preserve attributes.audioTraits"
    );

    // Library track WITH numeric catalog_id also routes to `storeParams`
    let lib_with_cat = sample_track("i.abc123", Some("1715979014"), "500 MILES", "Artist");
    assert!(matches!(
        build_queue_next_segment(&lib_with_cat),
        PlannedPlaybackSegment::Store { .. }
    ));

    // 2. Uploaded `i.*` track (without numeric catalog_id) -> `libraryParams` with nested `"action": "queueNext"`
    let uploaded = sample_track("i.WmYR0bvC6expdBq", None, "人是猫", "张卡斯 / 洛天依");
    assert!(matches!(
        build_queue_next_segment(&uploaded),
        PlannedPlaybackSegment::Library { ref tracks } if tracks.len() == 1
    ));
    assert!(
        build_queue_next_plist(&uploaded, None).is_err(),
        "uploaded track without resolved libraryItemID must fail cleanly"
    );
    let lib_id = "DBID:0x0000000000001234-PID:0x1122334455667788-PPID:0x0-PIPID:0x0-IKIND:eSong";
    let lib_plist = build_queue_next_plist(&uploaded, Some(lib_id))
        .expect("uploaded queueNext plist must build");
    assert!(
        lib_plist.get("action").is_none(),
        "libraryParams queueNext must NOT place action at top level"
    );
    assert!(
        lib_plist.get("storeParams").is_none(),
        "libraryParams queueNext must NOT carry storeParams"
    );
    let lp = lib_plist
        .get("libraryParams")
        .expect("libraryParams dict must exist");
    assert_eq!(
        lp.get("action").and_then(PlistValue::as_str),
        Some("queueNext"),
        "action=queueNext MUST live inside libraryParams"
    );
    assert_eq!(lp.get("shuffle").and_then(PlistValue::as_str), Some("off"));
    assert_eq!(lp.get("queueAfterID").and_then(PlistValue::as_u64), Some(0));
    let lib_items = lp
        .get("items")
        .and_then(PlistValue::as_array)
        .expect("libraryParams.items array");
    assert_eq!(lib_items.len(), 1);
    assert_eq!(
        lib_items[0].get("kind").and_then(PlistValue::as_str),
        Some("song")
    );
    assert_eq!(
        lib_items[0]
            .get("identifiers")
            .and_then(|i| i.get("libraryItemID"))
            .and_then(PlistValue::as_str),
        Some(lib_id)
    );

    // Uploaded music video preserves `kind = "musicVideo"`
    let mut uploaded_mv = sample_track("i.mv123", None, "Uploaded MV", "Artist");
    uploaded_mv.kind = Some("music-videos".to_string());
    let mv_lib_id =
        "DBID:0x0000000000001234-PID:0x9988776655443322-PPID:0x0-PIPID:0x0-IKIND:eMusicVideo";
    let mv_plist = build_queue_next_plist(&uploaded_mv, Some(mv_lib_id))
        .expect("uploaded MV queueNext plist must build");
    let mv_items = mv_plist
        .get("libraryParams")
        .and_then(|d| d.get("items"))
        .and_then(PlistValue::as_array)
        .expect("MV libraryParams.items");
    assert_eq!(
        mv_items[0].get("kind").and_then(PlistValue::as_str),
        Some("musicVideo")
    );
}

#[cfg(target_os = "windows")]
#[test]
fn pending_user_queue_next_defers_until_settled_and_queue_later_drained_and_cancels_on_epoch() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();

    let track_a = sample_track("1001", Some("1001"), "Song A", "Artist A");
    let track_b = sample_track("i.WmYR0bvC6expdBq", None, "Song B", "Artist B");

    let now = Instant::now();
    let epoch = 810u64;
    let mut pending = PendingUserQueueNext::new(epoch, track_a.clone(), now);
    pending.enqueue(track_b.clone(), now + Duration::from_millis(20));

    // Oldest-first FIFO ordering inside `entries` ensures A dispatches first then B prepends
    // ahead of A at `upNext[0]`, yielding `[B, A, old_next]`!
    assert_eq!(
        pending
            .entries
            .iter()
            .map(|e| (e.track.id.as_str(), e.cmd_epoch))
            .collect::<Vec<_>>(),
        vec![("1001", epoch), ("i.WmYR0bvC6expdBq", epoch)]
    );

    // 1. Primary play still settling (`pending_play_tracks = true`) -> Wait
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.cmd_epoch = epoch;
        snap.resolved_epoch = epoch;
        snap.settled_play_epoch = 0;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = true;
        snap.pqi_id = Some(22001);
        snap.transition_from_pqi = Some(22001);
        snap.adam_id = Some("604748207".to_string());
        snap.requested_track_id = Some("604748207".to_string());
        snap.title = "Aoi".to_string();
        snap.track_started_at = Some(now);
    }
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(
            pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::Wait,
            "Must wait while primary play is still settling"
        );
    }

    // Intermediate `"正在连接…"` + `DBID=1` placeholder -> STILL Wait
    let placeholder_evt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(22002)),
            ("line1", PlistValue::String("正在连接…".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "libraryItemID",
                        PlistValue::String(
                            "DBID:0x0000000000000001-PID:0x7ecc2344fb93c26d-PPID:0x0-PIPID:0x0-IKIND:eSong"
                                .to_string(),
                        ),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&placeholder_evt);
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(
            pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::Wait,
            "Must wait across transient connecting placeholder"
        );
    }

    // 2. Settled primary track arrives -> still Wait while `pending_queue_later` is draining,
    //    then DispatchNext once `pending_queue_later` finishes!
    let settled_evt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(22002)),
            ("line1", PlistValue::String("Aoi".to_string())),
            ("line2", PlistValue::String("サカナクション — sakanaction".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::String("604748207".to_string()))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&settled_evt);
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.settled_play_epoch, epoch);
        assert_eq!(
            pending.evaluate(&snap, true, Some(0), now),
            PendingUserQueueNextAction::Wait,
            "Must wait while pending_queue_later still has tail runs"
        );
        assert_eq!(
            pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::DispatchNext,
            "Must dispatch once primary is settled AND pending_queue_later is drained"
        );
    }

    // 3. Async store preflight guard between consecutive queueNext dispatches
    pending.awaiting_store_run_since = Some((now, 1));
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(
            pending.evaluate(&snap, false, Some(1), now + Duration::from_millis(120)),
            PendingUserQueueNextAction::Wait
        );
        assert_eq!(
            pending.evaluate(&snap, false, Some(2), now + Duration::from_millis(120)),
            PendingUserQueueNextAction::DispatchNext
        );
        assert_eq!(
            pending.evaluate(
                &snap,
                false,
                Some(1),
                now + PENDING_QUEUE_LATER_STORE_STEP_WAIT + Duration::from_millis(10)
            ),
            PendingUserQueueNextAction::DispatchNext
        );
    }
    pending.awaiting_store_run_since = None;

    // 4. New `PlayTracks` epoch immediately discards stale `pending_user_queue_next`!
    {
        let mut snap = SHARED.write().unwrap();
        snap.cmd_epoch = epoch + 1;
        assert_eq!(
            pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::Discard,
            "New PlayTracks epoch must immediately cancel stale pending_user_queue_next"
        );

        // Stopped / expired -> Discard
        snap.cmd_epoch = epoch;
        snap.status = "Stopped".to_string();
        assert_eq!(
            pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::Discard
        );
        snap.status = "Playing".to_string();
        assert_eq!(
            pending.evaluate(
                &snap,
                false,
                Some(0),
                now + PENDING_USER_QUEUE_NEXT_MAX_AGE + Duration::from_secs(1)
            ),
            PendingUserQueueNextAction::Discard
        );

        // 5. Externally-started session (`cmd_epoch == 0`, `settled_play_epoch == 1`, Paused)
        snap.cmd_epoch = 0;
        snap.resolved_epoch = 1;
        snap.settled_play_epoch = 1;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pending_play_tracks = false;
        snap.transition_from_pqi = None;
        snap.pqi_id = Some(33001);
        snap.title = "External Track".to_string();
        assert!(
            snap.is_playback_settled_for_queue_next(),
            "Paused externally-started settled session must accept queueNext"
        );
        let ext_pending = PendingUserQueueNext::new(0, track_a.clone(), now);
        assert_eq!(
            ext_pending.evaluate(&snap, false, Some(0), now),
            PendingUserQueueNextAction::DispatchNext
        );
    }

    clear_playback_mismatches();
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn rollback_undispatched_queue_next_removes_phantoms_preserves_current_and_handles_multiples() {
    let t0 = sample_track("100", Some("100"), "Prev Song", "Artist 0");
    let cur = sample_track("101", Some("101"), "Current Song", "Artist 1");
    let t2 = sample_track("102", Some("102"), "Original Next", "Artist 2");
    let q_a = sample_track("201", Some("201"), "Queued A", "Artist A");
    let q_b = sample_track("i.uploadB", None, "Queued B", "Artist B");

    // 1. Multiple undispatched deferred Play Next entries after cur_pos -> all removed cleanly
    //    (User clicked Play Next on A, then B -> queue became [t0, cur, q_b, q_a, t2];
    //     FIFO undispatched list is [q_a, q_b].)
    let mut queue = vec![t0.clone(), cur.clone(), t2.clone()];
    insert_track_after_current_in_queue(&mut queue, q_a.clone(), Some(1), None);
    insert_track_after_current_in_queue(&mut queue, q_b.clone(), Some(1), None);
    assert_eq!(
        queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "i.uploadB", "201", "102"]
    );
    let removed =
        rollback_undispatched_queue_next_entries(&mut queue, Some(1), &[q_a.clone(), q_b.clone()]);
    assert_eq!(removed, 2);
    assert_eq!(
        queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "102"]
    );

    // 2. Identical ID to currently playing track:
    //    - When optimistically queued after cur_pos, ONLY the queued copy after cur_pos is removed.
    //    - Calling rollback again with no remaining copy MUST preserve cur_pos itself!
    let mut dup_cur_queue = vec![t0.clone(), cur.clone(), t2.clone()];
    insert_track_after_current_in_queue(&mut dup_cur_queue, cur.clone(), Some(1), None);
    assert_eq!(
        dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "101", "102"]
    );
    assert_eq!(
        rollback_undispatched_queue_next_entries(&mut dup_cur_queue, Some(1), &[cur.clone()]),
        1
    );
    assert_eq!(
        dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "102"]
    );
    assert_eq!(
        rollback_undispatched_queue_next_entries(&mut dup_cur_queue, Some(1), &[cur.clone()]),
        0,
        "Rollback must NEVER remove the currently playing track at cur_pos"
    );
    assert_eq!(
        dup_cur_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["100", "101", "102"]
    );

    // 3. Original playlist already contains the track later on: rollback removes only one occurrence
    //    (the optimistically inserted copy right after cur_pos) and preserves the original entry.
    let mut orig_dup_queue = vec![cur.clone(), t2.clone()];
    insert_track_after_current_in_queue(&mut orig_dup_queue, t2.clone(), Some(0), None);
    assert_eq!(
        rollback_undispatched_queue_next_entries(&mut orig_dup_queue, Some(0), &[t2.clone()]),
        1
    );
    assert_eq!(
        orig_dup_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["101", "102"]
    );

    // 4. Fallback when cur_pos moved past the optimistically inserted entries:
    //    removes entries before cur_pos while tracking cur_pos shifts and NEVER removing cur_pos.
    let mut shifted_queue = vec![
        cur.clone(),
        q_a.clone(),
        q_b.clone(),
        cur.clone(), // cur_pos == Some(3)
        t2.clone(),
    ];
    let removed_shifted = rollback_undispatched_queue_next_entries(
        &mut shifted_queue,
        Some(3),
        &[q_a.clone(), q_b.clone(), cur.clone(), cur.clone()],
    );
    assert_eq!(
        removed_shifted, 3,
        "Should remove q_a, q_b, and earlier cur before cur_pos, while preserving cur_pos itself"
    );
    assert_eq!(
        shifted_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["101", "102"]
    );

    // 5. Partial dispatch failure: when library copy and catalog copy share effective_adam_id,
    //    exact match prefers removing the exact failed entry.
    let lib_copy = sample_track("i.lib100", Some("201"), "Queued A (Lib)", "Artist A");
    let mut mixed_dup_queue = vec![cur.clone(), q_a.clone(), lib_copy.clone(), t2.clone()];
    assert_eq!(
        rollback_undispatched_queue_next_entries(
            &mut mixed_dup_queue,
            Some(0),
            &[lib_copy.clone()],
        ),
        1
    );
    assert_eq!(
        mixed_dup_queue.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["101", "201", "102"]
    );
}

#[test]
fn rollback_queue_next_from_shared_snapshot_respects_epoch_and_partial_failure() {
    let t0 = sample_track("100", Some("100"), "First Song", "Artist One");
    let t1 = sample_track("101", Some("101"), "Current Song", "Artist Two");
    let t2 = sample_track("102", Some("102"), "Next Song", "Artist Three");
    let q_a = sample_track("201", Some("201"), "Deferred A", "Artist A");
    let q_b = sample_track("i.deferredB", None, "Deferred B", "Artist B");
    let empty_cache = HashMap::new();

    let epoch = 920u64;
    let now = Instant::now();
    let mut pending = PendingUserQueueNext::new(epoch, q_a.clone(), now);
    pending.enqueue(q_b.clone(), now + Duration::from_millis(10));

    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.cmd_epoch = epoch;
    snap.adam_id = Some("101".to_string());
    snap.title = "Current Song".to_string();
    snap.artist = "Artist Two".to_string();
    snap.queue_tracks = vec![t0.clone(), t1.clone(), t2.clone()];

    let _ = apply_queue_next_to_shared_snapshot(&mut snap, q_a.clone(), &empty_cache, None);
    let _ = apply_queue_next_to_shared_snapshot(&mut snap, q_b.clone(), &empty_cache, None);
    assert_eq!(
        snap.queue_tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["100", "101", "i.deferredB", "201", "102"]
    );

    // 1. Mismatched cmd_epoch (e.g. a NEW PlayTracks replaced queue_tracks with a new playlist
    //    that happens to include Deferred A/B) MUST NOT rollback anything!
    let mut new_playlist_snap = snap.clone();
    new_playlist_snap.cmd_epoch = epoch + 1;
    let undispatched_all = pending.clone().into_undispatched_tracks();
    assert_eq!(
        rollback_queue_next_from_shared_snapshot(
            &mut new_playlist_snap,
            epoch,
            &undispatched_all,
            &empty_cache,
        ),
        0,
        "Rollback MUST NOT mutate a newer PlayTracks epoch's playlist"
    );
    assert_eq!(new_playlist_snap.queue_tracks.len(), 5);

    // 2. Partial IPC dispatch failure in same epoch: q_a fails, q_b succeeds -> only q_a removed!
    let mut partial_snap = snap.clone();
    let first_entry = pending.entries.pop_front().expect("q_a entry");
    assert_eq!(first_entry.cmd_epoch, epoch);
    assert_eq!(
        rollback_queue_next_from_shared_snapshot(
            &mut partial_snap,
            first_entry.cmd_epoch,
            std::slice::from_ref(&first_entry.track),
            &empty_cache,
        ),
        1
    );
    assert_eq!(
        partial_snap
            .queue_tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["100", "101", "i.deferredB", "102"]
    );

    // 3. Same-epoch Discard (timeout / Stopped) or SkipNext/SkipPrevious cancel removes all
    //    remaining undispatched tracks while preserving current and original playlist tracks.
    let mut cancel_snap = snap;
    cancel_snap.status = "Stopped".to_string();
    assert_eq!(
        rollback_queue_next_from_shared_snapshot(
            &mut cancel_snap,
            epoch,
            &undispatched_all,
            &empty_cache,
        ),
        2
    );
    assert_eq!(
        cancel_snap
            .queue_tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["100", "101", "102"]
    );
}

#[test]
fn optimistic_pause_freezes_playhead_suppresses_stale_playing_and_clamps_backward_pause_events()
{
    // 1. Seed active Playing snapshot advancing smoothly at ~42.5s
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.pqi_id = Some(901);
        snap.adam_id = Some("1001".to_string());
        snap.title = "Pause Guard Song".to_string();
        snap.artist = "Test Artist".to_string();
        snap.duration_sec = 210.0;
        snap.anchor_pos_sec = 42.5;
        snap.anchor_instant = Some(Instant::now() - Duration::from_millis(80));
        snap.desired_playing = true;
        snap.play_btn_shows_pause = true;
        snap.can_be_positioned = true;
    }

    let seq_before = state_seq();
    notify_optimistic_pause();
    let seq_after = state_seq();
    assert!(
        seq_after > seq_before,
        "notify_optimistic_pause must bump AGENT_STATE_SEQ"
    );

    let frozen_pos = {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(snap.status, "Paused");
        assert!(snap.anchor_instant.is_none());
        assert!(!snap.desired_playing);
        assert!(!snap.play_btn_shows_pause);
        assert!(
            snap.optimistic_pause_until.is_some(),
            "optimistic_pause_until guard window must be armed"
        );
        assert!(snap.anchor_pos_sec >= 42.55);
        snap.anchor_pos_sec
    };

    // 2. Stale in-flight COM callback claiming Playing (`playButtonState="pause"`) with earlier
    //    timestamp MUST be ignored during guard window (no Paused -> Playing -> Paused bounce!)
    let stale_playing_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(frozen_pos - 0.35)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::Int(901)),
                ("duration", PlistValue::Real(210.0)),
            ]),
        ),
    ]);
    dispatch_playback_event_plist(&stale_playing_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(
            snap.status, "Paused",
            "Stale Playing event during optimistic pause guard must NOT flip status back to Playing"
        );
        assert!(snap.anchor_instant.is_none());
        assert!(
            (snap.anchor_pos_sec - frozen_pos).abs() < 1e-6,
            "Stale Playing event must NOT snap frozen playhead backward"
        );
        assert!(snap.optimistic_pause_until.is_some());
    }

    // 3. Real incoming Paused event confirming pause clears optimistic_pause_until AND settles
    //    anchor_pos_sec cleanly to the authoritative backend timestamp (no 1.25s drift hold!)
    let paused_actual_t = frozen_pos - 0.90;
    let real_pause_lagged_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("play".to_string())),
                ("targetRate", PlistValue::Real(0.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(paused_actual_t)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([
                ("pqiID", PlistValue::Int(901)),
                ("duration", PlistValue::Real(210.0)),
            ]),
        ),
    ]);
    dispatch_playback_event_plist(&real_pause_lagged_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(snap.status, "Paused");
        assert!(
            !is_optimistic_pause_active_atomic() && snap.optimistic_pause_until.is_none(),
            "Real Paused confirmation must clear optimistic_pause_until"
        );
        assert!(
            (snap.anchor_pos_sec - paused_actual_t).abs() < 1e-6,
            "Authoritative Paused callback must settle anchor_pos_sec to {paused_actual_t}, got {}",
            snap.anchor_pos_sec
        );
    }

    // 4. Subsequent authoritative Paused timestamp update (+0.15s) settles cleanly as well
    let paused_next_t = paused_actual_t + 0.15;
    let paused_tiny_fwd_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("play".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([("currentTime", PlistValue::Real(paused_next_t))]),
        ),
    ]);
    dispatch_playback_event_plist(&paused_tiny_fwd_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(
            (snap.anchor_pos_sec - paused_next_t).abs() < 1e-6,
            "Authoritative Paused update must settle anchor_pos_sec to {paused_next_t}, got {}",
            snap.anchor_pos_sec
        );
    }

    // 5. Genuine external backward seek (> 1.25s) while paused IS accepted cleanly!
    let external_seek_target = frozen_pos - 3.5;
    let external_seek_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("play".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([("currentTime", PlistValue::Real(external_seek_target))]),
        ),
    ]);
    dispatch_playback_event_plist(&external_seek_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(snap.status, "Paused");
        assert!(
            (snap.anchor_pos_sec - external_seek_target).abs() < 1e-6,
            "Genuine external seek while paused must be accepted"
        );
    }

    // 6. Playing -> Paused direct transition settles cleanly to authoritative backend timestamp
    //    AND notify_optimistic_seek / clear_optimistic_pause clear atomic optimistic pause!
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.status = "Playing".to_string();
        snap.anchor_pos_sec = 80.0;
        snap.anchor_instant = Some(Instant::now() - Duration::from_millis(20));
        snap.desired_playing = true;
        snap.play_btn_shows_pause = true;
        clear_optimistic_pause_atomic();
        snap.optimistic_pause_until = None;
    }
    let playing_to_paused_lag = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("play".to_string())),
                ("targetRate", PlistValue::Real(0.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([("currentTime", PlistValue::Real(79.0))]),
        ),
    ]);
    dispatch_playback_event_plist(&playing_to_paused_lag);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(snap.status, "Paused");
        assert!(
            (snap.anchor_pos_sec - 79.0).abs() < 1e-6,
            "Authoritative Playing -> Paused callback must settle cleanly to 79.0, got {}",
            snap.anchor_pos_sec
        );
        assert!(snap.anchor_instant.is_none());
    }

    // Verify notify_optimistic_seek clears an active optimistic pause guard
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.status = "Playing".to_string();
        snap.anchor_instant = Some(Instant::now());
    }
    notify_optimistic_pause();
    assert!(is_optimistic_pause_active_atomic());
    notify_optimistic_seek(120.0);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(!is_optimistic_pause_active_atomic());
        assert!(snap.optimistic_pause_until.is_none());
        assert!((snap.anchor_pos_sec - 120.0).abs() < 1e-6);
    }

    // Verify clear_optimistic_pause clears an active optimistic pause guard
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.status = "Playing".to_string();
        snap.anchor_instant = Some(Instant::now());
    }
    notify_optimistic_pause();
    assert!(is_optimistic_pause_active_atomic());
    clear_optimistic_pause();
    assert!(!is_optimistic_pause_active_atomic());
    assert!(SHARED.read().expect("read").optimistic_pause_until.is_none());

    // Clean up shared snapshot for subsequent tests
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn idle_disconnected_control_noop_local_volume_and_nan_rejection() {
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.volume = 0.75;
    }

    // 1. Non-finite volume / seek values are always rejected without side effects.
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            control("volume", Some(bad)).is_err(),
            "non-finite volume {bad} must be rejected"
        );
        assert!(
            control("seek", Some(bad)).is_err(),
            "non-finite seek {bad} must be rejected"
        );
    }
    assert!((get_saved_volume() - 0.75).abs() < 1e-9);
    assert!(!is_agent_connected());

    // 2. Disconnected & inactive transport actions short-circuit without spawning AMPLibraryAgent.
    for action in ["pause", "stop", "seek", "next", "prev", "play", "toggle"] {
        let val = (action == "seek").then_some(15.0);
        let st = control(action, val)
            .unwrap_or_else(|e| panic!("disconnected idle control({action}) failed: {e}"));
        assert!(!st.active, "idle control({action}) must not set ghost active");
        assert!(
            !is_agent_connected(),
            "idle control({action}) must not connect to AMPLibraryAgent"
        );
    }
    {
        let snap = SHARED.read().expect("read shared");
        assert!(!snap.awaiting_audio_onset);
        assert!(!snap.scrubber_indeterminate);
        assert!(!snap.desired_playing);
        assert_ne!(snap.status, "Playing");
    }

    // 3. Disconnected volume updates SHARED.volume locally without connecting.
    let vol_state = control("volume", Some(0.42)).expect("local volume update must succeed");
    assert!(!is_agent_connected());
    assert!((vol_state.volume.unwrap_or(-1.0) - 0.42).abs() < 1e-6);
    assert!((get_saved_volume() - 0.42).abs() < 1e-6);

    let clamped_hi = control("volume", Some(2.5)).expect("volume clamp hi");
    assert!((clamped_hi.volume.unwrap_or(-1.0) - 1.0).abs() < 1e-6);
    let clamped_lo = control("volume", Some(-1.0)).expect("volume clamp lo");
    assert!(clamped_lo.volume.unwrap_or(-1.0).abs() < 1e-6);

    // 4. Pure decision matrix covers connected empty-queue idle no-op (no ghost Playing / 10s onset).
    for action in ["next", "prev", "play", "toggle"] {
        assert_eq!(
            decide_idle_control(action, true, false, false),
            IdleControlDecision::NoOpReturnState,
            "connected empty-queue inactive {action} must be NoOpReturnState"
        );
        assert_eq!(
            decide_idle_control(action, true, true, false),
            IdleControlDecision::Proceed,
            "connected active {action} must proceed"
        );
        assert_eq!(
            decide_idle_control(action, true, false, true),
            IdleControlDecision::Proceed,
            "connected queued {action} must proceed"
        );
    }
    assert_eq!(
        decide_idle_control("volume", false, false, false),
        IdleControlDecision::UpdateLocalVolumeOnly
    );
    assert_eq!(
        decide_idle_control("play", false, false, true),
        IdleControlDecision::Proceed
    );

    // 5. notify_optimistic_seek ignores non-finite values.
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.active = true;
        snap.anchor_pos_sec = 33.0;
    }
    notify_optimistic_seek(f64::NAN);
    notify_optimistic_seek(f64::INFINITY);
    {
        let snap = SHARED.read().expect("read shared");
        assert!((snap.anchor_pos_sec - 33.0).abs() < 1e-9);
    }

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn ui_hot_reads_use_try_read_fallback_and_never_block_on_writer() {
    let track = sample_track("1440857781", Some("1440857781"), "Cached Song", "Cached Artist");
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.connected = true;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.title = "Cached Song".to_string();
        snap.adam_id = Some("1440857781".to_string());
        snap.anchor_pos_sec = 45.0;
        snap.duration_sec = 210.0;
        snap.resolved_epoch = 7;
        snap.volume = 0.65;
        snap.queue_tracks = vec![track.clone()];
    }

    // Warm thread-local UI read caches while uncontended.
    let warm_state = get_playback_state();
    assert!(warm_state.active);
    assert_eq!(warm_state.title, "Cached Song");
    let warm_ph = get_live_agent_playhead_ext().expect("playhead cached");
    assert_eq!(warm_ph.0.as_deref(), Some("1440857781"));
    assert_eq!(get_queue_tracks().len(), 1);
    assert!(is_agent_active());
    assert!(is_agent_connected());

    // Hold `SHARED.write()` on a background thread for 140ms and verify UI hot reads
    // return immediately (< 60ms) with cached fallback values!
    let (locked_tx, locked_rx) = mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        let _guard = SHARED.write().expect("writer acquires SHARED.write");
        let _ = locked_tx.send(());
        std::thread::sleep(Duration::from_millis(140));
    });
    locked_rx.recv().expect("writer acquired write lock");

    let t0 = Instant::now();
    let fb_state = get_playback_state();
    let fb_ph = get_live_agent_playhead_ext();
    let fb_queue = get_queue_tracks();
    let fb_active = is_agent_active();
    let fb_connected = is_agent_connected();
    let fb_mismatches = take_pending_playback_mismatches();
    let elapsed = t0.elapsed();

    let _ = writer.join();

    assert!(
        elapsed < Duration::from_millis(60),
        "UI hot reads blocked on SHARED.write() for {elapsed:?}"
    );
    assert!(fb_state.active);
    assert_eq!(fb_state.title, "Cached Song");
    assert_eq!(fb_ph.as_ref().and_then(|p| p.0.as_deref()), Some("1440857781"));
    assert_eq!(fb_queue.len(), 1);
    assert!(fb_active);
    assert!(fb_connected);
    assert!(fb_mismatches.is_empty());

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn atomic_clear_optimistic_pause_succeeds_under_shared_write_contention() {
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.pqi_id = Some(912);
        snap.duration_sec = 200.0;
        snap.anchor_pos_sec = 30.0;
        snap.anchor_instant = Some(Instant::now());
        snap.desired_playing = true;
        snap.play_btn_shows_pause = true;
        snap.can_be_positioned = true;
    }
    notify_optimistic_pause();
    assert!(
        is_optimistic_pause_active_atomic(),
        "optimistic pause atomic deadline must be armed"
    );

    // Hold SHARED.write() on a background thread so try_write() returns WouldBlock,
    // and verify clear_optimistic_pause() STILL clears the atomic deadline lock-free!
    let (locked_tx, locked_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _guard = SHARED.write().expect("holder write lock");
        let _ = locked_tx.send(());
        let _ = release_rx.recv_timeout(Duration::from_secs(2));
    });
    locked_rx.recv_timeout(Duration::from_secs(2)).expect("locked");

    let t0 = Instant::now();
    clear_optimistic_pause();
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_millis(50),
        "clear_optimistic_pause must remain lock-free; took {elapsed:?}"
    );
    assert!(
        !is_optimistic_pause_active_atomic(),
        "atomic optimistic pause MUST be cleared even while SHARED.write() is held"
    );

    let _ = release_tx.send(());
    let _ = holder.join();

    // Subsequent Playing callback must NOT be suppressed after contended clear!
    let playing_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(30.5)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(912))]),
        ),
    ]);
    dispatch_playback_event_plist(&playing_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(snap.status, "Playing");
        assert!(snap.anchor_instant.is_some());
    }

    clear_optimistic_pause_atomic();
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn bidirectional_playing_pll_and_post_resume_zero_deadband_resync() {
    // 1. Pure PLL checks: asymmetric deadband (-95ms < err <= +45ms), bidirectional nudge, and snap
    assert_eq!(compute_playing_pll_position(50.0, 50.03, false), None);
    assert_eq!(compute_playing_pll_position(50.0, 50.044, false), None);
    assert_eq!(compute_playing_pll_position(0.0, 0.045, false), None);
    assert_eq!(compute_playing_pll_position(50.0, 49.97, false), None);
    // Delayed HLS callback jitter (-75ms, -90ms) stays inside steady-state negative deadband
    assert_eq!(compute_playing_pll_position(50.0, 49.925, false), None);
    assert_eq!(compute_playing_pll_position(50.0, 49.91, false), None);

    // Positive error (+50ms & +100ms): nudges forward by 25%
    let small_pos = compute_playing_pll_position(50.0, 50.05, false).expect("small pos nudge");
    assert!((small_pos - 50.0125).abs() < 1e-6);
    let pos_nudge = compute_playing_pll_position(50.0, 50.10, false).expect("positive nudge");
    assert!((pos_nudge - 50.025).abs() < 1e-6);

    // Negative error beyond -95ms (-96ms & -100ms, UI running too fast): pulls BACKWARD by 25%
    let neg_edge =
        compute_playing_pll_position(50.0, 49.904, false).expect("negative boundary nudge");
    assert!(
        (neg_edge - 49.976).abs() < 1e-6,
        "negative -96ms error must pull back to 49.976, got {neg_edge}"
    );
    let neg_nudge = compute_playing_pll_position(50.0, 49.90, false).expect("negative nudge");
    assert!(
        (neg_nudge - 49.975).abs() < 1e-6,
        "negative PLL error must smoothly pull back to 49.975, got {neg_nudge}"
    );

    // Large error (>=140ms): snaps directly
    let big_neg = compute_playing_pll_position(50.0, 49.80, false).expect("big neg snap");
    assert!((big_neg - 49.80).abs() < 1e-6);

    // Post-resume resync window: zero deadband snap even for small -25ms error!
    let resume_snap = compute_playing_pll_position(50.0, 49.975, true).expect("zero deadband");
    assert!((resume_snap - 49.975).abs() < 1e-6);

    // 2. End-to-end dispatch test: resuming with anchor_instant=None keeps position_is_calibrated=false
    //    and freezes extrapolation until Playing callback snaps with zero deadband!
    clear_optimistic_pause_atomic();
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Playing".to_string();
        snap.pqi_id = Some(920);
        snap.duration_sec = 220.0;
        snap.anchor_pos_sec = 60.0;
        snap.anchor_instant = None; // waiting for agent Playing confirmation
        snap.desired_playing = true;
        snap.play_btn_shows_pause = true;
        snap.can_be_positioned = true;
        snap.post_resume_resync_until = Some(Instant::now() + POST_RESUME_RESYNC_WINDOW);
    }
    let pre_confirm = get_playback_state();
    assert!(
        !pre_confirm.position_is_calibrated,
        "Playing without anchor_instant must report position_is_calibrated=false"
    );
    assert!((pre_confirm.position_sec - 60.0).abs() < 1e-6);

    // First Playing callback at 59.96s (effective_t = 59.978s) snaps with zero deadband and calibrates!
    let resume_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(59.96)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(920))]),
        ),
    ]);
    dispatch_playback_event_plist(&resume_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(snap.anchor_instant.is_some());
        assert!((snap.anchor_pos_sec - 59.978).abs() < 1e-6);
        assert!(snap.to_smtc_state().position_is_calibrated);
    }

    // Steady-state delayed HLS callback (-75ms behind monotonic clock) must stay untouched
    let hls_anchor_before = {
        let mut snap = SHARED.write().expect("write shared");
        snap.post_resume_resync_until = None;
        snap.anchor_pos_sec = 61.0;
        snap.anchor_instant = Some(Instant::now());
        snap.anchor_pos_sec
    };
    // currentTime = 60.907 -> effective_t = 60.925 -> err = -0.075s (within -95ms deadband)
    let delayed_hls_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(60.907)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(920))]),
        ),
    ]);
    dispatch_playback_event_plist(&delayed_hls_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(
            (snap.anchor_pos_sec - hls_anchor_before).abs() < 1e-6,
            "delayed -75ms HLS callback must not pull anchor backward: expected {hls_anchor_before}, got {}",
            snap.anchor_pos_sec
        );
    }

    // Steady-state negative PLL pullback via dispatch_playback_event_plist (post_resume expired)
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.post_resume_resync_until = None;
        snap.anchor_pos_sec = 61.0;
        snap.anchor_instant = Some(Instant::now());
    }
    // currentTime = 60.882 -> effective_t = 60.900 -> err = -0.100s -> pulls back to ~60.975s
    let fast_ui_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(60.882)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(920))]),
        ),
    ]);
    dispatch_playback_event_plist(&fast_ui_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(
            snap.anchor_pos_sec < 60.995 && snap.anchor_pos_sec > 60.95,
            "fast UI must pull back toward 60.975 via bidirectional PLL, got {}",
            snap.anchor_pos_sec
        );
    }

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn next_prev_paused_play_followup_pending_queue_direct_next_and_reconnect_targets() {
    // 1. Next/Prev from Paused MUST send Play (5001)
    assert!(
        should_send_play_after_skip(true, false, false, false, true, "Paused", false, true),
        "SkipNext/SkipPrevious issued while paused must send Play (5001)"
    );
    // Agent callback settling at Paused on the new item also triggers Play (5001)
    assert!(
        should_send_play_after_skip(false, false, false, false, true, "Paused", false, false),
        "New item settling at Paused after skip must send Play (5001)"
    );
    // Normal Playing skip still buffering -> do not send redundant Play
    assert!(!should_send_play_after_skip(
        false, false, false, false, true, "Paused", false, true
    ));
    // Already played via StartOrQueuePlayback ("play") or fresh reconnect or user paused -> no extra Play
    assert!(!should_send_play_after_skip(
        true, true, false, false, true, "Paused", false, true
    ));
    assert!(!should_send_play_after_skip(
        true, false, true, false, true, "Paused", false, true
    ));
    assert!(!should_send_play_after_skip(
        true, false, false, true, true, "Paused", false, false
    ));

    // 2. Direct Next when `pending_queue_later` still holds upcoming tracks
    let t0 = sample_track("i.lib0", None, "Track 0", "Artist");
    let t1 = sample_track("1001", Some("1001"), "Track 1", "Artist");
    let t2 = sample_track("1002", Some("1002"), "Track 2", "Artist");
    let queue = vec![t0.clone(), t1.clone(), t2.clone()];
    let pending_lib = PendingQueueLater::new(
        7,
        vec![
            PlannedPlaybackSegment::Store {
                tracks: vec![t1.clone()],
                selected_index: 0,
            },
            PlannedPlaybackSegment::Store {
                tracks: vec![t2.clone()],
                selected_index: 0,
            },
        ],
        true, // started_via_library_params -> runs stored reversed for queueNext!
        Instant::now(),
    )
    .expect("pending queue later");
    let empty_cache = HashMap::new();

    // With `last_queue` present, resolves directly to `(queue, 1)` (`Track 1`)
    let direct = resolve_direct_next_from_pending_queue(
        Some(&pending_lib),
        &queue,
        0,
        &[],
        Some("i.lib0"),
        Some("i.lib0"),
        None,
        &empty_cache,
    )
    .expect("direct next from last_queue");
    assert_eq!(direct.1, 1);
    assert_eq!(direct.0[direct.1].id, "1001");

    // Even with empty `last_queue`, extracts `pending_queue_later` in chronological order (`t1`, then `t2`)!
    let direct_fallback = resolve_direct_next_from_pending_queue(
        Some(&pending_lib),
        &[],
        0,
        &[],
        None,
        None,
        None,
        &empty_cache,
    )
    .expect("direct next from pending fallback");
    assert_eq!(direct_fallback.1, 0);
    assert_eq!(
        direct_fallback
            .0
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        vec!["1001", "1002"]
    );

    // When pending_queue_later is None, returns None (normal SkipNext proceeds)
    assert!(resolve_direct_next_from_pending_queue(
        None,
        &queue,
        0,
        &[],
        Some("i.lib0"),
        Some("i.lib0"),
        None,
        &empty_cache,
    )
    .is_none());

    // 3. COM reconnect target resolution for next / prev / play
    let next_tgt = resolve_reconnect_target_for_action(
        &queue,
        "next",
        Some("1001"),
        Some("1001"),
        None,
        45.0,
        &empty_cache,
    );
    assert_eq!(next_tgt.0.as_deref(), Some("1002"));
    assert_eq!(next_tgt.2, 0.0);

    let prev_track_tgt = resolve_reconnect_target_for_action(
        &queue,
        "prev",
        Some("1002"),
        Some("1002"),
        None,
        1.5,
        &empty_cache,
    );
    assert_eq!(prev_track_tgt.0.as_deref(), Some("1001"));
    assert_eq!(prev_track_tgt.2, 0.0);

    let prev_restart_tgt = resolve_reconnect_target_for_action(
        &queue,
        "prev",
        Some("1002"),
        Some("1002"),
        None,
        25.0,
        &empty_cache,
    );
    assert_eq!(prev_restart_tgt.0.as_deref(), Some("1002"));
    assert_eq!(prev_restart_tgt.2, 0.0);

    let play_tgt = resolve_reconnect_target_for_action(
        &queue,
        "play",
        Some("1001"),
        Some("1001"),
        None,
        45.0,
        &empty_cache,
    );
    assert_eq!(play_tgt.0.as_deref(), Some("1001"));
    assert!((play_tgt.2 - 45.0).abs() < 1e-6);

    // 4. Prev restart (`transition_from_pqi = None`) does NOT drop callbacks for the same pqi_id
    clear_optimistic_pause_atomic();
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pqi_id = Some(950);
        snap.transition_from_pqi = None; // prev restart (>3s) keeps transition_from_pqi = None!
        snap.cmd_in_flight = false;
        snap.desired_playing = true;
        snap.awaiting_audio_onset = true;
        snap.anchor_pos_sec = 0.0;
        snap.track_started_at = Some(Instant::now());
    }
    let restarted_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(0.8)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(950))]),
        ),
    ]);
    dispatch_playback_event_plist(&restarted_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert_eq!(
            snap.status, "Playing",
            "Same-pqi callback after prev restart must NOT be dropped"
        );
        assert!(snap.anchor_pos_sec >= 0.8);
        assert!(snap.anchor_instant.is_some());
    }

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[cfg(target_os = "windows")]
#[test]
fn awaiting_audio_onset_holds_zero_until_time_advances_and_prevents_startup_snapback() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_optimistic_pause_atomic();
    {
        let mut snap = SHARED.write().expect("write shared");
        *snap = SharedSnapshot::default();
        snap.connected = true;
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.pqi_id = Some(980);
        snap.duration_sec = 215.0;
        snap.desired_playing = true;
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = true;
        snap.can_be_positioned = false;
        snap.anchor_pos_sec = 0.0;
        snap.anchor_instant = None;
        snap.track_started_at = Some(Instant::now() - Duration::from_secs(3));
        snap.onset_playing_confirmed_at = None;
        snap.audio_onset_watch_epoch = 0;
    }

    // 1. Premature Playing + canBePositioned=true + currentTime=0.0 before FairPlay/HLS
    //    actually starts rendering audio MUST NOT clear `awaiting_audio_onset` or arm
    //    `anchor_instant`, even when `track_started_at` is already >2.2s old!
    let premature_zero_evt = PlistValue::dict([
        ("isPlaying", PlistValue::Bool(true)),
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(0.0)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(980))]),
        ),
    ]);
    dispatch_playback_event_plist(&premature_zero_evt);

    // 2. A follow-up time-less controls packet and a sub-20ms `t=0.015` packet MUST STILL
    //    hold at 0.0 without extrapolating ahead to 0:01 and snapping back to 0:00.
    let controls_only_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([
                ("playButtonState", PlistValue::String("pause".to_string())),
                ("targetRate", PlistValue::Real(1.0)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(980))]),
        ),
    ]);
    dispatch_playback_event_plist(&controls_only_evt);

    let sub_threshold_evt = PlistValue::dict([
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(0.015)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(980))]),
        ),
    ]);
    dispatch_playback_event_plist(&sub_threshold_evt);

    std::thread::sleep(Duration::from_millis(40));
    {
        let snap = SHARED.read().expect("read shared");
        assert!(
            snap.awaiting_audio_onset,
            "t<=0.02 must keep awaiting_audio_onset=true"
        );
        assert!(
            snap.anchor_instant.is_none(),
            "t<=0.02 must NOT arm anchor_instant wall-clock extrapolation"
        );
        assert!(
            snap.current_position_sec() <= 0.02,
            "position must stay anchored <= 0.02s before onset, got {}",
            snap.current_position_sec()
        );
        let smtc = snap.to_smtc_state();
        assert!(
            !smtc.position_is_calibrated,
            "unconfirmed Playing at 0.0 must report position_is_calibrated=false"
        );
        assert_eq!(
            smtc.sampled_at, None,
            "unconfirmed Playing at 0.0 must emit sampled_at=None"
        );
    }

    // 3. Once real audio advances past 20ms (`t=0.06`), onset locks cleanly and calibrates!
    let real_onset_evt = PlistValue::dict([
        (
            "controls",
            PlistValue::dict([("playButtonState", PlistValue::String("pause".to_string()))]),
        ),
        (
            "time",
            PlistValue::dict([
                ("currentTime", PlistValue::Real(0.06)),
                ("canBePositioned", PlistValue::Bool(true)),
            ]),
        ),
        (
            "nowplaying",
            PlistValue::dict([("pqiID", PlistValue::Int(980))]),
        ),
    ]);
    dispatch_playback_event_plist(&real_onset_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(!snap.awaiting_audio_onset, "t=0.06 must confirm audio onset");
        assert!(snap.anchor_instant.is_some());
        assert!(snap.anchor_pos_sec >= 0.06 && snap.anchor_pos_sec < 0.10);
        let smtc = snap.to_smtc_state();
        assert!(smtc.position_is_calibrated);
        assert!(smtc.sampled_at.is_some());
        assert_eq!(smtc.position_sec.floor() as u64, 0);
    }

    // 4. Safe fallback timeout: muted/silent track confirmed Playing+canBePositioned for
    //    >= AUDIO_ONSET_FALLBACK_TIMEOUT unlocks cleanly rather than sticking at 0:00 forever.
    {
        let mut snap = SHARED.write().expect("write shared");
        snap.awaiting_audio_onset = true;
        snap.anchor_pos_sec = 0.0;
        snap.anchor_instant = None;
        snap.can_be_positioned = true;
        snap.scrubber_indeterminate = false;
        snap.onset_playing_confirmed_at =
            Some(Instant::now() - AUDIO_ONSET_FALLBACK_TIMEOUT - Duration::from_millis(50));
    }
    dispatch_playback_event_plist(&premature_zero_evt);
    {
        let snap = SHARED.read().expect("read shared");
        assert!(
            !snap.awaiting_audio_onset,
            "safe fallback timeout must unlock awaiting_audio_onset"
        );
        assert!(snap.anchor_instant.is_some());
        assert!(snap.to_smtc_state().position_is_calibrated);
    }

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[cfg(target_os = "windows")]
#[test]
fn tlc_finding_1_placeholder_preserves_outgoing_guard_and_blocks_late_outgoing_mismatch() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    clear_playback_mismatches();

    let epoch = 9301u64;
    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
        snap.active = true;
        snap.status = "Paused".to_string();
        snap.cmd_epoch = epoch;
        snap.resolved_epoch = epoch;
        snap.settled_play_epoch = 0;
        snap.pqi_id = Some(1001);
        snap.transition_from_pqi = Some(1001);
        snap.pending_play_tracks = true;
        snap.track_started_at = Some(Instant::now());
        snap.adam_id = Some("222222".to_string());
        snap.title = "Track T2".to_string();
        snap.artist = "Artist 2".to_string();
        snap.awaiting_audio_onset = true;
        snap.scrubber_indeterminate = true;
        snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
            cmd_epoch: epoch,
            command_id: 5000,
            expected_adam_id: "222222".to_string(),
            expected_requested_id: "222222".to_string(),
            expected_library_item_id: None,
            expected_title: "Track T2".to_string(),
            expected_artist: "Artist 2".to_string(),
            sent_params_summary: "tlc_finding_1".to_string(),
            sent_at: Instant::now(),
        });
    }

    // Step 1: Intermediate connecting placeholder carrying new pqiID=1002 + dummy DBID=1.
    let placeholder_pkt = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(1002)),
            ("line1", PlistValue::String("正在连接…".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([(
                        "libraryItemID",
                        PlistValue::String(
                            "DBID:0x0000000000000001-PID:0x1234-PPID:0x0-PIPID:0x0-IKIND:eSong"
                                .to_string(),
                        ),
                    )]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&placeholder_pkt);
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.pqi_id, Some(1002));
        assert_eq!(
            snap.transition_from_pqi,
            Some(1001),
            "connecting placeholder must keep transition_from_pqi armed for outgoing track"
        );
        assert!(
            snap.pending_play_tracks,
            "connecting placeholder must keep pending_play_tracks armed until real metadata settles"
        );
        assert_eq!(snap.settled_play_epoch, 0);
        assert!(!snap.is_primary_play_settled_for_epoch(epoch));
    }

    // Step 2: Delayed callback from outgoing Track T1 (pqiID=1001, real T1 metadata) arrives.
    let late_outgoing_t1 = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(1001)),
            ("line1", PlistValue::String("Outgoing T1".to_string())),
            ("line2", PlistValue::String("Artist 1 — Album 1".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::String("111111".to_string()))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&late_outgoing_t1);
    assert!(
        take_pending_playback_mismatches().is_empty(),
        "delayed outgoing T1 callback must be dropped with zero false play_track_mismatch"
    );
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.title, "Track T2");
        assert_eq!(snap.adam_id.as_deref(), Some("222222"));
        assert_eq!(snap.settled_play_epoch, 0);
        assert!(!snap.is_primary_play_settled_for_epoch(epoch));
        assert!(snap.pending_expectation.is_some());
    }

    // Step 3: Real settled T2 callback arrives -> clears transition guard and settles epoch.
    let settled_t2 = PlistValue::dict([(
        "nowplaying",
        PlistValue::dict([
            ("pqiID", PlistValue::UInt(1002)),
            ("line1", PlistValue::String("Track T2".to_string())),
            ("line2", PlistValue::String("Artist 2 — Album 2".to_string())),
            (
                "descriptor",
                PlistValue::dict([(
                    "identifiers",
                    PlistValue::dict([("storeAdamID", PlistValue::String("222222".to_string()))]),
                )]),
            ),
        ]),
    )]);
    dispatch_playback_event_plist(&settled_t2);
    assert!(take_pending_playback_mismatches().is_empty());
    {
        let snap = SHARED.read().unwrap();
        assert_eq!(snap.transition_from_pqi, None);
        assert!(!snap.pending_play_tracks);
        assert_eq!(snap.resolved_epoch, epoch);
        assert_eq!(snap.settled_play_epoch, epoch);
        assert!(snap.is_primary_play_settled_for_epoch(epoch));
        assert!(snap.pending_expectation.is_none());
    }

    if let Ok(mut snap) = SHARED.write() {
        *snap = SharedSnapshot::default();
    }
}

#[test]
fn tlc_finding_2_failed_seamless_prev_next_rollback_restores_cmd_epoch_without_lockout() {
    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.pqi_id = Some(1001);
    snap.cmd_epoch = 1;
    snap.resolved_epoch = 1;
    snap.settled_play_epoch = 1;
    snap.title = "Track T1".to_string();
    assert!(snap.is_playback_settled_for_queue_next());

    let saved = snap.clone();

    // Simulate Prev/Next bumping cmd_epoch=2 before failing StartOrQueuePlayback.
    snap.cmd_epoch = 2;
    snap.resolved_epoch = 0;
    snap.settled_play_epoch = 0;
    snap.pending_play_tracks = true;
    snap.transition_from_pqi = Some(1001);
    snap.title = "Track T2".to_string();
    assert!(!snap.is_playback_settled_for_queue_next());

    // Rollback must restore cmd_epoch alongside resolved_epoch & settled_play_epoch.
    snap.restore_from_prev_backup(saved);
    assert_eq!(snap.cmd_epoch, 1);
    assert_eq!(snap.resolved_epoch, 1);
    assert_eq!(snap.settled_play_epoch, 1);
    assert!(!snap.pending_play_tracks);
    assert_eq!(snap.transition_from_pqi, None);
    assert_eq!(snap.title, "Track T1");
    assert!(
        snap.is_playback_settled_for_queue_next(),
        "failed Prev/Next rollback must NOT permanently lock out Play Next"
    );
}

#[test]
fn tlc_finding_3_pre_epoch_rollback_clears_undispatched_user_queue_next_and_preserves_transition_pqi() {
    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Paused".to_string();
    snap.cmd_epoch = 2;
    snap.pqi_id = Some(1002);
    snap.transition_from_pqi = Some(1001);
    snap.pending_play_tracks = true;
    let t2 = AgentTrackInput {
        id: "t2".to_string(),
        catalog_id: Some("222".to_string()),
        kind: Some("song".to_string()),
        name: "Track T2".to_string(),
        artist_name: "Artist 2".to_string(),
        album_name: String::new(),
        duration_sec: 200.0,
        artwork_url: None,
        audio_traits: Vec::new(),
    };
    let q_track = AgentTrackInput {
        id: "q1".to_string(),
        catalog_id: Some("999".to_string()),
        kind: Some("song".to_string()),
        name: "Queued Q".to_string(),
        artist_name: "Artist Q".to_string(),
        album_name: String::new(),
        duration_sec: 180.0,
        artwork_url: None,
        audio_traits: Vec::new(),
    };
    snap.adam_id = Some("222".to_string());
    snap.queue_tracks = vec![t2.clone(), q_track.clone()];

    // Rolling back BEFORE bumping cmd_epoch=3 strips the undispatched phantom track Q cleanly.
    let empty_cache: HashMap<String, String> = HashMap::new();
    let removed = rollback_queue_next_from_shared_snapshot(&mut snap, 2, &[q_track], &empty_cache);
    assert_eq!(removed, 1);
    assert_eq!(snap.queue_tracks.len(), 1);
    assert_eq!(snap.queue_tracks[0].id, "t2");

    // Reloading while a prior transition is still unsettled must preserve transition_from_pqi=Some(1001).
    snap.transition_from_pqi = snap.transition_from_pqi.or(snap.pqi_id);
    assert_eq!(snap.transition_from_pqi, Some(1001));
}

#[test]
fn issue4_window_builder_always_starts_at_selected_index_zero_and_preserves_prefix() {
    let tracks: Vec<AgentTrackInput> = (0..10)
        .map(|i| {
            let id = format!("{}", 1000 + i);
            sample_track(&id, Some(&id), &format!("Track {i}"), "Artist")
        })
        .collect();

    for mode in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
        for safe_idx in 0..tracks.len() {
            let (win, rel) = slice_playback_window(&tracks, safe_idx);
            assert_eq!(win.len(), tracks.len(), "<= 120 tracks keeps full prefix window");
            assert_eq!(rel, safe_idx);
            let plan = plan_window_playback(win, rel, mode).expect("plan");
            assert_eq!(plan.loaded_prefix_offset, rel);
            assert_eq!(plan.loaded_initial_end_offset, tracks.len() - 1);
            match &plan.initial {
                PlannedPlaybackSegment::Store {
                    tracks: initial_tracks,
                    selected_index,
                } => {
                    assert_eq!(*selected_index, 0, "COM selectedTrackIndex must always be 0");
                    assert_eq!(initial_tracks[0].id, tracks[safe_idx].id);
                    assert_eq!(initial_tracks.len(), tracks.len() - safe_idx);
                }
                other => panic!("expected Store segment, got {other:?}"),
            }
        }
    }

    // Large playlist (> 120 tracks) bounds window to 120 while preserving selected track at index 0.
    let big: Vec<AgentTrackInput> = (0..200)
        .map(|i| {
            let id = format!("{}", 2000 + i);
            sample_track(&id, Some(&id), &format!("Big {i}"), "Artist")
        })
        .collect();
    let (win_mid, rel_mid) = slice_playback_window(&big, 100);
    assert_eq!(win_mid.len(), MAX_PLAYBACK_WINDOW);
    assert_eq!(rel_mid, PLAYBACK_WINDOW_PREFIX_LOOKBACK);
    assert_eq!(win_mid[rel_mid].id, big[100].id);
    let plan_mid = plan_window_playback(win_mid, rel_mid, RepeatMode::One).expect("plan_mid");
    assert_eq!(plan_mid.loaded_prefix_offset, rel_mid);
    assert!(matches!(
        plan_mid.initial,
        PlannedPlaybackSegment::Store { ref tracks, selected_index: 0 }
            if tracks[0].id == big[100].id && tracks.len() == MAX_PLAYBACK_WINDOW - rel_mid
    ));

    let (win_end, rel_end) = slice_playback_window(&big, 195);
    assert_eq!(win_end.len(), MAX_PLAYBACK_WINDOW);
    assert_eq!(win_end[rel_end].id, big[195].id);
    assert_eq!(win_end[0].id, big[80].id);
}

#[test]
fn issue4_repeat_all_appends_wrapped_prefix_without_duplicating_selected_track() {
    let c0 = sample_track("1000", Some("1000"), "C0", "A");
    let c1 = sample_track("1001", Some("1001"), "C1", "A");
    let c2 = sample_track("1002", Some("1002"), "C2", "A");
    let c3 = sample_track("1003", Some("1003"), "C3", "A");
    let l0 = sample_track("i.lib0", None, "L0", "B");
    let l1 = sample_track("i.lib1", None, "L1", "B");

    // 1. Pure catalog starting at index 2 -> initial [C2, C3], queue_later [Store([C0, C1])]
    let pure = vec![c0.clone(), c1.clone(), c2.clone(), c3.clone()];
    let plan_all = plan_window_playback(&pure, 2, RepeatMode::All).expect("plan_all");
    assert_eq!(plan_all.loaded_prefix_offset, 2);
    assert_eq!(plan_all.loaded_initial_end_offset, 3);
    assert_eq!(
        plan_all.initial,
        PlannedPlaybackSegment::Store {
            tracks: vec![c2.clone(), c3.clone()],
            selected_index: 0,
        }
    );
    assert_eq!(
        plan_all.queue_later,
        vec![PlannedPlaybackSegment::Store {
            tracks: vec![c0.clone(), c1.clone()],
            selected_index: 0,
        }]
    );

    // RepeatOff / RepeatOne do NOT append wrapped prefix
    assert!(plan_window_playback(&pure, 2, RepeatMode::Off)
        .unwrap()
        .queue_later
        .is_empty());
    assert!(plan_window_playback(&pure, 2, RepeatMode::One)
        .unwrap()
        .queue_later
        .is_empty());
    // rel == 0 under RepeatAll has no prefix to wrap
    assert!(plan_window_playback(&pure, 0, RepeatMode::All)
        .unwrap()
        .queue_later
        .is_empty());

    // 2. Mixed queue starting on uploaded track merges adjacent Store tail + wrapped Store prefix
    let mixed_lib = vec![c0.clone(), c1.clone(), l0.clone(), c2.clone()];
    let plan_mix_lib = plan_window_playback(&mixed_lib, 2, RepeatMode::All).expect("plan_mix_lib");
    assert!(plan_mix_lib.started_via_library_params);
    assert_eq!(
        plan_mix_lib.initial,
        PlannedPlaybackSegment::Library {
            tracks: vec![l0.clone()],
        }
    );
    assert_eq!(
        plan_mix_lib.queue_later,
        vec![PlannedPlaybackSegment::Store {
            tracks: vec![c2.clone(), c0.clone(), c1.clone()],
            selected_index: 0,
        }]
    );

    // 3. Mixed queue starting on catalog track inside middle preserves exact order & zero duplication
    let mixed_cat = vec![l0.clone(), c0.clone(), c1.clone(), l1.clone(), c2.clone()];
    let plan_mix_cat = plan_window_playback(&mixed_cat, 2, RepeatMode::All).expect("plan_mix_cat");
    assert!(!plan_mix_cat.started_via_library_params);
    assert_eq!(plan_mix_cat.loaded_prefix_offset, 2);
    assert_eq!(plan_mix_cat.loaded_initial_end_offset, 2);
    let mut all_ids = Vec::new();
    if let PlannedPlaybackSegment::Store { tracks, selected_index } = &plan_mix_cat.initial {
        assert_eq!(*selected_index, 0);
        all_ids.extend(tracks.iter().map(|t| t.id.as_str()));
    } else {
        panic!("expected Store initial segment");
    }
    for seg in &plan_mix_cat.queue_later {
        match seg {
            PlannedPlaybackSegment::Store { tracks, selected_index } => {
                assert_eq!(*selected_index, 0);
                all_ids.extend(tracks.iter().map(|t| t.id.as_str()));
            }
            PlannedPlaybackSegment::Library { tracks } => {
                all_ids.extend(tracks.iter().map(|t| t.id.as_str()));
            }
        }
    }
    assert_eq!(all_ids, vec!["1001", "i.lib1", "1002", "i.lib0", "1000"]);

    // 4. Direct Next while last-track RepeatAll wrapped prefix is still pending preserves full last_queue
    let plan_last = plan_window_playback(&pure, 3, RepeatMode::All).expect("plan_last");
    let pending = PendingQueueLater::new(42, plan_last.queue_later, false, Instant::now())
        .expect("pending wrap");
    let empty_cache = HashMap::new();
    let (q_next, idx_next) = resolve_direct_next_from_pending_queue(
        Some(&pending),
        &pure,
        3,
        &pure,
        Some("1003"),
        Some("1003"),
        None,
        &empty_cache,
    )
    .expect("direct next should wrap to index 0");
    assert_eq!(idx_next, 0);
    assert_eq!(q_next.len(), 4, "wrapping direct next must retain full last_queue");
    assert_eq!(q_next[0].id, "1000");
}

#[test]
fn issue4_redundant_post_play_repeat_mode_suppression_and_resync_matrix() {
    // Fresh / reconnected / post-stop session (`applied == None`) ALWAYS applies desired mode
    for desired in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
        assert!(
            should_send_repeat_mode_after_play(None, desired),
            "fresh session must apply {desired:?}"
        );
    }

    // Already applied matching mode -> suppress redundant post-play SetRepeatMode
    for mode in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
        assert!(
            !should_send_repeat_mode_after_play(Some(mode), mode),
            "redundant SetRepeatMode({mode:?}) must be suppressed after play"
        );
    }

    // Desired mode changed since last applied -> MUST send SetRepeatMode
    assert!(should_send_repeat_mode_after_play(
        Some(RepeatMode::Off),
        RepeatMode::One
    ));
    assert!(should_send_repeat_mode_after_play(
        Some(RepeatMode::All),
        RepeatMode::One
    ));
    assert!(should_send_repeat_mode_after_play(
        Some(RepeatMode::One),
        RepeatMode::Off
    ));
    assert!(should_send_repeat_mode_after_play(
        Some(RepeatMode::One),
        RepeatMode::All
    ));
}

#[test]
fn issue4_repeat_one_manual_next_and_prev_bypass_bare_skip_and_preserve_semantics() {
    let t0 = sample_track("1000", Some("1000"), "Song 0", "Artist");
    let t1 = sample_track("1001", Some("1001"), "Song 1", "Artist");
    let t2 = sample_track("1002", Some("1002"), "Song 2", "Artist");
    let q_next = sample_track("9001", Some("9001"), "Queued Next", "Artist Q");
    let queue = vec![t0.clone(), t1.clone(), t2.clone()];
    let empty_cache = HashMap::new();

    // 1. RepeatOne manual "next" on middle track -> ExplicitStart to t2 (NOT dead bare SkipNext)
    let r_mid = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        &queue,
        1,
        &queue,
        Some("1001"),
        None,
        Some("1001"),
        None,
        "Song 1",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_mid,
        ManualSkipRoute::ExplicitStart {
            window: queue.clone(),
            rel_selected: 2,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );
    if let ManualSkipRoute::ExplicitStart { window, rel_selected, .. } = &r_mid {
        let plan = plan_window_playback(window, *rel_selected, RepeatMode::One).unwrap();
        assert!(matches!(
            plan.initial,
            PlannedPlaybackSegment::Store { ref tracks, selected_index: 0 }
                if tracks[0].id == "1002"
        ));
    }

    // 2. RepeatOne manual "next" on last track wraps cleanly to index 0 (matching native_player.rs)
    let r_wrap = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        &queue,
        2,
        &queue,
        Some("1002"),
        None,
        Some("1002"),
        None,
        "Song 2",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_wrap,
        ManualSkipRoute::ExplicitStart {
            window: queue.clone(),
            rel_selected: 0,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );

    // 3. RepeatOne manual "next" on single-track queue replays index 0
    let single = vec![t0.clone()];
    let r_single = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        &single,
        0,
        &single,
        Some("1000"),
        None,
        Some("1000"),
        None,
        "Song 0",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_single,
        ManualSkipRoute::ExplicitStart {
            window: single.clone(),
            rel_selected: 0,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );

    // 4. RepeatOne manual "next" respects pending_user_queue_next track inserted after current
    let mut with_qn = queue.clone();
    insert_track_after_current_in_queue(&mut with_qn, q_next.clone(), Some(0), None);
    let r_qn = resolve_manual_next_route(
        RepeatMode::One,
        None,
        true,
        &with_qn,
        0,
        &with_qn,
        Some("1000"),
        None,
        Some("1000"),
        None,
        "Song 0",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_qn,
        ManualSkipRoute::ExplicitStart {
            window: with_qn.clone(),
            rel_selected: 1,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: true,
        }
    );
    // And verify rollback-before-epoch invariant: if explicit start fails, pre-rollback removes q_next cleanly
    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.cmd_epoch = 5;
    snap.resolved_epoch = 5;
    snap.settled_play_epoch = 5;
    snap.pqi_id = Some(500);
    snap.adam_id = Some("1000".to_string());
    snap.title = "Song 0".to_string();
    snap.artist = "Artist".to_string();
    snap.queue_tracks = with_qn;
    let removed = rollback_queue_next_from_shared_snapshot(
        &mut snap,
        5,
        std::slice::from_ref(&q_next),
        &empty_cache,
    );
    assert_eq!(removed, 1);
    let saved = snap.clone();
    snap.cmd_epoch = 6;
    snap.resolved_epoch = 0;
    snap.settled_play_epoch = 0;
    snap.pending_play_tracks = true;
    snap.transition_from_pqi = Some(500);
    snap.restore_from_prev_backup(saved);
    assert_eq!(snap.cmd_epoch, 5);
    assert_eq!(snap.queue_tracks.len(), 3, "failed RepeatOne next must leave no phantom Play Next");
    assert!(snap.is_playback_settled_for_queue_next());

    // 5. RepeatOff without pending_queue_later still uses NativeSkip
    assert_eq!(
        resolve_manual_next_route(
            RepeatMode::Off,
            None,
            false,
            &queue,
            1,
            &queue,
            Some("1001"),
            None,
            Some("1001"),
            None,
            "Song 1",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::NativeSkip
    );

    // 6. RepeatOne manual "prev": pos <= 3.0s explicitly retreats (and wraps 0 -> last); pos > 3.0s restarts via NativeSkip
    assert_eq!(
        resolve_manual_prev_route(
            RepeatMode::One,
            1.2,
            false,
            0,
            2,
            &queue,
            2,
            &queue,
            Some("1002"),
            None,
            Some("1002"),
            None,
            "Song 2",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::ExplicitStart {
            window: queue.clone(),
            rel_selected: 1,
            reason: "prev_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );
    assert_eq!(
        resolve_manual_prev_route(
            RepeatMode::One,
            0.5,
            false,
            0,
            2,
            &queue,
            0,
            &queue,
            Some("1000"),
            None,
            Some("1000"),
            None,
            "Song 0",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::ExplicitStart {
            window: queue.clone(),
            rel_selected: 2,
            reason: "prev_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );
    assert_eq!(
        resolve_manual_prev_route(
            RepeatMode::One,
            12.0,
            false,
            2,
            2,
            &queue,
            2,
            &queue,
            Some("1002"),
            None,
            Some("1002"),
            None,
            "Song 2",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::NativeSkip,
        "prev with pos > 3.0s under RepeatOne must restart current track at 0s as usual"
    );

    // 7. RepeatOff manual "prev": at loaded_queue_prefix_offset replays seamlessly; past prefix uses NativeSkip
    assert_eq!(
        resolve_manual_prev_route(
            RepeatMode::Off,
            1.0,
            false,
            2,
            2,
            &queue,
            2,
            &queue,
            Some("1002"),
            None,
            Some("1002"),
            None,
            "Song 2",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::ExplicitStart {
            window: queue.clone(),
            rel_selected: 1,
            reason: "prev_seamless_replay",
            adopt_pending_user_queue_next: false,
        }
    );
    assert_eq!(
        resolve_manual_prev_route(
            RepeatMode::Off,
            1.0,
            false,
            1,
            2,
            &queue,
            2,
            &queue,
            Some("1002"),
            None,
            Some("1002"),
            None,
            "Song 2",
            "Artist",
            &empty_cache,
        ),
        ManualSkipRoute::NativeSkip
    );

    // 8. Duplicate track in playlist respects hint_pos for both next and prev under RepeatOne
    let dup_q = vec![t0.clone(), t1.clone(), t0.clone(), t2.clone()];
    let r_dup_next = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        &dup_q,
        2,
        &dup_q,
        Some("1000"),
        None,
        Some("1000"),
        None,
        "Song 0",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_dup_next,
        ManualSkipRoute::ExplicitStart {
            window: dup_q.clone(),
            rel_selected: 3,
            reason: "next_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );
    let r_dup_prev = resolve_manual_prev_route(
        RepeatMode::One,
        1.0,
        false,
        2,
        3,
        &dup_q,
        2,
        &dup_q,
        Some("1000"),
        None,
        Some("1000"),
        None,
        "Song 0",
        "Artist",
        &empty_cache,
    );
    assert_eq!(
        r_dup_prev,
        ManualSkipRoute::ExplicitStart {
            window: dup_q,
            rel_selected: 1,
            reason: "prev_repeat_one",
            adopt_pending_user_queue_next: false,
        }
    );

    // 9. Large (>120) playlist under RepeatOne advances past window boundary & wraps full queue cleanly
    let big: Vec<AgentTrackInput> = (0..150)
        .map(|i| {
            let id = format!("{}", 3000 + i);
            sample_track(&id, Some(&id), &format!("Big {i}"), "Artist")
        })
        .collect();
    let (win_start_slice, _) = slice_playback_window(&big, 0);
    let r_big_cross = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        win_start_slice,
        119,
        &big,
        Some("3119"),
        None,
        Some("3119"),
        None,
        "Big 119",
        "Artist",
        &empty_cache,
    );
    match r_big_cross {
        ManualSkipRoute::ExplicitStart { window, rel_selected, .. } => {
            assert_eq!(window.len(), MAX_PLAYBACK_WINDOW);
            assert_eq!(window[rel_selected].id, "3120");
        }
        other => panic!("expected ExplicitStart crossing 120-track window, got {other:?}"),
    }
    let r_big_wrap = resolve_manual_next_route(
        RepeatMode::One,
        None,
        false,
        &big[30..150],
        119,
        &big,
        Some("3149"),
        None,
        Some("3149"),
        None,
        "Big 149",
        "Artist",
        &empty_cache,
    );
    match r_big_wrap {
        ManualSkipRoute::ExplicitStart { window, rel_selected, .. } => {
            assert_eq!(window.len(), MAX_PLAYBACK_WINDOW);
            assert_eq!(rel_selected, 0);
            assert_eq!(window[0].id, "3000");
        }
        other => panic!("expected ExplicitStart wrapping 149 -> 0, got {other:?}"),
    }
}

#[test]
fn tlc_finding_4_failed_explicit_skip_preserves_preflight_guards_and_blocks_late_outgoing_t1() {
    let mut preflight_snap = SharedSnapshot::default();
    preflight_snap.active = true;
    preflight_snap.status = "Paused".to_string();
    preflight_snap.adam_id = Some("2002".to_string());
    preflight_snap.requested_track_id = Some("2002".to_string());
    preflight_snap.title = "Track 2".to_string();
    preflight_snap.artist = "Artist".to_string();
    preflight_snap.pqi_id = Some(1);
    preflight_snap.cmd_epoch = 2;
    preflight_snap.resolved_epoch = 2;
    preflight_snap.settled_play_epoch = 0;
    preflight_snap.pending_play_tracks = true;
    preflight_snap.transition_from_pqi = Some(1);
    preflight_snap.pending_expectation = Some(PendingPlaybackExpectation::PlayTrack {
        cmd_epoch: 2,
        command_id: 5000,
        expected_adam_id: "2002".to_string(),
        expected_requested_id: "2002".to_string(),
        expected_library_item_id: None,
        expected_title: "Track 2".to_string(),
        expected_artist: "Artist".to_string(),
        sent_params_summary: "mode=store, selectedTrackIndex=0".to_string(),
        sent_at: Instant::now(),
    });
    let saved = preflight_snap.clone();

    let mut snap = preflight_snap;
    snap.cmd_epoch = 3;
    snap.cmd_in_flight = true;
    snap.requested_track_id = Some("2003".to_string());
    snap.title = "Track 3".to_string();
    snap.transition_from_pqi = snap.transition_from_pqi.or(snap.pqi_id);

    snap.restore_from_prev_backup(saved);

    assert_eq!(snap.cmd_epoch, 2);
    assert_eq!(snap.resolved_epoch, 2);
    assert_eq!(snap.settled_play_epoch, 0);
    assert!(!snap.cmd_in_flight);
    assert!(snap.pending_play_tracks);
    assert_eq!(snap.transition_from_pqi, Some(1));
    assert!(snap.pending_expectation.is_some());
    assert!(!snap.is_playback_settled_for_queue_next());

    let mut settled_snap = SharedSnapshot::default();
    settled_snap.active = true;
    settled_snap.status = "Playing".to_string();
    settled_snap.title = "Track 1".to_string();
    settled_snap.pqi_id = Some(1);
    settled_snap.cmd_epoch = 1;
    settled_snap.resolved_epoch = 0;
    settled_snap.settled_play_epoch = 1;
    settled_snap.pending_play_tracks = false;
    settled_snap.transition_from_pqi = None;
    let saved_settled = settled_snap.clone();

    let mut snap2 = settled_snap;
    snap2.cmd_epoch = 2;
    snap2.cmd_in_flight = true;
    snap2.pending_play_tracks = true;
    snap2.transition_from_pqi = Some(1);
    snap2.restore_from_prev_backup(saved_settled);

    assert_eq!(snap2.cmd_epoch, 1);
    assert_eq!(snap2.resolved_epoch, 1);
    assert_eq!(snap2.settled_play_epoch, 1);
    assert!(!snap2.pending_play_tracks);
    assert_eq!(snap2.transition_from_pqi, None);
    assert!(snap2.is_playback_settled_for_queue_next());
}

#[test]
fn live_shuffle_params_always_disable_agent_internal_shuffle_and_preserve_selected_index_zero() {
    let _guard = TEST_SHARED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_shuffle = get_desired_shuffle();
    set_desired_shuffle(true);

    let tracks = vec![
        sample_track("1001", Some("1001"), "Alpha", "Artist A"),
        sample_track("1002", Some("1002"), "Beta", "Artist B"),
        sample_track("1003", Some("1003"), "Gamma", "Artist C"),
    ];
    let store_params = build_store_start_params(&tracks, 0, "play");
    let sp = store_params
        .get("storeParams")
        .expect("storeParams dict must exist");
    assert_eq!(
        sp.get("shuffle").and_then(PlistValue::as_bool),
        Some(false),
        "storeParams must ALWAYS explicitly send shuffle=false even when DESIRED_SHUFFLE is true"
    );
    assert_eq!(
        sp.get("selectedTrackIndex").and_then(PlistValue::as_i64),
        Some(0),
        "storeParams must preserve selectedTrackIndex=0 for Issue #4 RepeatOne protection"
    );
    assert_eq!(
        store_params.get("action").and_then(PlistValue::as_str),
        Some("play")
    );

    let lib_desc = build_library_item_descriptor(
        "DBID:0x0011223344556677-PID:0x8899aabbccddeeff-PPID:0x0-PIPID:0x0-IKIND:eSong",
        Some("song"),
    );
    for action in ["play", "queueNext", "queueLater"] {
        let lp = build_library_playback_params(vec![lib_desc.clone()], action);
        let inner = lp.get("libraryParams").expect("libraryParams dict");
        assert_eq!(
            inner.get("shuffle").and_then(PlistValue::as_str),
            Some("off"),
            "libraryParams action={action} must ALWAYS send shuffle='off' even when DESIRED_SHUFFLE is true"
        );
    }

    set_desired_shuffle(prev_shuffle);
}

#[test]
fn live_shuffle_prepare_last_track_populates_all_other_tracks_with_selected_index_zero() {
    let tracks: Vec<AgentTrackInput> = (0..6)
        .map(|i| {
            sample_track(
                &format!("{}", 2000 + i),
                Some(&format!("{}", 2000 + i)),
                &format!("Track {i}"),
                "Artist",
            )
        })
        .collect();

    // Starting at the LAST track (index 5) with shuffle ON must keep Track 5 at active[0]
    // and place ALL 5 other tracks shuffled into active[1..], while saving unshuffled original_queue.
    let (active, orig, active_idx, shuf_active) =
        prepare_play_tracks_queue(tracks.clone(), 5, true, 0x5EED_1234_ABCD_0001);
    assert!(shuf_active);
    assert_eq!(active_idx, 0);
    assert_eq!(active.len(), 6);
    assert_eq!(active[0].id, "2005");
    assert_eq!(orig, tracks);

    let mut active_ids: Vec<&str> = active.iter().map(|t| t.id.as_str()).collect();
    active_ids.sort_unstable();
    assert_eq!(
        active_ids,
        vec!["2000", "2001", "2002", "2003", "2004", "2005"],
        "shuffled active queue must contain every track without loss or duplication"
    );

    // Planning playback window keeps selectedTrackIndex == 0 and sends all 5 shuffled tracks into Up Next!
    let (win, rel) = slice_playback_window(&active, active_idx);
    assert_eq!(rel, 0);
    let plan = plan_window_playback(win, rel, RepeatMode::Off).expect("plan");
    assert_eq!(plan.loaded_prefix_offset, 0);
    assert_eq!(plan.loaded_initial_end_offset, 5);
    match plan.initial {
        PlannedPlaybackSegment::Store {
            tracks: seg_tracks,
            selected_index,
        } => {
            assert_eq!(selected_index, 0);
            assert_eq!(seg_tracks.len(), 6);
            assert_eq!(seg_tracks[0].id, "2005");
        }
        other => panic!("expected Store initial segment, got {other:?}"),
    }
}

#[test]
fn live_shuffle_hot_enable_idempotent_and_hot_disable_restores_original_queue_and_offsets() {
    let tracks = vec![
        sample_track("3000", Some("3000"), "S0", "A"),
        sample_track("i.lib1", None, "U1", "A"),
        sample_track("3002", Some("3002"), "S2", "A"),
        sample_track("3003", Some("3003"), "S3", "A"),
        sample_track("i.lib4", None, "U4", "A"),
        sample_track("3005", Some("3005"), "S5", "A"),
    ];
    let mut full_queue = tracks.clone();
    let mut original_queue = tracks.clone();
    let mut shuffle_active = false;

    // 1. Hot-enable shuffle while playing the LAST track (index 5 = "3005")
    let t_on = apply_live_shuffle_toggle(
        true,
        &mut shuffle_active,
        &mut full_queue,
        &mut original_queue,
        5,
        0xCAFE_BABE_1234_5678,
        RepeatMode::Off,
    );
    assert!(t_on.changed);
    assert!(shuffle_active);
    assert_eq!(t_on.new_full_pos, 0);
    assert_eq!(t_on.rel_pos, 0);
    assert_eq!(t_on.loaded_prefix_offset, 0);
    assert_eq!(t_on.loaded_initial_end_offset, 0);
    assert_eq!(full_queue[0].id, "3005");
    assert_eq!(original_queue, tracks);

    // Every remaining track (both catalog & uploaded) must appear in `upcoming_runs` in exact order
    let mut planned_upcoming_ids = Vec::new();
    for seg in &t_on.upcoming_runs {
        match seg {
            PlannedPlaybackSegment::Store { tracks: st, .. } => {
                planned_upcoming_ids.extend(st.iter().map(|t| t.id.as_str()));
            }
            PlannedPlaybackSegment::Library { tracks: lt } => {
                planned_upcoming_ids.extend(lt.iter().map(|t| t.id.as_str()));
            }
        }
    }
    let expected_upcoming_ids: Vec<&str> = full_queue[1..].iter().map(|t| t.id.as_str()).collect();
    assert_eq!(planned_upcoming_ids, expected_upcoming_ids);

    // 2. Repeated hot-enable is idempotent (no double-shuffle)
    let snapshot_shuffled = full_queue.clone();
    let t_dup = apply_live_shuffle_toggle(
        true,
        &mut shuffle_active,
        &mut full_queue,
        &mut original_queue,
        0,
        0xDEAD_BEEF_9999_8888,
        RepeatMode::Off,
    );
    assert!(!t_dup.changed);
    assert_eq!(full_queue, snapshot_shuffled);
    assert_eq!(original_queue, tracks);

    // 3. Simulate jumping to index 3 inside the shuffled queue WITHOUT overwriting original_queue
    //    (matching `execute_worker_jump_queue_index`), then hot-disable shuffle!
    let jumped_id = full_queue[3].id.clone();
    let expected_orig_idx = tracks
        .iter()
        .position(|t| t.id == jumped_id)
        .expect("jumped track exists in original_queue");
    let t_off = apply_live_shuffle_toggle(
        false,
        &mut shuffle_active,
        &mut full_queue,
        &mut original_queue,
        3,
        0,
        RepeatMode::All,
    );
    assert!(t_off.changed);
    assert!(!shuffle_active);
    assert_eq!(full_queue, tracks, "hot-disable must restore exact original_queue");
    assert_eq!(original_queue, tracks);
    assert_eq!(t_off.new_full_pos, expected_orig_idx);
    assert_eq!(t_off.rel_pos, expected_orig_idx);
    assert_eq!(t_off.loaded_prefix_offset, expected_orig_idx);
    assert_eq!(t_off.loaded_initial_end_offset, expected_orig_idx);

    // With RepeatMode::All, `upcoming_runs` wraps cleanly: tail + prefix (total = len - 1)
    let mut off_upcoming_ids = Vec::new();
    for seg in &t_off.upcoming_runs {
        match seg {
            PlannedPlaybackSegment::Store { tracks: st, .. } => {
                off_upcoming_ids.extend(st.iter().map(|t| t.id.as_str()));
            }
            PlannedPlaybackSegment::Library { tracks: lt } => {
                off_upcoming_ids.extend(lt.iter().map(|t| t.id.as_str()));
            }
        }
    }
    let mut expected_wrap: Vec<&str> = tracks[expected_orig_idx + 1..]
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    expected_wrap.extend(tracks[..expected_orig_idx].iter().map(|t| t.id.as_str()));
    assert_eq!(off_upcoming_ids, expected_wrap);

    // If restored track isn't at index 0, `resolve_manual_prev_route` uses ExplicitStart cleanly
    // because `loaded_prefix_offset == rel_pos`!
    if expected_orig_idx > 0 {
        let empty_cache = HashMap::new();
        let prev_route = resolve_manual_prev_route(
            RepeatMode::All,
            1.0,
            false,
            t_off.loaded_prefix_offset,
            t_off.loaded_initial_end_offset,
            &t_off.window,
            t_off.rel_pos,
            &full_queue,
            Some(tracks[expected_orig_idx].effective_adam_id_str()),
            None,
            Some(tracks[expected_orig_idx].id.as_str()),
            None,
            &tracks[expected_orig_idx].name,
            &tracks[expected_orig_idx].artist_name,
            &empty_cache,
        );
        match prev_route {
            ManualSkipRoute::ExplicitStart {
                window,
                rel_selected,
                ..
            } => {
                assert_eq!(window[rel_selected].id, tracks[expected_orig_idx - 1].id);
            }
            other => panic!("expected ExplicitStart for restored prefix prev, got {other:?}"),
        }
    }
}

#[test]
fn live_shuffle_binary_verified_5034_5035_plists_and_upcoming_section_extraction() {
    // 1. DeletePlayQueueItems (5034) uses literal "[pqiID]" key with CFNumber (Int) values & skips 0
    let del = build_delete_play_queue_items_params(&[0, 101, 202, 303]);
    let arr = del
        .get("[pqiID]")
        .and_then(PlistValue::as_array)
        .expect("[pqiID] array");
    assert_eq!(
        arr,
        &[
            PlistValue::Int(101),
            PlistValue::Int(202),
            PlistValue::Int(303)
        ]
    );

    // 2. ClearPlayQueueSection (5035) uses "kind" + "virtualIndex"
    let clr = build_clear_play_queue_section_params("manual", 0);
    assert_eq!(clr.get("kind").and_then(PlistValue::as_str), Some("manual"));
    assert_eq!(clr.get("virtualIndex").and_then(PlistValue::as_i64), Some(0));

    // 3. PlayPlayQueueItem (5032) uses "pqiID" Int
    let play_item = build_play_play_queue_item_params(777);
    assert_eq!(
        play_item.get("pqiID").and_then(PlistValue::as_i64),
        Some(777)
    );

    // 4. `extract_upcoming_queue_clear_targets` excludes "history", "current", empty sections,
    //    and never includes `current_pqi_id` even if duplicated.
    let state_resp = PlistValue::dict([(
        "responseDict",
        PlistValue::dict([(
            "Sections",
            PlistValue::Array(vec![
                PlistValue::dict([
                    ("kind", PlistValue::String("history".to_string())),
                    ("virtualIndex", PlistValue::Int(0)),
                    (
                        "items",
                        PlistValue::Array(vec![PlistValue::dict([("pqiID", PlistValue::Int(1))])]),
                    ),
                ]),
                PlistValue::dict([
                    ("kind", PlistValue::String("current".to_string())),
                    ("virtualIndex", PlistValue::Int(0)),
                    (
                        "items",
                        PlistValue::Array(vec![PlistValue::dict([("pqiID", PlistValue::Int(10))])]),
                    ),
                ]),
                PlistValue::dict([
                    ("kind", PlistValue::String("manual".to_string())),
                    ("virtualIndex", PlistValue::Int(0)),
                    (
                        "items",
                        PlistValue::Array(vec![
                            PlistValue::dict([("pqiID", PlistValue::Int(10))]), // dup current -> skip!
                            PlistValue::dict([("pqiID", PlistValue::Int(11))]),
                            PlistValue::dict([("pqiID", PlistValue::Int(11))]), // dup -> skip!
                            PlistValue::dict([("pqiID", PlistValue::Int(12))]),
                        ]),
                    ),
                ]),
                PlistValue::dict([
                    ("kind", PlistValue::String("main".to_string())),
                    ("virtualIndex", PlistValue::Int(1)),
                    (
                        "items",
                        PlistValue::Array(vec![PlistValue::dict([("pqiID", PlistValue::Int(21))])]),
                    ),
                ]),
                PlistValue::dict([
                    ("kind", PlistValue::String("AutoPlay".to_string())),
                    ("virtualIndex", PlistValue::Int(2)),
                    ("items", PlistValue::Array(vec![])),
                ]),
            ]),
        )]),
    )]);

    let targets = extract_upcoming_queue_clear_targets(&state_resp);
    assert_eq!(
        targets,
        vec![
            UpcomingQueueClearTarget {
                kind: "manual".to_string(),
                virtual_index: 0,
                pqi_ids: vec![11, 12],
            },
            UpcomingQueueClearTarget {
                kind: "main".to_string(),
                virtual_index: 1,
                pqi_ids: vec![21],
            },
        ]
    );
}

#[test]
fn live_shuffle_pending_upcoming_replace_waits_for_settlement_and_supports_immediate_next() {
    let tracks = vec![
        sample_track("4000", Some("4000"), "T0", "A"),
        sample_track("4001", Some("4001"), "T1", "A"),
        sample_track("4002", Some("4002"), "T2", "A"),
    ];
    let now = Instant::now();
    let runs = vec![PlannedPlaybackSegment::Store {
        tracks: vec![tracks[2].clone(), tracks[1].clone()],
        selected_index: 0,
    }];
    let pending = PendingUpcomingQueueReplace {
        cmd_epoch: 5,
        runs: runs.clone(),
        armed_at: now,
    };

    // Unsettled preflight snapshot -> Wait
    let mut snap = SharedSnapshot::default();
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.cmd_epoch = 5;
    snap.resolved_epoch = 5;
    snap.settled_play_epoch = 0;
    snap.pending_play_tracks = true;
    snap.pqi_id = Some(99);
    snap.title = "T0".to_string();
    assert_eq!(pending.evaluate(&snap, now), PendingQueueLaterAction::Wait);

    // Settled for cmd_epoch 5 -> DispatchNext
    snap.pending_play_tracks = false;
    snap.settled_play_epoch = 5;
    assert_eq!(
        pending.evaluate(&snap, now),
        PendingQueueLaterAction::DispatchNext
    );

    // Epoch changed or Stopped -> Discard
    snap.cmd_epoch = 6;
    assert_eq!(pending.evaluate(&snap, now), PendingQueueLaterAction::Discard);
    snap.cmd_epoch = 5;
    snap.status = "Stopped".to_string();
    assert_eq!(pending.evaluate(&snap, now), PendingQueueLaterAction::Discard);

    // Externally-started session (`cmd_epoch == 0`, `settled_play_epoch == 1`) also dispatches!
    let ext_pending = PendingUpcomingQueueReplace {
        cmd_epoch: 0,
        runs: runs.clone(),
        armed_at: now,
    };
    let mut ext_snap = SharedSnapshot::default();
    ext_snap.active = true;
    ext_snap.status = "Playing".to_string();
    ext_snap.cmd_epoch = 0;
    ext_snap.settled_play_epoch = 1;
    ext_snap.pqi_id = Some(50);
    ext_snap.title = "External Track".to_string();
    assert_eq!(
        ext_pending.evaluate(&ext_snap, now),
        PendingQueueLaterAction::DispatchNext
    );
    let ext_later = PendingQueueLater::new_for_live_replace(0, runs.clone(), false, now)
        .expect("external live replace queue");
    assert_eq!(
        ext_later.evaluate(&ext_snap, Some(0), now),
        PendingQueueLaterAction::DispatchNext
    );

    // Clicking "next" while `PendingUpcomingQueueReplace` is armed uses ExplicitStart on shuffled next
    let shuffled = vec![tracks[0].clone(), tracks[2].clone(), tracks[1].clone()];
    let synth = PendingQueueLater::new_for_live_replace(5, runs, false, now).expect("synth");
    let empty_cache = HashMap::new();
    let route = resolve_manual_next_route(
        RepeatMode::Off,
        Some(&synth),
        false,
        &shuffled,
        0,
        &shuffled,
        Some("4000"),
        None,
        Some("4000"),
        None,
        "T0",
        "A",
        &empty_cache,
    );
    match route {
        ManualSkipRoute::ExplicitStart {
            window,
            rel_selected,
            ..
        } => {
            assert_eq!(window[rel_selected].id, "4002");
        }
        other => panic!("expected ExplicitStart to shuffled next T2, got {other:?}"),
    }
}

#[test]
fn lost_connection_stops_and_keeps_the_playhead_for_resume() {
    let mut snap = SharedSnapshot::default();
    snap.connected = true;
    snap.active = true;
    snap.status = "Playing".to_string();
    snap.title = "Song".to_string();
    snap.duration_sec = 200.0;
    snap.queue_tracks = vec![sample_track("4000", Some("4000"), "Song", "A")];
    snap.anchor_pos_sec = 30.0;
    snap.anchor_instant = Instant::now().checked_sub(Duration::from_secs(12));
    snap.mark_connection_lost();

    let pos = snap.current_position_sec();
    assert!((41.9..60.0).contains(&pos), "resumes where it stopped, got {pos}");
    assert_eq!(snap.anchor_instant, None);
    let state = snap.to_smtc_state();
    assert!(!state.active);
    assert_eq!(state.status, "Stopped");
    assert_eq!(state.backend_mode, "");
    assert_eq!(snap.title, "Song");
    assert_eq!(snap.queue_tracks.len(), 1);
}

/// Songs opened from an album page carry its disc and track number beside Apple's own qualities.
#[test]
fn marks_of_the_app_do_not_keep_a_song_from_being_asked_for_in_lossless() {
    let sent = |traits: &[&str]| {
        let mut t = sample_track("1", Some("1"), "Song", "Artist");
        t.audio_traits = traits.iter().map(|s| s.to_string()).collect();
        let PlistValue::Dict(mut item) = build_store_item_plist(&t) else { panic!() };
        let Some(PlistValue::Dict(mut attrs)) = item.remove("attributes") else { panic!() };
        let Some(PlistValue::Array(list)) = attrs.remove("audioTraits") else { panic!() };
        list.into_iter()
            .map(|v| match v {
                PlistValue::String(s) => s,
                _ => panic!(),
            })
            .collect::<Vec<_>>()
    };
    let unknown = sent(&[]);
    assert!(unknown.iter().any(|s| s == "hi-res-lossless"));
    assert_eq!(sent(&["explicit", "disc:1", "track-no:4"]), unknown);
    assert_eq!(sent(&["disc:1", "lossless", "track-no:4"]), ["lossless", "lossy-stereo"]);
}
