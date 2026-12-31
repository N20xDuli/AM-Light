// Unit Tests (Offline, Pure-Rust, Zero Network Flakiness)
use super::*;

#[test]
fn test_qq_cookie_multi_format_and_gtk() {
    // Standard browser cookie with QQ login
    let auth = parse_qq_cookie_auth(
        "Cookie: pgv_pvid=1; uin=o012345678; euin=7eoP7e4koi4qNn**; p_skey=abc123; qm_keyst=Q_H_L_5XYZ999; foo=bar",
    );
    assert_eq!(auth.uin, "12345678");
    assert_eq!(auth.keyst, "Q_H_L_5XYZ999");
    assert_eq!(auth.encrypt_uin, "7eoP7e4koi4qNn**");
    assert_eq!(auth.p_skey, "abc123");
    assert_eq!(auth.login_type, 2);
    assert!(auth.has_auth());
    assert_eq!(auth.g_tk, compute_qq_gtk("Q_H_L_5XYZ999"));
    assert_eq!(compute_qq_gtk(""), 5381);

    // WeChat cookie format (`wxuin` + `qqmusic_key` + DevTools tab format)
    let wx = parse_qq_cookie_auth(
        "wxuin\t1152921504606846976\t.qq.com\nqqmusic_key\tW_X_6ABC888\t.qq.com",
    );
    assert_eq!(wx.uin, "1152921504606846976");
    assert_eq!(wx.keyst, "W_X_6ABC888");
    assert_eq!(wx.login_type, 1);
    assert!(wx.has_auth());

    // Backwards-compatible tuple helper
    let (u, k) = parse_qq_cookie_fields("uin=o0998877; qm_keyst=Q_H_L_DEMO");
    assert_eq!(u, "998877");
    assert_eq!(k, "Q_H_L_DEMO");

    // Reject unrelated text
    assert!(normalize_qq_cookie("hello=world; foo=bar").is_empty());
}

#[test]
fn test_qq_cover_pmid_sanitization_and_html_em_strip() {
    assert_eq!(
        qq_album_cover("003RMaRI1iFoYd_1").as_deref(),
        Some("https://y.gtimg.cn/music/photo_new/T002R500x500M000003RMaRI1iFoYd.jpg")
    );
    assert_eq!(qq_album_cover("000MkMni19ClKG"), None);
    assert_eq!(qq_album_cover("000MkMni19ClKG_2"), None);
    assert_eq!(
        qq_artist_avatar(
            "0025NhlN2yWrP4",
            Some("http://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.webp")
        )
        .as_deref(),
        Some("https://y.gtimg.cn/music/photo_new/T001R300x300M0000025NhlN2yWrP4.jpg")
    );
    assert_eq!(
        strip_html_em_tags("<em>晴天</em> &amp; <em>周杰伦</em>&#39;s Live<br/>2026"),
        "晴天 & 周杰伦's Live 2026"
    );
}

#[test]
fn test_vkey_batch_priority_fallback_mirrors_and_trial() {
    let resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "expiration": 80400,
                "sip": [
                    "http://aqqmusic.tc.qq.com/",
                    "http://ws.stream.qqmusic.qq.com/"
                ],
                "midurlinfo": [
                    {"filename": "AI00002Test.flac", "purl": "", "result": 104003},
                    {"filename": "Q000002Test.flac", "purl": "", "result": 104003},
                    {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=AAA", "result": 0},
                    {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=BBB", "result": 0}
                ]
            }
        }
    });
    let stream = parse_qq_vkey_batch_response(
        &resp,
        QQQuality::HiRes.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick highest available F000 FLAC");
    assert_eq!(stream.file_ext, "flac");
    assert_eq!(stream.codec, "flac");
    assert_eq!(stream.nominal_bitrate_kbps, 960);
    assert!(!stream.is_trial);
    assert_eq!(
        stream.url,
        "https://aqqmusic.tc.qq.com/F000002Test.flac?vkey=AAA"
    );
    assert_eq!(
        stream.fallback_urls,
        vec!["https://ws.stream.qqmusic.qq.com/F000002Test.flac?vkey=AAA".to_string()]
    );
    assert_eq!(stream.expires_at_unix, Some(1_700_080_400));

    // Encrypted QMC filename MUST be rejected; RS02 trial MUST be flagged `is_trial = true`
    let enc_and_trial = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["http://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "F0M0002Test.mflac", "purl": "F0M0002Test.mflac?vkey=ENC", "result": 0},
                    {"filename": "RS02002Test.mp3", "purl": "RS02002Test.mp3?vkey=TRY", "result": 0, "trybegin": 1000, "tryend": 31000}
                ]
            }
        }
    });
    let trial_stream = parse_qq_vkey_batch_response(&enc_and_trial, &[], None, 1_700_000_000)
        .expect("should fall through encrypted file to trial");
    assert!(trial_stream.is_trial);
    assert_eq!(trial_stream.trial_start_ms, Some(1000));
    assert_eq!(trial_stream.trial_end_ms, Some(31000));
    assert!(trial_stream.quality_label.contains("试听"));
}

#[test]
fn test_lyric_base64_trans_roma_and_slash_cleanup() {
    let lrc = "[00:01.00]Hello World\n[00:05.00]Second Line\n";
    let trans = "[00:01.00]你好世界\n[00:05.00]//\n";
    let roma = "[00:01.00]he lo wo rld\n[00:05.00]se kond la in\n";

    let payload = json!({
        "lyr": {
            "code": 0,
            "data": {
                "lyric": general_purpose::STANDARD.encode(lrc),
                "trans": general_purpose::STANDARD.encode(trans),
                "roma": general_purpose::STANDARD.encode(roma)
            }
        }
    });
    let parsed = parse_qq_lyric_payload(&payload).expect("parse base64 qq lyric");
    assert_eq!(parsed.source_name, "QQ 音乐歌词 (LRC + 翻译)");
    assert_eq!(parsed.lines.len(), 2);
    assert_eq!(parsed.lines[0].translation.as_deref(), Some("你好世界"));
    // Line 2 had `//` placeholder -> stripped cleanly so translation is None
    assert_eq!(parsed.lines[1].translation, None);

    // When `trans` is only `//`, fall back to `roma`
    let roma_only_payload = json!({
        "lyr": {
            "code": 0,
            "data": {
                "lyric": general_purpose::STANDARD.encode(lrc),
                "trans": general_purpose::STANDARD.encode("[00:01.00]//\n"),
                "roma": general_purpose::STANDARD.encode(roma)
            }
        }
    });
    let parsed_roma =
        parse_qq_lyric_payload(&roma_only_payload).expect("parse roma fallback lyric");
    assert_eq!(parsed_roma.source_name, "QQ 音乐歌词 (LRC + 音译)");
    assert_eq!(parsed_roma.lines[0].translation, None);
    assert_eq!(
        parsed_roma.lines[0].romaji.as_deref(),
        Some("he lo wo rld")
    );
}

#[test]
fn test_recent_plays_parser_and_artist_release_categorization() {
    let recent_json = json!({
        "recent": {
            "code": 0,
            "data": {
                "songList": [
                    {
                        "playTime": 1_710_000_000u64,
                        "playCount": 7,
                        "songInfo": {
                            "mid": "001SongA",
                            "name": "Song A",
                            "singer": [{"name": "Artist A"}],
                            "album": {"mid": "002AlbA", "name": "Album A"},
                            "interval": 210
                        }
                    },
                    {
                        "playTime": 1_710_000_000u64,
                        "songInfo": {
                            "mid": "001SongA",
                            "name": "Song A Duplicate",
                            "singer": [{"name": "Artist A"}],
                            "album": {"mid": "002AlbA", "name": "Album A"},
                            "interval": 210
                        }
                    }
                ]
            }
        }
    });
    let entries = parse_qq_recent_plays_response(&recent_json, 10);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].track.id, "qq:001SongA");
    assert_eq!(entries[0].played_at_unix, Some(1_710_000_000));
    assert_eq!(entries[0].play_count, Some(7));
    assert_eq!(entries[0].subtitle_badge.as_deref(), Some("播放 7 次"));

    let sample_albums = vec![
        (
            QQCard {
                id: "a1".into(),
                kind: "qq-album".into(),
                title: "床边故事".into(),
                ..Default::default()
            },
            "录音室专辑".to_string(),
        ),
        (
            QQCard {
                id: "a2".into(),
                kind: "qq-album".into(),
                title: "说好不哭".into(),
                ..Default::default()
            },
            "Single".to_string(),
        ),
        (
            QQCard {
                id: "a3".into(),
                kind: "qq-album".into(),
                title: "地表最强演唱会 Live".into(),
                ..Default::default()
            },
            "Live".to_string(),
        ),
        (
            QQCard {
                id: "a4".into(),
                kind: "qq-album".into(),
                title: "不能说的秘密 电影原声带".into(),
                ..Default::default()
            },
            "原声带".to_string(),
        ),
    ];
    let sections = categorize_qq_artist_releases(&sample_albums);
    assert_eq!(sections.len(), 4);
    assert_eq!(sections[0].key, "full-albums");
    assert_eq!(sections[1].key, "singles-eps");
    assert_eq!(sections[2].key, "live-albums");
    assert_eq!(sections[3].key, "compilations");
}

#[test]
fn test_vkey_batch_never_mislabels_sparse_midurlinfo_and_handles_hires() {
    // Server omitted AI00/Q000/F000 slots and only returned index 0 = M800 MP3
    let sparse = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["http://aqqmusic.tc.qq.com/"],
                "midurlinfo": [
                    {"filename": "M800002Test.mp3", "purl": "M800002Test.mp3?vkey=MP3OK", "result": 0}
                ]
            }
        }
    });
    let stream = parse_qq_vkey_batch_response(
        &sparse,
        QQQuality::HiRes.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should match M800 accurately");
    assert_eq!(stream.file_ext, "mp3");
    assert_eq!(stream.codec, "mp3");
    assert_eq!(stream.nominal_bitrate_kbps, 320);
    assert_eq!(stream.quality_label, "HQ 320k MP3");

    // Master AI00 plaintext master selected first when available
    let master = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "AI00002Test.flac", "purl": "AI00002Test.flac?vkey=MASTER", "result": 0},
                    {"filename": "F000002Test.flac", "purl": "F000002Test.flac?vkey=SQ", "result": 0}
                ]
            }
        }
    });
    let master_stream = parse_qq_vkey_batch_response(
        &master,
        QQQuality::Master.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick AI00 master");
    assert_eq!(master_stream.file_ext, "flac");
    assert_eq!(master_stream.nominal_bitrate_kbps, 2304);
    assert_eq!(master_stream.quality_label, "臻品母带 FLAC");
    assert!(!master_stream.is_trial);

    // Hi-Res RS01.flac MUST be recognized as full non-trial Hi-Res FLAC
    let hires_rs01 = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "RS01002Test.flac", "purl": "RS01002Test.flac?vkey=HIRES", "result": 0}
                ]
            }
        }
    });
    let hi_stream = parse_qq_vkey_batch_response(
        &hires_rs01,
        QQQuality::HiRes.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick RS01 Hi-Res flac");
    assert_eq!(hi_stream.file_ext, "flac");
    assert_eq!(hi_stream.nominal_bitrate_kbps, 1920);
    assert_eq!(hi_stream.quality_label, "Hi-Res FLAC");
    assert!(!hi_stream.is_trial);

    // Atmos2 (Q000.flac) and Atmos51 (Q001.flac)
    let atmos2 = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "Q000002Test.flac", "purl": "Q000002Test.flac?vkey=ATMOS2", "result": 0}
                ]
            }
        }
    });
    let a2_stream = parse_qq_vkey_batch_response(
        &atmos2,
        QQQuality::Atmos2.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick Q000 atmos2");
    assert_eq!(a2_stream.quality_label, "臻品全景声 FLAC");
    assert!(!a2_stream.is_trial);

    let atmos51 = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "Q001002Test.flac", "purl": "Q001002Test.flac?vkey=ATMOS51", "result": 0}
                ]
            }
        }
    });
    let a51_stream = parse_qq_vkey_batch_response(
        &atmos51,
        QQQuality::Atmos51.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick Q001 atmos51");
    assert_eq!(a51_stream.quality_label, "臻品音质 2.0 FLAC");
    assert!(!a51_stream.is_trial);

    // RS02.mp3 remains flagged as trial
    let rs02_trial = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "RS02002Test.mp3", "purl": "RS02002Test.mp3?vkey=TRY", "result": 0}
                ]
            }
        }
    });
    let tr_stream = parse_qq_vkey_batch_response(
        &rs02_trial,
        QQQuality::HiRes.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should pick RS02 trial");
    assert!(tr_stream.is_trial);
}

#[test]
fn test_vip_summary_and_write_song_type_normalization() {
    let svip_v2 = json!({
        "data": {
            "v_vip_info": [{"super_vip": 1, "vip_level": 8}]
        }
    });
    let (is_vip, lvl, lbl) = parse_vip_summary(&svip_v2, &Value::Null, "12345");
    assert!(is_vip);
    assert_eq!(lvl, 8);
    assert_eq!(lbl, "超级会员 SVIP Lv.8");

    let login_fb = json!({"data": {"vip": 1, "level": 3}});
    let (is_vip2, _, lbl2) = parse_vip_summary(&Value::Null, &login_fb, "12345");
    assert!(is_vip2);
    assert_eq!(lbl2, "绿钻会员 VIP");

    let (is_vip3, _, _) = parse_vip_summary(&Value::Null, &Value::Null, "12345");
    assert!(!is_vip3);

    assert_eq!(normalize_qq_write_song_type(0), 0);
    assert_eq!(normalize_qq_write_song_type(1), 0);
    assert_eq!(normalize_qq_write_song_type(5), 5);
    assert_eq!(normalize_qq_write_song_type(111), 111);
    assert_eq!(normalize_qq_write_song_type(99), 1);
}

#[test]
fn test_modern_song_parser_hires_traits_and_em_stripping() {
    let node = json!({
        "mid": "002TestHiRes",
        "name": "<em>夜曲</em>",
        "singer": [{"name": "<em>周杰伦</em>"}],
        "album": {"mid": "003RMaRI1iFoYd", "pmid": "003RMaRI1iFoYd_1", "name": "<em>十一月的萧邦</em>"},
        "file": {"media_mid": "009RealMedia", "size_hires": 0, "size_new": [12345678, 0, 0]},
        "pay": {"pay_play": 1},
        "interval": 226
    });
    let tr = parse_qq_song_modern(&node, None).expect("parse modern song");
    assert_eq!(tr.id, "qq:002TestHiRes");
    assert_eq!(tr.catalog_id.as_deref(), Some("009RealMedia"));
    assert_eq!(tr.name, "夜曲");
    assert_eq!(tr.artist_name, "周杰伦");
    assert_eq!(tr.album_name, "十一月的萧邦");
    assert!(tr.audio_traits.iter().any(|t| t == "hi-res-lossless"));
    assert!(tr.audio_traits.iter().any(|t| t == "vip"));
}

#[test]
fn test_vkey_batch_prefers_full_lower_tier_over_higher_tier_trial() {
    let resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {
                        "filename": "F000002Test.flac",
                        "purl": "RS02002Test.mp3?vkey=TRIAL",
                        "result": 0,
                        "trybegin": 0,
                        "tryend": 30000
                    },
                    {
                        "filename": "M500002Test.mp3",
                        "purl": "M500002Test.mp3?vkey=FULL128",
                        "result": 0
                    }
                ]
            }
        }
    });
    let stream = parse_qq_vkey_batch_response(
        &resp,
        QQQuality::Flac.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("full M500 must beat trial RS02 in same batch");
    assert!(!stream.is_trial);
    assert_eq!(stream.file_ext, "mp3");
    assert_eq!(stream.nominal_bitrate_kbps, 128);
    assert!(stream.url.contains("vkey=FULL128"));

    // When only a trial stream exists across the batch, return `best_trial`
    let trial_only = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {
                        "filename": "RS02002Test.mp3",
                        "purl": "RS02002Test.mp3?vkey=TRIAL_ONLY",
                        "result": 0,
                        "trybegin": 1000,
                        "tryend": 31000
                    }
                ]
            }
        }
    });
    let fallback_trial = parse_qq_vkey_batch_response(
        &trial_only,
        QQQuality::Flac.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("should return best_trial when no full tier exists");
    assert!(fallback_trial.is_trial);
    assert_eq!(fallback_trial.file_ext, "mp3");
    assert_eq!(fallback_trial.trial_end_ms, Some(31000));
}

#[test]
fn test_stream_cookie_stripped_cdn_allowlisted_and_multiline_cookie_normalized() {
    let multiline = "uin=o0123456\r\nqm_keyst=Q_H_L_SECRET\nfoo=bar";
    let resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": [
                    "http://127.0.0.1:8080/",
                    "http://192.168.1.9/",
                    "https://evil.example.com/",
                    "http://aqqmusic.tc.qq.com/"
                ],
                "midurlinfo": [
                    {"filename": "M500002Test.mp3", "purl": "M500002Test.mp3?vkey=OK", "result": 0}
                ]
            }
        }
    });
    let stream = parse_qq_vkey_batch_response(
        &resp,
        QQQuality::Mp3_128.fallback_chain(),
        Some(multiline),
        1_700_000_000,
    )
    .expect("should keep official QQ mirror and strip untrusted SIPs");
    assert_eq!(stream.cookie, None, "QQ stream must never carry session cookie");
    assert_eq!(stream.url, "https://aqqmusic.tc.qq.com/M500002Test.mp3?vkey=OK");
    assert_eq!(
        stream.fallback_urls,
        vec!["https://ws.stream.qqmusic.qq.com/M500002Test.mp3?vkey=OK".to_string()]
    );

    // Untrusted absolute or protocol-relative `purl` must be rejected
    for bad_purl in [
        "http://127.0.0.1/evil.mp3",
        "https://evil.example.com/evil.mp3",
        "//evil.example.com/evil.mp3",
        "file:///C:/Windows/win.ini",
    ] {
        let bad_resp = json!({
            "req_0": {
                "code": 0,
                "data": {
                    "sip": ["https://ws.stream.qqmusic.qq.com/"],
                    "midurlinfo": [{"filename": "M500002Test.mp3", "purl": bad_purl, "result": 0}]
                }
            }
        });
        assert!(
            parse_qq_vkey_batch_response(&bad_resp, &[], None, 0).is_none(),
            "must reject untrusted purl: {bad_purl}"
        );
    }

    // Multi-line pasted cookie normalizes cleanly into a valid single-line HTTP header
    let hdr = safe_qq_cookie_header(Some(multiline)).expect("normalized header");
    assert!(!hdr.contains('\n') && !hdr.contains('\r'));
    assert!(reqwest::header::HeaderValue::from_str(&hdr).is_ok());
}

#[test]
fn test_vkey_purl_derives_actual_ext_codec_and_label_on_downgrade() {
    // Requested F000 FLAC, server downgraded to RS02 MP3 trial clip
    let downgraded_trial = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [{
                    "filename": "F000002Test.flac",
                    "purl": "RS02002Test.mp3?vkey=TRYMP3",
                    "trybegin": 0,
                    "tryend": 30000
                }]
            }
        }
    });
    let s = parse_qq_vkey_batch_response(
        &downgraded_trial,
        QQQuality::Flac.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("downgraded trial parsed");
    assert!(s.is_trial);
    assert_eq!(s.file_ext, "mp3");
    assert_eq!(s.codec, "mp3");
    assert_eq!(s.nominal_bitrate_kbps, 128);
    assert!(!s.quality_label.contains("FLAC"));
    assert!(s.quality_label.contains("MP3"));

    // Requested AI00 FLAC, server returned C400 M4A
    let downgraded_m4a = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [{
                    "filename": "AI00002Test.flac",
                    "purl": "amobile.music.tc.qq.com/C400002Test.m4a?vkey=M4AOK"
                }]
            }
        }
    });
    let s2 = parse_qq_vkey_batch_response(
        &downgraded_m4a,
        QQQuality::HiRes.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("downgraded m4a parsed");
    assert!(!s2.is_trial);
    assert_eq!(s2.file_ext, "m4a");
    assert_eq!(s2.codec, "aac");
    assert_eq!(s2.nominal_bitrate_kbps, 96);
    assert!(!s2.quality_label.contains("FLAC"));
}

#[test]
fn test_resolve_qq_stream_pipeline_does_not_short_circuit_on_trial() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");

    let trial_stream = ResolvedAudioStream {
        url: "https://ws.stream.qqmusic.qq.com/RS02001.mp3?vkey=T".to_string(),
        file_ext: "mp3".to_string(),
        nominal_bitrate_kbps: 128,
        is_trial: true,
        ..Default::default()
    };
    let full_stream = ResolvedAudioStream {
        url: "https://ws.stream.qqmusic.qq.com/F000REAL.flac?vkey=F".to_string(),
        file_ext: "flac".to_string(),
        nominal_bitrate_kbps: 960,
        is_trial: false,
        ..Default::default()
    };

    // Step 1 returns trial; Step 3 hydrates real media_mid & song_type and finds full FLAC -> must return full!
    let ts = trial_stream.clone();
    let fs = full_stream.clone();
    let picked = rt
        .block_on(resolve_qq_stream_pipeline(
            true,
            "songMidA",
            move |mm, st| {
                let t = ts.clone();
                let f = fs.clone();
                async move {
                    if mm == "realMediaMidB" && st == 111 {
                        Some(f)
                    } else {
                        Some(t)
                    }
                }
            },
            |_mm, _st| async { None },
            || async { Some(("realMediaMidB".to_string(), 111)) },
            |_st| async { None },
        ))
        .expect("should resolve full stream after media_mid + song_type hydration");
    assert!(!picked.is_trial);
    assert_eq!(picked.url, full_stream.url);

    // When no step finds a full stream, return `best_trial_fallback`
    let ts2 = trial_stream.clone();
    let fallback = rt
        .block_on(resolve_qq_stream_pipeline(
            true,
            "songMidA",
            move |_mm, _st| {
                let t = ts2.clone();
                async move { Some(t) }
            },
            |_mm, _st| async { None },
            || async { None },
            |_st| async { None },
        ))
        .expect("should fall back to trial when no full stream exists");
    assert!(fallback.is_trial);
    assert_eq!(fallback.url, trial_stream.url);
}

#[test]
fn test_qq_cookie_last_wins_and_wechat_wxuin_precedence() {
    let dup = parse_qq_cookie_auth("uin=12345; qm_keyst=OLD_EXPIRED; qm_keyst=NEW_VALID");
    assert_eq!(dup.keyst, "NEW_VALID");
    assert!(dup.normalized_cookie.contains("qm_keyst=NEW_VALID"));
    assert!(!dup.normalized_cookie.contains("OLD_EXPIRED"));

    let wx = parse_qq_cookie_auth(
        "o_cookie=999888777; tmeLoginType=1; wxuin=1152921504606846976; qm_keyst=W_X_TOKEN",
    );
    assert_eq!(wx.uin, "1152921504606846976");
    assert_eq!(wx.login_type, 1);
    assert!(wx.has_auth());
}

#[test]
fn test_verify_account_profile_failures_and_auth_confirmation() {
    let authed = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
    let public_only = parse_qq_cookie_auth("uin=123456");

    // Offline / transport failures MUST return Err (never logged_in: true)
    assert!(evaluate_qq_account_profile(
        &authed,
        Err("network timeout".to_string()),
        Err("network timeout".to_string()),
    )
    .is_err());

    // musicu transport error with public legacy response cannot claim logged_in: true
    assert!(evaluate_qq_account_profile(
        &authed,
        Err("dns failure".to_string()),
        Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicUser"}}})),
    )
    .is_err());

    // Public-only uin (no qm_keyst) MUST report logged_in: false
    let pub_prof = evaluate_qq_account_profile(
        &public_only,
        Ok(json!({
            "code": 0,
            "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "PublicNick"}}}}
        })),
        Ok(json!({"code": 0, "data": {"creator": {"nick": "PublicNick"}}})),
    )
    .expect("public profile Ok");
    assert!(!pub_prof.logged_in);

    // Expired/bogus qm_keyst (`vip_login.code == 1000`) MUST report logged_in: false
    let expired_prof = evaluate_qq_account_profile(
        &authed,
        Ok(json!({
            "code": 0,
            "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice"}}}},
            "vip_login": {"code": 1000}
        })),
        Ok(json!({"code": 1000})),
    )
    .expect("expired profile Ok");
    assert!(!expired_prof.logged_in);
    assert!(!expired_prof.is_vip);

    // Confirmed authenticated response reports logged_in: true
    let ok_prof = evaluate_qq_account_profile(
        &authed,
        Ok(json!({
            "code": 0,
            "header": {"code": 0, "data": {"Info": {"BaseInfo": {"Name": "Alice", "EncryptedUin": "e123"}}}},
            "vip_v2": {"code": 0, "data": {"v_vip_info": [{"vip": 1, "vip_level": 6}]}},
            "vip_login": {"code": 0, "data": {"vip": 1, "uin": 123456}}
        })),
        Ok(json!({"code": 0})),
    )
    .expect("confirmed auth Ok");
    assert!(ok_prof.logged_in);
    assert!(ok_prof.is_vip);
    assert_eq!(ok_prof.nickname, "Alice");
}

#[test]
fn test_offset_pagination_advances_by_raw_len_not_added() {
    use std::sync::{Arc, Mutex};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");

    let make_tr = |idx: usize| AgentTrackInput {
        id: format!("qq:MID{idx:04}"),
        name: format!("Track {idx}"),
        ..Default::default()
    };

    // Page 1: server caps page size at 50 (< 100) and 2 entries were unparseable -> raw_count=50, tracks=48
    let first_page = QqPlaylistPage {
        tracks: (0..48).map(make_tr).collect(),
        total_song_num: Some(120),
        raw_count: 50,
    };
    let requested_offsets: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
    let req_clone = requested_offsets.clone();

    let all = rt.block_on(paginate_qq_offset_pages_with_fetcher(
        first_page,
        300,
        16,
        move |offset| {
            let log = req_clone.clone();
            async move {
                log.lock().unwrap().push(offset);
                match offset {
                    50 => Ok(QqPlaylistPage {
                        tracks: (50..100).map(make_tr).collect(),
                        total_song_num: Some(120),
                        raw_count: 50,
                    }),
                    100 => Ok(QqPlaylistPage {
                        tracks: (100..120).map(make_tr).collect(),
                        total_song_num: Some(120),
                        raw_count: 20,
                    }),
                    _ => Ok(QqPlaylistPage::default()),
                }
            }
        },
    ));

    assert_eq!(*requested_offsets.lock().unwrap(), vec![50, 100]);
    assert_eq!(all.len(), 118);
}

#[test]
fn test_strip_html_em_tags_preserves_angle_bracketed_titles() {
    assert_eq!(strip_html_em_tags("&lt;你的名字。&gt;"), "<你的名字。>");
    assert_eq!(
        strip_html_em_tags("<em>&lt;你的名字。&gt;</em> 主题曲"),
        "<你的名字。> 主题曲"
    );
    assert_eq!(strip_html_em_tags("<你的名字。>"), "<你的名字。>");
    assert_eq!(
        strip_html_em_tags("<em>晴天</em> &amp;lt;Live&amp;gt;"),
        "晴天 &lt;Live&gt;"
    );
}

#[test]
fn test_user_playlists_includes_liked_when_legacy_mymusic_id_is_zero() {
    let auth = parse_qq_cookie_auth("uin=123456; qm_keyst=Q_H_L_TOKEN");
    let legacy = json!({
        "data": {
            "mymusic": [{ "id": 0, "num0": 25 }]
        }
    });
    let musicu = json!({
        "created": {
            "data": {
                "v_playlist": [
                    { "dirId": 201, "tid": "0", "dirName": "我喜欢" },
                    { "dirId": 1, "tid": "8888", "dirName": "通勤歌单", "songNum": 12 }
                ]
            }
        }
    });
    let (cards, _) = build_user_playlists_initial(&auth, &musicu, &legacy);
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].title, "我喜欢 (QQ音乐)");
    assert_eq!(cards[0].kind, "qq-liked");
    assert_eq!(cards[0].id, "201");
    assert_eq!(cards[0].item_count, Some(25));
    assert_eq!(cards[1].id, "8888");
}

#[test]
fn test_cookie_token_prefix_beats_stale_wechat_markers_and_additional_keys() {
    // Active QQ key (`Q_H_L_`) MUST force QQ login (tmeLoginType=2, QQ uin precedence)
    // even when stale WeChat browser cookies (`wxuin`, `wxopenid`, `wxrefresh_token`, `wxunionid`, `login_type=1`) exist.
    let qq_over_stale_wx = parse_qq_cookie_auth(
        "wxuin=1152921504606846976; wxopenid=ox_stale; wxrefresh_token=rt_stale; wxunionid=un_stale; login_type=1; uin=o088776655; qm_keyst=Q_H_L_ACTIVE_QQ; qqmusic_key=stale_old",
    );
    assert_eq!(qq_over_stale_wx.login_type, 2);
    assert_eq!(qq_over_stale_wx.uin, "88776655");
    assert_eq!(qq_over_stale_wx.keyst, "Q_H_L_ACTIVE_QQ");
    assert!(qq_over_stale_wx
        .normalized_cookie
        .contains("qm_keyst=Q_H_L_ACTIVE_QQ"));
    assert!(qq_over_stale_wx
        .normalized_cookie
        .contains("qqmusic_key=Q_H_L_ACTIVE_QQ"));
    assert!(!qq_over_stale_wx.normalized_cookie.contains("stale_old"));
    assert!(qq_over_stale_wx.normalized_cookie.contains("login_type=2"));

    // Active WeChat key (`W_X_`) MUST force WeChat login (tmeLoginType=1, wxuin precedence)
    let wx_over_stale_qq = parse_qq_cookie_auth(
        "uin=o0123456; login_type=2; wxuin=1152921504606846976; qqmusic_key=W_X_ACTIVE_WX; qm_keyst=",
    );
    assert_eq!(wx_over_stale_qq.login_type, 1);
    assert_eq!(wx_over_stale_qq.uin, "1152921504606846976");
    assert_eq!(wx_over_stale_qq.keyst, "W_X_ACTIVE_WX");
    assert!(wx_over_stale_qq
        .normalized_cookie
        .contains("qm_keyst=W_X_ACTIVE_WX"));
    assert!(wx_over_stale_qq
        .normalized_cookie
        .contains("qqmusic_key=W_X_ACTIVE_WX"));

    // Additional valid keys (`musicid`, `str_musicid`, `qqmusic_uin`, `musickey`, `psrf_qqaccess_token`)
    let from_musicid = parse_qq_cookie_auth(
        "musicid=99887766; musickey=Q_H_L_FROM_LOGIN; psrf_qqaccess_token=TOK123",
    );
    assert_eq!(from_musicid.uin, "99887766");
    assert_eq!(from_musicid.keyst, "Q_H_L_FROM_LOGIN");
    assert_eq!(from_musicid.login_type, 2);
    assert!(from_musicid.has_auth());
    assert!(from_musicid.normalized_cookie.contains("uin=99887766"));
    assert!(from_musicid
        .normalized_cookie
        .contains("psrf_qqaccess_token=TOK123"));

    let from_str_musicid =
        parse_qq_cookie_auth("str_musicid=1152921504606846977; musickey=W_X_FROM_API");
    assert_eq!(from_str_musicid.uin, "1152921504606846977");
    assert_eq!(from_str_musicid.login_type, 1);

    let from_qqmusic_uin =
        parse_qq_cookie_auth("qqmusic_uin=o00776655; qqmusic_key=Q_H_L_KEY2");
    assert_eq!(from_qqmusic_uin.uin, "776655");
    assert_eq!(from_qqmusic_uin.keyst, "Q_H_L_KEY2");

    // Non-digit `euin` fallback preserved instead of wiping `uin` to empty / "0"
    let euin_only = parse_qq_cookie_auth("uin=0; euin=7eoP7e4koi4qNn**; qm_keyst=Q_H_L_EUIN");
    assert_eq!(euin_only.uin, "7eoP7e4koi4qNn**");
    assert_eq!(euin_only.encrypt_uin, "7eoP7e4koi4qNn**");
    assert!(euin_only.has_auth());
}

#[test]
fn test_inspect_qq_cookie_and_verify_rejects_missing_keyst() {
    // Typical `document.cookie` paste: has `uin` & `euin`, missing HttpOnly `qm_keyst`/`qqmusic_key`
    let doc_cookie = "pgv_pvid=123; uin=o012345678; euin=7eoP7e4koi4qNn**; ts_uid=999";
    let diag = inspect_qq_cookie(doc_cookie);
    assert_eq!(
        diag,
        QQCookieDiag {
            has_uin: true,
            has_keyst: false,
            is_wechat: false,
        }
    );

    let wx_full = inspect_qq_cookie("wxuin=1152921504606846976; qm_keyst=W_X_OK");
    assert_eq!(
        wx_full,
        QQCookieDiag {
            has_uin: true,
            has_keyst: true,
            is_wechat: true,
        }
    );

    let empty = inspect_qq_cookie("   ");
    assert_eq!(empty, QQCookieDiag::default());

    // `verify_account_profile` MUST return `logged_in: false` immediately when `qm_keyst` is absent
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let prof = rt
        .block_on(verify_account_profile(doc_cookie))
        .expect("missing keyst returns Ok(logged_in=false)");
    assert!(!prof.logged_in);
    assert!(prof.message.contains("qm_keyst"));
}

#[test]
fn test_web_comm_payload_and_song_type_forwarding() {
    let auth = parse_qq_cookie_auth("uin=12345678; qm_keyst=Q_H_L_WEB");
    let comm = build_qq_web_comm(&auth, 24, "9876543210");
    assert_eq!(comm["ct"], 24);
    assert_eq!(comm["cv"], 0);
    assert_eq!(comm["format"], "json");
    assert_eq!(comm["platform"], "yqq");
    assert_eq!(comm["tmeAppID"], "qqmusic");
    assert_eq!(comm["guid"], "9876543210");
    assert_eq!(comm["uin"], "12345678");
    assert_eq!(comm["qq"], "12345678");
    assert_eq!(comm["authst"], "Q_H_L_WEB");
    assert_eq!(comm["tmeLoginType"], 2);
    // Must NEVER contain Android Lite fields
    assert!(comm.get("os_ver").is_none());
    assert!(comm.get("phonetype").is_none());
    assert_ne!(comm["tmeAppID"], "qqmusiclight");

    let alt_comm = build_qq_web_comm(&auth, 19, "9876543210");
    assert_eq!(alt_comm["ct"], 19);
    assert_eq!(alt_comm["platform"], "yqq");

    // Verify `song_type` forwarding in batched & default Stage 4 payloads
    let chain = QQQuality::Mp3_128.fallback_chain();
    let batch = build_vkey_batch_payload(
        "music.vkey.GetVkey",
        "UrlGetVkey",
        "001SongMid",
        "002MediaMid",
        111,
        chain,
        "12345678",
        "9876543210",
    );
    let songtypes = batch
        .pointer("/req_0/param/songtype")
        .and_then(Value::as_array)
        .expect("songtype array");
    assert_eq!(songtypes.len(), chain.len());
    assert!(songtypes.iter().all(|v| v.as_i64() == Some(111)));

    let stage4 = build_vkey_default_payload("001SongMid", 5, "12345678", "9876543210");
    assert_eq!(stage4.pointer("/req_0/param/songtype/0"), Some(&json!(5)));

    // Verify Stage 4 receives hydrated `song_type` inside `resolve_qq_stream_pipeline`
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let observed_stage4_type = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(-1));
    let obs_clone = observed_stage4_type.clone();
    let _ = rt.block_on(resolve_qq_stream_pipeline(
        true,
        "001SongMid",
        |_mm, _st| async { None },
        |_mm, _st| async { None },
        || async { Some(("001SongMid".to_string(), 5)) },
        move |st| {
            let c = obs_clone.clone();
            async move {
                c.store(st, std::sync::atomic::Ordering::SeqCst);
                None
            }
        },
    ));
    assert_eq!(
        observed_stage4_type.load(std::sync::atomic::Ordering::SeqCst),
        5
    );
}

#[test]
fn test_vkey_c600_o600_o800_parsing_and_tryend_semantics() {
    // C600 192k M4A
    let c600_resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "C600002Test.m4a", "purl": "C600002Test.m4a?vkey=C600OK", "result": 0}
                ]
            }
        }
    });
    let s_c600 = parse_qq_vkey_batch_response(
        &c600_resp,
        QQQuality::M4a.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("C600 parsed");
    assert_eq!(s_c600.file_ext, "m4a");
    assert_eq!(s_c600.codec, "aac");
    assert_eq!(s_c600.nominal_bitrate_kbps, 192);
    assert_eq!(s_c600.quality_label, "M4A 192k");
    assert!(!s_c600.is_trial);

    // O800 320k OGG
    let o800_resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "O800002Test.ogg", "purl": "O800002Test.ogg?vkey=O800OK", "result": 0}
                ]
            }
        }
    });
    let s_o800 = parse_qq_vkey_batch_response(
        &o800_resp,
        QQQuality::Mp3_320.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("O800 parsed");
    assert_eq!(s_o800.file_ext, "ogg");
    assert_eq!(s_o800.codec, "ogg");
    assert_eq!(s_o800.nominal_bitrate_kbps, 320);
    assert_eq!(s_o800.quality_label, "HQ 320k OGG");
    assert!(!s_o800.is_trial);

    // O600 192k OGG
    let o600_resp = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {"filename": "O600002Test.ogg", "purl": "O600002Test.ogg?vkey=O600OK", "result": 0}
                ]
            }
        }
    });
    let s_o600 = parse_qq_vkey_batch_response(
        &o600_resp,
        QQQuality::Mp3_128.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("O600 parsed");
    assert_eq!(s_o600.file_ext, "ogg");
    assert_eq!(s_o600.codec, "ogg");
    assert_eq!(s_o600.nominal_bitrate_kbps, 192);
    assert_eq!(s_o600.quality_label, "标准 192k OGG");
    assert!(!s_o600.is_trial);

    // Full FLAC track carrying chorus preview metadata (`trybegin`/`tryend > 0`) WITHOUT RS02/trial
    // stream marker MUST NOT be misclassified as a trial clip!
    let full_with_tryend = json!({
        "req_0": {
            "code": 0,
            "data": {
                "sip": ["https://ws.stream.qqmusic.qq.com/"],
                "midurlinfo": [
                    {
                        "filename": "F000002Test.flac",
                        "purl": "F000002Test.flac?vkey=FULL_VIP",
                        "result": 0,
                        "trybegin": 45000,
                        "tryend": 75000
                    }
                ]
            }
        }
    });
    let s_full = parse_qq_vkey_batch_response(
        &full_with_tryend,
        QQQuality::Flac.fallback_chain(),
        None,
        1_700_000_000,
    )
    .expect("full FLAC with tryend metadata parsed");
    assert!(!s_full.is_trial);
    assert_eq!(s_full.trial_start_ms, None);
    assert_eq!(s_full.trial_end_ms, None);
    assert!(!s_full.quality_label.contains("试听"));
}

#[test]
fn test_stream_failure_diagnostic_messages_are_distinct_and_truthful() {
    let valid_ck = "uin=123456; qm_keyst=Q_H_L_VALID";
    let valid_auth = parse_qq_cookie_auth(valid_ck);
    let no_key_ck = "uin=123456; euin=7eoP**";
    let no_key_auth = parse_qq_cookie_auth(no_key_ck);

    // 1. No cookie configured
    let mut diag_guest = QQVkeyAttemptDiag::default();
    diag_guest.record_vkey_response("s1", "001", &json!({"req_0": {"code": 1000, "data": {"midurlinfo": []}}}));
    let msg_guest = format_qq_stream_failure_message(None, &QQCookieAuth::default(), &diag_guest);
    assert!(msg_guest.contains("扫码登录") && msg_guest.contains("Cookie"));

    // 2. Cookie present but missing qm_keyst (`document.cookie`)
    let msg_missing_key = format_qq_stream_failure_message(Some(no_key_ck), &no_key_auth, &diag_guest);
    assert!(msg_missing_key.contains("document.cookie") && msg_missing_key.contains("qm_keyst"));

    // 3. Expired session (`code == 1000`)
    let mut diag_expired = QQVkeyAttemptDiag::default();
    diag_expired.record_vkey_response("s1", "001", &json!({"req_0": {"code": 1000, "data": {"midurlinfo": []}}}));
    let msg_expired = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_expired);
    assert!(msg_expired.contains("过期") || msg_expired.contains("失效"));
    assert!(msg_expired.contains("1000"));

    // 4a. Valid cookie, encrypted-only rejected
    let mut diag_enc = QQVkeyAttemptDiag::default();
    diag_enc.record_vkey_response(
        "s1",
        "001",
        &json!({"req_0": {"code": 0, "data": {"midurlinfo": [{"filename": "F0M0001.mflac", "purl": "F0M0001.mflac?vkey=X", "result": 0}]}}}),
    );
    let msg_enc = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_enc);
    assert!(msg_enc.contains("加密") && msg_enc.contains("明文"));

    // 4b. Valid cookie, `result == 104003`
    let mut diag_104003 = QQVkeyAttemptDiag::default();
    diag_104003.record_vkey_response(
        "s1",
        "001",
        &json!({"req_0": {"code": 0, "data": {"midurlinfo": [{"filename": "F000001.flac", "purl": "", "result": 104003}]}}}),
    );
    let msg_104003 = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_104003);
    assert!(msg_104003.contains("104003") && msg_104003.contains("明文"));

    // 5a. Gateway `104009`
    let mut diag_gw = QQVkeyAttemptDiag::default();
    diag_gw.record_vkey_response(
        "s1",
        "001",
        &json!({"req_0": {"code": 104009, "data": {"retcode": 104009, "midurlinfo": []}}}),
    );
    let msg_gw = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_gw);
    assert!(msg_gw.contains("104009") && msg_gw.contains("网关"));

    // 5b. Pure transport failure
    let mut diag_net = QQVkeyAttemptDiag::default();
    diag_net.record_transport_error("s1", "001", "connection timed out".to_string());
    let msg_net = format_qq_stream_failure_message(Some(valid_ck), &valid_auth, &diag_net);
    assert!(msg_net.contains("网络") && msg_net.contains("connection timed out"));

    // Verify all key buckets are distinct
    let unique: HashSet<&str> = [
        msg_guest.as_str(),
        msg_missing_key.as_str(),
        msg_expired.as_str(),
        msg_enc.as_str(),
        msg_104003.as_str(),
        msg_gw.as_str(),
        msg_net.as_str(),
    ]
    .into_iter()
    .collect();
    assert_eq!(unique.len(), 7);
}

#[test]
fn test_qq_qr_ptqrtoken_ptuicb_oauth_code_and_wechat_parsers() {
    // hash33(qrsig) seeded at 0 — hand-checked scalar vector + 128-char hex qrsig vector
    assert_eq!(compute_qq_ptqrtoken(""), 0);
    assert_eq!(compute_qq_ptqrtoken("abc"), ((97u64 * 33 + 98) * 33 + 99) & 0x7fff_ffff);
    assert_eq!(
        compute_qq_ptqrtoken("2ff8f72c970ec75b6bf9f0b472f88a73f3c10b4dbaddc436c035d897e1300943016191883116bb8009cfe386ed8a4d68921b79081095aa8b693ed828b2b829e1"),
        1473292627
    );

    // ptuiCB parsing across all QR login states (66/67/65/68/0)
    let cb66 = parse_ptui_cb("ptuiCB('66','0','','0','二维码未失效。', '')").expect("cb66");
    assert_eq!(cb66.code, "66");
    assert_eq!(cb66.message, "二维码未失效。");

    let cb67 = parse_ptui_cb("ptuiCB('67','0','','0','二维码认证中。', '')").expect("cb67");
    assert_eq!(cb67.code, "67");

    let cb65 = parse_ptui_cb("ptuiCB('65','0','','0','二维码已失效。', '')").expect("cb65");
    assert_eq!(cb65.code, "65");

    let cb0 = parse_ptui_cb(
        "ptuiCB('0','0','https://ssl.ptlogin2.graph.qq.com/check_sig?pttype=1&uin=12345','0','登录成功！', 'Alice, \\'Pro\\'')",
    )
    .expect("cb0");
    assert_eq!(cb0.code, "0");
    assert_eq!(
        cb0.jump_url,
        "https://ssl.ptlogin2.graph.qq.com/check_sig?pttype=1&uin=12345"
    );
    assert_eq!(cb0.nickname, "Alice, 'Pro'");

    // OAuth2 `code` extraction from redirect Location, fragment, and HTML/JS body
    assert_eq!(
        extract_qq_oauth_code(
            "https://y.qq.com/portal/wx_redirect.html?login_type=1&surl=https%3A%2F%2Fy.qq.com%2F&code=A1B2C3D4E5F6&state=state"
        )
        .as_deref(),
        Some("A1B2C3D4E5F6")
    );
    assert_eq!(
        extract_qq_oauth_code(
            "<script>location.href='https://y.qq.com/portal/wx_redirect.html?login_type=1&code=XYZ987654&state=state';</script>"
        )
        .as_deref(),
        Some("XYZ987654")
    );
    assert_eq!(extract_qq_oauth_code("https://y.qq.com/portal/wx_redirect.html?code="), None);

    // Auth redirect allowlist rejects untrusted domains, raw IPs, and non-HTTP schemes
    assert!(sanitize_qq_auth_url("https://ssl.ptlogin2.graph.qq.com/check_sig?a=1").is_some());
    assert!(sanitize_qq_auth_url("http://ptlogin2.graph.qq.com/check_sig?a=1")
        .is_some_and(|u| u.starts_with("https://")));
    assert!(sanitize_qq_auth_url("https://evil.example.com/steal").is_none());
    assert!(sanitize_qq_auth_url("https://127.0.0.1/check_sig").is_none());

    // WeChat QR HTML uuid + long-poll script parser
    let wx_html = r#"<img class="qrcode" src="/connect/qrcode/0313jLg90Q5m1w3L" />"#;
    assert_eq!(
        parse_wx_qrconnect_uuid(wx_html).as_deref(),
        Some("0313jLg90Q5m1w3L")
    );
    assert_eq!(
        parse_wx_qr_poll_script("window.wx_errcode=408;window.wx_code='';"),
        Some((408, String::new()))
    );
    assert_eq!(
        parse_wx_qr_poll_script("window.wx_errcode=404;window.wx_code='';"),
        Some((404, String::new()))
    );
    assert_eq!(
        parse_wx_qr_poll_script("window.wx_errcode=405;window.wx_code='041WxCode999';"),
        Some((405, "041WxCode999".to_string()))
    );

    // Login exchange cookie assembly for QQ & WeChat
    let (qq_ck, qq_nick) = build_qq_login_cookie_from_exchange(
        QQQrLoginMode::QQ,
        &[],
        &json!({
            "str_musicid": "55667788",
            "musickey": "Q_H_L_EXCHANGE_OK",
            "encryptUin": "7eoP7e4k**",
            "nick": "QQUser"
        }),
    );
    assert_eq!(qq_nick.as_deref(), Some("QQUser"));
    let qq_parsed = parse_qq_cookie_auth(&qq_ck);
    assert!(qq_parsed.has_auth());
    assert_eq!(qq_parsed.uin, "55667788");
    assert_eq!(qq_parsed.login_type, 2);
    assert!(qq_ck.contains("qm_keyst=Q_H_L_EXCHANGE_OK"));
    assert!(qq_ck.contains("qqmusic_key=Q_H_L_EXCHANGE_OK"));

    let (wx_ck, wx_nick) = build_qq_login_cookie_from_exchange(
        QQQrLoginMode::WeChat,
        &[],
        &json!({
            "str_musicid": "1152921504606846976",
            "musickey": "W_X_EXCHANGE_OK",
            "encryptUin": "oK6k**",
            "openid": "ox_id",
            "unionid": "un_id",
            "nick": "WeChatUser"
        }),
    );
    assert_eq!(wx_nick.as_deref(), Some("WeChatUser"));
    let wx_parsed = parse_qq_cookie_auth(&wx_ck);
    assert!(wx_parsed.has_auth());
    assert_eq!(wx_parsed.uin, "1152921504606846976");
    assert_eq!(wx_parsed.login_type, 1);
}

#[test]
fn test_qq_gtk_pair_across_qq_wechat_and_skey_cookies() {
    // QQ web cookie carrying BOTH `p_skey` and `qm_keyst`
    let qq_both = parse_qq_cookie_auth(
        "uin=o012345678; p_skey=PSKEY_VAL_1; skey=@SKEY_OLD; qm_keyst=Q_H_L_MODERN_9",
    );
    let (leg_qq, new_qq) = compute_qq_gtk_pair(&qq_both);
    assert_eq!(leg_qq, compute_qq_gtk("PSKEY_VAL_1"));
    assert_eq!(new_qq, compute_qq_gtk("Q_H_L_MODERN_9"));
    assert_ne!(leg_qq, new_qq);

    // WeChat / QR login cookie WITHOUT `p_skey`/`skey`: BOTH tokens must derive from `qqmusic_key`/`qm_keyst`
    let wx_only = parse_qq_cookie_auth(
        "wxuin=o1152921504606846976; qqmusic_key=W_X_QR_TOKEN; p_skey=deleted",
    );
    assert_eq!(wx_only.uin, "1152921504606846976");
    assert!(wx_only.p_skey.is_empty());
    let (leg_wx, new_wx) = compute_qq_gtk_pair(&wx_only);
    assert_eq!(leg_wx, compute_qq_gtk("W_X_QR_TOKEN"));
    assert_eq!(new_wx, compute_qq_gtk("W_X_QR_TOKEN"));

    // Cookie with only `skey` fallback
    let skey_only = parse_qq_cookie_auth("uin=10086; skey=@abcDEF123");
    let (leg_s, new_s) = compute_qq_gtk_pair(&skey_only);
    assert_eq!(leg_s, compute_qq_gtk("@abcDEF123"));
    assert_eq!(new_s, compute_qq_gtk("@abcDEF123"));
}

#[test]
fn test_qq_playlist_write_payloads_and_dir_id_resolution_cache() {
    let qq_auth = parse_qq_cookie_auth(
        "uin=o088776655; p_skey=PSKEY_DEMO; qm_keyst=Q_H_L_DEMO_WRITE",
    );
    let (legacy_gtk, new_gtk) = compute_qq_gtk_pair(&qq_auth);

    // 1. `musicu.fcg` PlaylistDetailWrite payload with numeric songId + songMid + songType
    let refs = vec![
        QQWriteSongRef {
            song_id: 102065756,
            song_mid: "0039MnYb0qxYhV".to_string(),
            song_type: 13,
        },
        QQWriteSongRef {
            song_id: 500001234,
            song_mid: String::new(),
            song_type: 0,
        },
    ];
    let add_payload = build_qq_playlist_write_musicu_payload(12, 8812345678, &refs, true);
    assert_eq!(
        add_payload.pointer("/op/module"),
        Some(&json!("music.musicasset.PlaylistDetailWrite"))
    );
    assert_eq!(add_payload.pointer("/op/method"), Some(&json!("AddSonglist")));
    assert_eq!(add_payload.pointer("/op/param/dirId"), Some(&json!(12)));
    assert_eq!(add_payload.pointer("/op/param/tid"), Some(&json!(8812345678u64)));
    assert_eq!(add_payload.pointer("/op/param/bFmtUtf8"), Some(&json!(true)));
    assert_eq!(
        add_payload.pointer("/op/param/v_songInfo/0/songId"),
        Some(&json!(102065756u64))
    );
    assert_eq!(
        add_payload.pointer("/op/param/v_songInfo/0/songType"),
        Some(&json!(0))
    );
    assert_eq!(
        add_payload.pointer("/op/param/v_songInfo/0/songMid"),
        Some(&json!("0039MnYb0qxYhV"))
    );
    assert_eq!(
        add_payload.pointer("/op/param/v_songInfo/1/songId"),
        Some(&json!(500001234u64))
    );

    let del_payload = build_qq_playlist_write_musicu_payload(201, 0, &refs, false);
    assert_eq!(del_payload.pointer("/op/method"), Some(&json!("DelSonglist")));

    // 2. Legacy `fcg_music_add2songdir.fcg` form payload (songmid + typelist=13 + formsender=4 + utf8=1)
    let add_form = build_qq_add2songdir_form(&qq_auth, 12, &refs, legacy_gtk, new_gtk)
        .expect("add2songdir form");
    let add_map: HashMap<&str, String> = add_form.into_iter().collect();
    assert_eq!(add_map.get("dirid").map(String::as_str), Some("12"));
    assert_eq!(add_map.get("midlist").map(String::as_str), Some("0039MnYb0qxYhV"));
    assert_eq!(add_map.get("typelist").map(String::as_str), Some("13"));
    assert_eq!(add_map.get("formsender").map(String::as_str), Some("4"));
    assert_eq!(add_map.get("utf8").map(String::as_str), Some("1"));
    assert_eq!(add_map.get("g_tk").map(String::as_str), Some(legacy_gtk.to_string().as_str()));
    assert_eq!(
        add_map.get("g_tk_new_20200303").map(String::as_str),
        Some(new_gtk.to_string().as_str())
    );

    // 3. Legacy `fcg_music_delbatchsong.fcg` form payload (numeric songIds + types=3)
    let del_form = build_qq_delbatchsong_form(&qq_auth, 201, &refs, legacy_gtk, new_gtk)
        .expect("delbatchsong form");
    let del_map: HashMap<&str, String> = del_form.into_iter().collect();
    assert_eq!(del_map.get("dirid").map(String::as_str), Some("201"));
    assert_eq!(
        del_map.get("ids").map(String::as_str),
        Some("102065756,500001234")
    );
    assert_eq!(del_map.get("types").map(String::as_str), Some("3,3"));

    // 4. `tid -> dirId` & read-only collected playlist extraction + resolution
    let musicu_pl = json!({
        "created": {
            "data": {
                "v_playlist": [
                    { "dirId": 201, "tid": "9000000201", "dirName": "我喜欢" },
                    { "dirId": 7, "tid": "9000000777", "dirName": "深夜单曲循环" }
                ]
            }
        },
        "faved": {
            "data": {
                "v_list": [
                    { "tid": "9000009999", "name": "别人创建的歌单" }
                ]
            }
        }
    });
    let legacy_pl = json!({
        "data": {
            "mymusic": [{ "id": 9000000201u64, "num0": 42 }],
            "mydiss": {
                "list": [{ "dissid": 9000000888u64, "dirid": 9 }]
            }
        }
    });
    record_user_playlist_dir_mappings("88776655", &musicu_pl, &legacy_pl);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    // Calling with `dir_id = 0, tid = 9000000777` (exact app_ui.rs call shape) resolves `dirId = 7`!
    let (d1, t1) = rt
        .block_on(resolve_writable_playlist_target(0, 9000000777, &qq_auth))
        .expect("resolve created playlist dirId");
    assert_eq!((d1, t1), (7, 9000000777));

    // Calling with `dir_id = 0, tid = 9000000201` (Liked Songs tid) resolves `dirId = 201`!
    let (d2, t2) = rt
        .block_on(resolve_writable_playlist_target(0, 9000000201, &qq_auth))
        .expect("resolve liked playlist dirId");
    assert_eq!((d2, t2), (201, 9000000201));

    // Calling with `dir_id = 0, tid = 9000000888` (legacy mydiss) resolves `dirId = 9`!
    let (d3, t3) = rt
        .block_on(resolve_writable_playlist_target(0, 9000000888, &qq_auth))
        .expect("resolve legacy mydiss dirId");
    assert_eq!((d3, t3), (9, 9000000888));

    // Collected (read-only) playlist MUST fail cleanly with an explicit Chinese diagnostic!
    let ro_err = rt
        .block_on(resolve_writable_playlist_target(0, 9000009999, &qq_auth))
        .expect_err("read-only collected playlist must error");
    assert!(ro_err.contains("收藏歌单") && ro_err.contains("只读"));

    // Foreign-backend track IDs MUST be rejected cleanly before any network request
    assert!(is_qq_foreign_track_id("ne:185811"));
    assert!(is_qq_foreign_track_id("local:abc123"));
    assert!(is_qq_foreign_track_id("bili:BV1xx411c7mD"));
    assert!(!is_qq_foreign_track_id("qq:0039MnYb0qxYhV"));
    assert!(!is_qq_foreign_track_id("0039MnYb0qxYhV"));
    let foreign_err = rt
        .block_on(add_or_remove_playlist_tracks(
            201,
            0,
            &["local:deadbeef".to_string()],
            true,
            "uin=88776655; qm_keyst=Q_H_L_DEMO_WRITE",
        ))
        .expect_err("foreign track id must fail fast");
    assert!(foreign_err.contains("非 QQ 音乐曲源"));
}

#[test]
fn test_qq_playlist_write_response_parsers_json_jsonp_duplicate_and_auth_expired() {
    // 1. musicu.fcg success
    assert_eq!(
        parse_qq_playlist_write_musicu_response(
            &json!({"code": 0, "op": {"code": 0, "data": {"code": 0}}}),
            true
        ),
        QQWriteOutcome::Success
    );

    // 2. musicu.fcg duplicate (80092) treated as AlreadyExists on add, Rejected on remove
    assert_eq!(
        parse_qq_playlist_write_musicu_response(
            &json!({"code": 0, "op": {"code": 0, "data": {"code": 80092, "msg": "song already exists"}}}),
            true
        ),
        QQWriteOutcome::AlreadyExists
    );
    assert!(matches!(
        parse_qq_playlist_write_musicu_response(
            &json!({"code": 0, "op": {"code": 0, "data": {"code": 80092}}}),
            false
        ),
        QQWriteOutcome::Rejected { data_code: 80092, .. }
    ));

    // 3. musicu.fcg auth expired (code=1000 / 2000)
    let expired = parse_qq_playlist_write_musicu_response(
        &json!({"code": 0, "op": {"code": 1000, "msg": "not login"}}),
        true,
    );
    assert!(matches!(expired, QQWriteOutcome::AuthExpired { code: 1000, .. }));
    let expired_msg = format_qq_write_error(&expired, true);
    assert!(expired_msg.contains("登录态已过期") && expired_msg.contains("1000"));

    // 4. musicu.fcg 80105 diagnostic clarity
    let rej_80105 = parse_qq_playlist_write_musicu_response(
        &json!({"code": 0, "op": {"code": 0, "data": {"code": 80105}}}),
        true,
    );
    assert!(matches!(
        rej_80105,
        QQWriteOutcome::Rejected { data_code: 80105, .. }
    ));
    let msg_80105 = format_qq_write_error(&rej_80105, true);
    assert!(msg_80105.contains("80105"));

    // 5. Legacy CGI plain JSON, JSONP wrapper, and HTML frameElement callback
    assert_eq!(
        parse_qq_legacy_write_response(r#"{"code":0,"subcode":0,"msg":"成功"}"#, true),
        QQWriteOutcome::Success
    );
    assert_eq!(
        parse_qq_legacy_write_response(
            r#"MusicJsonCallback({"code":2,"subcode":200105,"msg":"该歌曲已存在于歌单中"});"#,
            true
        ),
        QQWriteOutcome::AlreadyExists
    );
    assert_eq!(
        parse_qq_legacy_write_response(
            r#"<html><body><script>document.domain="qq.com";frameElement.callback({"code":0,"msg":"ok"});</script></body></html>"#,
            true
        ),
        QQWriteOutcome::Success
    );
    assert!(matches!(
        parse_qq_legacy_write_response(r#"callback({"code":1000,"msg":"请先登录"})"#, true),
        QQWriteOutcome::AuthExpired { code: 1000, .. }
    ));
    assert!(matches!(
        parse_qq_legacy_write_response("   ", true),
        QQWriteOutcome::Rejected { code: -1, .. }
    ));
}

#[test]
fn reading_ahead_follows_the_page_size_of_the_server() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let page = |begin: usize, len: usize| QqPlaylistPage {
        tracks: (begin..begin + len)
            .map(|i| AgentTrackInput { id: format!("qq:{i}"), ..Default::default() })
            .collect(),
        raw_count: len,
        total_song_num: Some(1099),
        ..Default::default()
    };
    let asked = AtomicUsize::new(0);
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    // One song of the first page is hidden, so it is shorter than the ones after it.
    let songs = rt.block_on(paginate_qq_playlist_pages_with_fetcher(page(0, 99), 100, 5000, |begin, _| {
        asked.fetch_add(1, Ordering::Relaxed);
        let answer = page(begin, 100.min(1099 - begin));
        async move { Ok(answer) }
    }));
    assert_eq!(songs.len(), 1099);
    let asked = asked.into_inner();
    assert!(asked <= 14, "{asked} requests for 10 pages");
}

#[test]
fn one_failed_request_does_not_shorten_a_list() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let page = |begin: usize, len: usize| QqPlaylistPage {
        tracks: (begin..begin + len)
            .map(|i| AgentTrackInput { id: format!("qq:{i}"), ..Default::default() })
            .collect(),
        raw_count: len,
        total_song_num: Some(450),
        ..Default::default()
    };
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    for (failures, songs) in [(1, 450), (2, 200)] {
        let left = AtomicUsize::new(failures);
        let got = rt.block_on(paginate_qq_playlist_pages_with_fetcher(page(0, 100), 100, 5000, |begin, _| {
            let fails = begin == 200
                && left.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)).is_ok();
            let answer = page(begin, 100.min(450 - begin));
            async move { if fails { Err("timeout".to_string()) } else { Ok(answer) } }
        }));
        assert_eq!(got.len(), songs, "{failures} failures");
    }
}

#[tokio::test]
async fn collected_playlists_are_read_past_the_first_hundred() {
    let page = |from: usize, n: usize| (from..from + n).map(|i| json!({ "tid": i })).collect::<Vec<_>>();
    let all = collect_qq_fav_list(page(0, 100), |offset| {
        let next = page(offset, if offset == 100 { 100 } else { 30 });
        async move { Ok(next) }
    })
    .await;
    assert_eq!(all, page(0, 230));

    let same = collect_qq_fav_list(page(0, 100), |_| async { Ok(page(0, 100)) }).await;
    assert_eq!(same.len(), 100, "the offset was ignored");
    let short = collect_qq_fav_list(page(0, 40), |_| async { panic!("nothing left to ask for") }).await;
    assert_eq!(short.len(), 40);
    let lost = collect_qq_fav_list(page(0, 100), |_| async { Err("reset".to_string()) }).await;
    assert_eq!(lost.len(), 100);
}
