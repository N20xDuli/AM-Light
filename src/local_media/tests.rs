// Unit Tests (Pure-Rust, Sandbox-Safe, Zero Network / Real APPDATA Writes)
use super::*;

fn encode_synchsafe(n: u32) -> [u8; 4] {
    [
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ]
}

fn make_id3_frame_v23(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(payload);
    out
}

fn make_id3_frame_v24(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(id);
    out.extend_from_slice(&encode_synchsafe(payload.len() as u32));
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(payload);
    out
}

fn fake_png_bytes() -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0u8; 24]);
    v
}

fn fake_jpeg_bytes() -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.extend_from_slice(&[0x00; 24]);
    v
}

#[test]
fn test_id3v23_utf16_and_apic_and_mp3_xing_duration() {
    let mut frames = Vec::new();

    // TIT2 in UTF-16LE with BOM: "夜曲"
    let mut tit2 = vec![1u8, 0xFF, 0xFE];
    for cu in "夜曲".encode_utf16() {
        tit2.extend_from_slice(&cu.to_le_bytes());
    }
    frames.extend_from_slice(&make_id3_frame_v23(b"TIT2", &tit2));

    // TPE1 in UTF-16BE with BOM: "周杰伦"
    let mut tpe1 = vec![1u8, 0xFE, 0xFF];
    for cu in "周杰伦".encode_utf16() {
        tpe1.extend_from_slice(&cu.to_be_bytes());
    }
    frames.extend_from_slice(&make_id3_frame_v23(b"TPE1", &tpe1));

    // TALB in Latin-1: "November's Chopin"
    let mut talb = vec![0u8];
    talb.extend_from_slice(b"November's Chopin");
    frames.extend_from_slice(&make_id3_frame_v23(b"TALB", &talb));

    // TRCK: "01/12"
    let mut trck = vec![0u8];
    trck.extend_from_slice(b"01/12");
    frames.extend_from_slice(&make_id3_frame_v23(b"TRCK", &trck));

    // TYER: "2005"
    let mut tyer = vec![0u8];
    tyer.extend_from_slice(b"2005");
    frames.extend_from_slice(&make_id3_frame_v23(b"TYER", &tyer));

    // APIC with UTF-16 description + JPEG cover (picture type 3)
    let jpeg = fake_jpeg_bytes();
    let mut apic = vec![1u8]; // UTF-16
    apic.extend_from_slice(b"image/jpeg\0");
    apic.push(3u8); // Front Cover
    apic.extend_from_slice(&[0xFF, 0xFE, b'c', 0x00, 0x00, 0x00]); // UTF-16 desc "c\0"
    apic.extend_from_slice(&jpeg);
    frames.extend_from_slice(&make_id3_frame_v23(b"APIC", &apic));

    // Assemble ID3v2.3 header
    let mut mp3 = Vec::new();
    mp3.extend_from_slice(b"ID3");
    mp3.extend_from_slice(&[3, 0, 0]);
    mp3.extend_from_slice(&encode_synchsafe(frames.len() as u32));
    mp3.extend_from_slice(&frames);

    // Append a valid MPEG1 Layer III 44.1kHz 128kbps Stereo frame with Xing header (1000 frames)
    // Frame header: 0xFF 0xFB 0x90 0x00 -> MPEG1, Layer III, 128kbps, 44100Hz, Stereo
    let mut frame = vec![0u8; 417];
    frame[0] = 0xFF;
    frame[1] = 0xFB;
    frame[2] = 0x90;
    frame[3] = 0x00;
    // Xing at offset 4 + 32 = 36
    frame[36..40].copy_from_slice(b"Xing");
    frame[40..44].copy_from_slice(&1u32.to_be_bytes()); // frames flag
    frame[44..48].copy_from_slice(&1000u32.to_be_bytes());
    mp3.extend_from_slice(&frame);

    let meta = parse_mp3_bytes(&mp3);
    assert_eq!(meta.title.as_deref(), Some("夜曲"));
    assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
    assert_eq!(meta.album.as_deref(), Some("November's Chopin"));
    assert_eq!(meta.track_number, Some(1));
    assert_eq!(meta.year.as_deref(), Some("2005"));
    assert_eq!(meta.embedded_artwork.as_deref(), Some(jpeg.as_slice()));
    assert_eq!(meta.sample_rate, 44100);
    // 1000 * 1152 / 44100 ≈ 26.1224s
    assert!((meta.duration_sec - 26.1224).abs() < 0.05);
}

#[test]
fn test_id3v24_utf8_and_utf16be_synchsafe() {
    let mut frames = Vec::new();
    let mut tit2 = vec![3u8]; // UTF-8
    tit2.extend_from_slice("晴天".as_bytes());
    frames.extend_from_slice(&make_id3_frame_v24(b"TIT2", &tit2));

    let mut tpe1 = vec![2u8]; // UTF-16BE without BOM
    for cu in "Jay".encode_utf16() {
        tpe1.extend_from_slice(&cu.to_be_bytes());
    }
    frames.extend_from_slice(&make_id3_frame_v24(b"TPE1", &tpe1));

    let mut tdrc = vec![3u8];
    tdrc.extend_from_slice(b"2003-07-31");
    frames.extend_from_slice(&make_id3_frame_v24(b"TDRC", &tdrc));

    let mut tag = Vec::new();
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[4, 0, 0]);
    tag.extend_from_slice(&encode_synchsafe(frames.len() as u32));
    tag.extend_from_slice(&frames);

    let mut meta = ParsedAudioMeta::default();
    let len = parse_id3v2_bytes(&tag, &mut meta).expect("valid id3v2.4");
    assert_eq!(len, tag.len());
    assert_eq!(meta.title.as_deref(), Some("晴天"));
    assert_eq!(meta.artist.as_deref(), Some("Jay"));
    assert_eq!(meta.year.as_deref(), Some("2003"));
}

#[test]
fn test_flac_streaminfo_vorbis_comment_and_picture() {
    let mut flac = Vec::new();
    flac.extend_from_slice(b"fLaC");

    // Block 0: STREAMINFO (not last, type 0, len 34)
    // sample_rate = 96000 (20 bits), channels = 2 -> 1 (3 bits), bit_depth = 24 -> 23 (5 bits), total_samples = 96000 * 180 = 17_280_000 (36 bits)
    let sr: u64 = 96_000;
    let ch_minus1: u64 = 1;
    let bd_minus1: u64 = 23;
    let total_samples: u64 = 96_000 * 180;
    let packed: u64 = (sr << 44) | (ch_minus1 << 41) | (bd_minus1 << 36) | total_samples;
    let mut si = vec![0u8; 34];
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    flac.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
    flac.extend_from_slice(&si);

    // Block 4: VORBIS_COMMENT (not last, type 4)
    let mut vc = Vec::new();
    let vendor = b"AM-Light-Test";
    vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    vc.extend_from_slice(vendor);
    let comments = [
        "TITLE=青花瓷",
        "ARTIST=周杰伦",
        "ALBUM=我很忙",
        "TRACKNUMBER=3/10",
        "DATE=2007",
    ];
    vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in comments {
        vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
        vc.extend_from_slice(c.as_bytes());
    }
    flac.push(0x04);
    flac.extend_from_slice(&[
        ((vc.len() >> 16) & 0xFF) as u8,
        ((vc.len() >> 8) & 0xFF) as u8,
        (vc.len() & 0xFF) as u8,
    ]);
    flac.extend_from_slice(&vc);

    // Block 6: PICTURE (last=0x80 | 6 = 0x86)
    let png = fake_png_bytes();
    let mut pic = Vec::new();
    pic.extend_from_slice(&3u32.to_be_bytes()); // front cover
    let mime = b"image/png";
    pic.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    pic.extend_from_slice(mime);
    pic.extend_from_slice(&0u32.to_be_bytes()); // desc len
    pic.extend_from_slice(&[0u8; 16]); // w/h/depth/colors
    pic.extend_from_slice(&(png.len() as u32).to_be_bytes());
    pic.extend_from_slice(&png);
    flac.push(0x86);
    flac.extend_from_slice(&[
        ((pic.len() >> 16) & 0xFF) as u8,
        ((pic.len() >> 8) & 0xFF) as u8,
        (pic.len() & 0xFF) as u8,
    ]);
    flac.extend_from_slice(&pic);

    let meta = parse_flac_bytes(&flac);
    assert_eq!(meta.sample_rate, 96_000);
    assert_eq!(meta.channels, 2);
    assert_eq!(meta.bit_depth, 24);
    assert!((meta.duration_sec - 180.0).abs() < 0.001);
    assert!(meta.audio_traits.contains(&"lossless".to_string()));
    assert!(meta.audio_traits.contains(&"hi-res-lossless".to_string()));
    assert_eq!(meta.title.as_deref(), Some("青花瓷"));
    assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
    assert_eq!(meta.album.as_deref(), Some("我很忙"));
    assert_eq!(meta.track_number, Some(3));
    assert_eq!(meta.year.as_deref(), Some("2007"));
    assert_eq!(meta.embedded_artwork.as_deref(), Some(png.as_slice()));
}

fn build_test_wav(sample_rate: u32, channels: u16, bits: u16, duration_sec: u32) -> Vec<u8> {
    let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
    let block_align = channels * (bits / 8);
    let data_size = byte_rate * duration_sec;

    // LIST/INFO chunk
    let mut info = Vec::new();
    info.extend_from_slice(b"INFO");
    let add_sub = |dst: &mut Vec<u8>, id: &[u8; 4], val: &str| {
        let mut bytes = val.as_bytes().to_vec();
        bytes.push(0);
        dst.extend_from_slice(id);
        dst.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        dst.extend_from_slice(&bytes);
        if bytes.len() % 2 == 1 {
            dst.push(0);
        }
    };
    add_sub(&mut info, b"INAM", "Rainy Night");
    add_sub(&mut info, b"IART", "Studio WAV");
    add_sub(&mut info, b"IPRD", "HiRes Tape");

    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&0u32.to_le_bytes()); // placeholder
    wav.extend_from_slice(b"WAVE");

    // fmt chunk
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());

    // LIST chunk
    wav.extend_from_slice(b"LIST");
    wav.extend_from_slice(&(info.len() as u32).to_le_bytes());
    wav.extend_from_slice(&info);

    // data chunk
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(&vec![0u8; data_size as usize]);

    let riff_size = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&riff_size.to_le_bytes());
    wav
}

#[test]
fn test_wav_duration_bit_depth_and_list_info() {
    let wav = build_test_wav(48_000, 2, 24, 2);
    let meta = parse_wav_bytes(&wav);
    assert_eq!(meta.codec, "WAV");
    assert_eq!(meta.sample_rate, 48_000);
    assert_eq!(meta.channels, 2);
    assert_eq!(meta.bit_depth, 24);
    assert!((meta.duration_sec - 2.0).abs() < 0.001);
    assert!(meta.audio_traits.contains(&"hi-res-lossless".to_string()));
    assert_eq!(meta.title.as_deref(), Some("Rainy Night"));
    assert_eq!(meta.artist.as_deref(), Some("Studio WAV"));
    assert_eq!(meta.album.as_deref(), Some("HiRes Tape"));
}

#[test]
fn test_mp4_mvhd_ilst_and_alac_detection() {
    fn make_box(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 + body.len());
        v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        v.extend_from_slice(fourcc);
        v.extend_from_slice(body);
        v
    }
    fn make_ilst_text(atom: &[u8; 4], text: &str) -> Vec<u8> {
        let mut data_body = Vec::new();
        data_body.extend_from_slice(&1u32.to_be_bytes()); // UTF-8 type
        data_body.extend_from_slice(&0u32.to_be_bytes()); // locale
        data_body.extend_from_slice(text.as_bytes());
        let data_box = make_box(b"data", &data_body);
        make_box(atom, &data_box)
    }

    // mvhd v0: timescale=1000, duration=215000 (215s)
    let mut mvhd_body = vec![0u8; 24];
    mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd_body[16..20].copy_from_slice(&215_000u32.to_be_bytes());
    let mvhd = make_box(b"mvhd", &mvhd_body);

    // stsd with `alac`
    let mut alac_entry_body = vec![0u8; 28];
    alac_entry_body[16..18].copy_from_slice(&2u16.to_be_bytes()); // channels
    alac_entry_body[18..20].copy_from_slice(&16u16.to_be_bytes()); // sample_size
    alac_entry_body[24..28].copy_from_slice(&(44100u32 << 16).to_be_bytes());
    let alac_entry = make_box(b"alac", &alac_entry_body);
    let mut stsd_body = vec![0u8; 8];
    stsd_body[4..8].copy_from_slice(&1u32.to_be_bytes());
    stsd_body.extend_from_slice(&alac_entry);
    let stsd = make_box(b"stsd", &stsd_body);
    let trak = make_box(b"trak", &make_box(b"mdia", &make_box(b"minf", &make_box(b"stbl", &stsd))));

    // udta -> meta -> ilst
    let mut ilst_body = Vec::new();
    ilst_body.extend_from_slice(&make_ilst_text(b"\xA9nam", "Lossless Song"));
    ilst_body.extend_from_slice(&make_ilst_text(b"\xA9ART", "Apple Artist"));
    ilst_body.extend_from_slice(&make_ilst_text(b"\xA9alb", "ALAC Album"));
    let ilst = make_box(b"ilst", &ilst_body);
    let mut meta_body = vec![0u8; 4]; // FullBox ver/flags
    meta_body.extend_from_slice(&ilst);
    let udta = make_box(b"udta", &make_box(b"meta", &meta_body));

    let mut moov_body = Vec::new();
    moov_body.extend_from_slice(&mvhd);
    moov_body.extend_from_slice(&trak);
    moov_body.extend_from_slice(&udta);
    let mp4 = make_box(b"moov", &moov_body);

    let meta = parse_mp4_bytes(&mp4);
    assert_eq!(meta.codec, "ALAC");
    assert!(meta.audio_traits.contains(&"lossless".to_string()));
    assert!((meta.duration_sec - 215.0).abs() < 0.01);
    assert_eq!(meta.title.as_deref(), Some("Lossless Song"));
    assert_eq!(meta.artist.as_deref(), Some("Apple Artist"));
    assert_eq!(meta.album.as_deref(), Some("ALAC Album"));
}

#[test]
fn test_filename_fallback_variants() {
    assert_eq!(
        parse_filename_fallback("周杰伦 - 稻香"),
        (None, Some("周杰伦".to_string()), "稻香".to_string())
    );
    assert_eq!(
        parse_filename_fallback("01. Night Walk"),
        (Some(1), None, "Night Walk".to_string())
    );
    assert_eq!(
        parse_filename_fallback("02 - Artist Name - Track Title"),
        (Some(2), Some("Artist Name".to_string()), "Track Title".to_string())
    );
    assert_eq!(
        parse_filename_fallback("[07] Nocturne"),
        (Some(7), None, "Nocturne".to_string())
    );
}

#[test]
fn test_webdav_propfind_xml_namespaces_and_entities() {
    // Test D:, d:, and default namespace mixed + self-closing collection + XML entities
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
<D:href>/dav/Music/</D:href>
<D:propstat>
  <D:prop>
    <D:resourcetype><D:collection/></D:resourcetype>
    <D:displayname>Music</D:displayname>
  </D:prop>
</D:propstat>
  </D:response>
  <d:response xmlns:d="DAV:">
<d:href>/dav/Music/Rock%20%26%20Roll/</d:href>
<d:propstat>
  <d:prop>
    <d:resourcetype><d:collection /></d:resourcetype>
    <d:displayname>Rock &amp; Roll</d:displayname>
  </d:prop>
</d:propstat>
  </d:response>
  <response xmlns="DAV:">
<href>/dav/Music/01%20%E6%99%B4%E5%A4%A9.flac</href>
<propstat>
  <prop>
    <resourcetype></resourcetype>
    <getcontentlength>34567890</getcontentlength>
    <displayname>01 晴天.flac</displayname>
  </prop>
</propstat>
  </response>
</D:multistatus>"#;

    let entries = parse_webdav_propfind_xml(xml);
    assert_eq!(entries.len(), 3);
    assert!(entries[0].is_collection);
    assert_eq!(entries[0].href, "/dav/Music/");
    assert!(entries[1].is_collection);
    assert_eq!(entries[1].display_name.as_deref(), Some("Rock & Roll"));
    assert!(!entries[2].is_collection);
    assert_eq!(entries[2].content_length, 34_567_890);
    assert_eq!(entries[2].display_name.as_deref(), Some("01 晴天.flac"));
}

#[test]
fn test_subsonic_auth_url_and_json_parsing() {
    let url = build_subsonic_url_with_salt(
        "https://navidrome.local:4533/rest/",
        "alice",
        "secret123",
        "abcd1234",
        "ping.view",
        &[("id", "42")],
    )
    .expect("url");
    let expected_token = md5_hex(b"secret123abcd1234");
    assert!(url.starts_with("https://navidrome.local:4533/rest/ping.view?"));
    assert!(url.contains("u=alice"));
    assert!(url.contains(&format!("t={expected_token}")));
    assert!(url.contains("s=abcd1234"));
    assert!(url.contains("v=1.16.1"));
    assert!(url.contains("c=AM-Light"));
    assert!(url.contains("f=json"));
    assert!(url.contains("id=42"));

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::Subsonic, "https://navidrome.local:4533"),
        name: "Home Navidrome".to_string(),
        kind: LocalSourceKind::Subsonic,
        path_or_url: "https://navidrome.local:4533".to_string(),
        username: "alice".to_string(),
        password: "secret123".to_string(),
        enabled: true,
        recursive: true,
    };
    let song_json: Value = serde_json::json!({
        "id": "s-999",
        "title": "Blue in Green",
        "artist": "Miles Davis",
        "album": "Kind of Blue",
        "duration": 337,
        "suffix": "flac",
        "bitRate": 920,
        "samplingRate": 96000,
        "bitDepth": 24,
        "coverArt": "al-77"
    });
    let track = parse_subsonic_song(&src, &song_json).expect("parsed song");
    assert_eq!(track.id, format!("subsonic:{}:s-999", src.id));
    assert_eq!(track.name, "Blue in Green");
    assert_eq!(track.artist_name, "Miles Davis");
    assert_eq!(track.album_name, "Kind of Blue");
    assert!((track.duration_sec - 337.0).abs() < 0.01);
    assert!(track.audio_traits.contains(&"lossless".to_string()));
    assert!(track.audio_traits.contains(&"hi-res-lossless".to_string()));
    assert!(track
        .artwork_url
        .as_deref()
        .is_some_and(|u| u.contains("getCoverArt.view") && u.contains("id=al-77")));

    let err_json: Value = serde_json::json!({
        "subsonic-response": {
            "status": "failed",
            "error": { "code": 40, "message": "Wrong username or password" }
        }
    });
    assert!(parse_subsonic_envelope(&err_json).is_err());
}

#[test]
fn test_tracks_from_local_file_paths_and_sandbox_isolation() {
    assert!(is_test_sandbox());
    assert!(local_disk_index_path().is_none());

    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_local_media_test_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(1)
    ));
    fs::create_dir_all(&tmp_dir).expect("create tmp dir");
    let wav_path = tmp_dir.join("01 - Test Artist - Unit Song.wav");
    let wav_bytes = build_test_wav(44_100, 2, 16, 1);
    fs::write(&wav_path, &wav_bytes).expect("write wav");

    let tracks = tracks_from_local_file_paths(&[wav_path.clone()]);
    assert_eq!(tracks.len(), 1);
    let tr = &tracks[0];
    assert!(tr.id.starts_with("local:"));
    assert_eq!(tr.name, "Rainy Night"); // LIST/INFO overrides filename
    assert_eq!(tr.artist_name, "Studio WAV");
    assert_eq!(tr.album_name, "HiRes Tape");
    assert!((tr.duration_sec - 1.0).abs() < 0.01);
    assert!(tr.audio_traits.contains(&"lossless".to_string()));
    assert_eq!(find_local_track_path(&tr.id), Some(wav_path.clone()));

    // Verify disk index save/load helper in temp dir
    let idx_file = tmp_dir.join("test_index.json");
    let mut idx = DiskIndexFile {
        version: DISK_INDEX_VERSION,
        entries: HashMap::new(),
    };
    idx.entries.insert(
        "k1".to_string(),
        DiskIndexEntry {
            file_size: wav_bytes.len() as u64,
            mtime_secs: 12345,
            title: "Cached".to_string(),
            ..Default::default()
        },
    );
    save_disk_index_to_path(&idx_file, &idx).expect("save index");
    let loaded = load_disk_index_from_path(&idx_file);
    assert_eq!(loaded.entries.get("k1").map(|e| e.title.as_str()), Some("Cached"));

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn test_empty_sources_home_bundle() {
    let bundle = scan_and_fetch_home(&[], true)
        .await
        .expect("empty sources should succeed");
    assert!(bundle.songs.is_empty());
    assert!(bundle.albums.is_empty());
    assert!(bundle.shelves.is_empty());
    assert!(!bundle.summary_note.is_empty());
}

#[tokio::test]
async fn test_local_folder_scan_search_detail_radio_and_stream() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_local_scan_e2e_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(2)
    ));
    let sub_dir = tmp_dir.join("AlbumDir");
    fs::create_dir_all(&sub_dir).expect("create sub dir");

    let wav_path = sub_dir.join("01 - Artist - Sample.wav");
    fs::write(&wav_path, build_test_wav(48_000, 2, 24, 1)).expect("write wav");
    fs::write(sub_dir.join("cover.jpg"), fake_jpeg_bytes()).expect("write cover");
    fs::write(
        sub_dir.join("MyMix.m3u8"),
        "#EXTM3U\n01 - Artist - Sample.wav\n",
    )
    .expect("write m3u8");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
        name: "TestDisk".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: tmp_dir.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };

    let conn_msg = test_source_connection(&src).await.expect("test conn");
    assert!(conn_msg.starts_with("已连接，"));

    let bundle = scan_and_fetch_home(&[src.clone()], true)
        .await
        .expect("scan home");
    assert_eq!(bundle.songs.len(), 1);
    assert_eq!(bundle.albums.len(), 1);
    assert_eq!(bundle.artists.len(), 1);
    assert_eq!(bundle.folders.len(), 1);
    assert_eq!(bundle.playlists.len(), 1);
    assert!(!bundle.shelves.is_empty());
    assert!(!bundle.browse_shelves.is_empty());
    assert!(bundle.songs[0]
        .artwork_url
        .as_deref()
        .is_some_and(|u| u.starts_with("local-art://")));

    let sr = search_library(&[src.clone()], "Rainy")
        .await
        .expect("search");
    assert_eq!(sr.songs.len(), 1);

    let alb_det = fetch_detail(&[src.clone()], "local-album", &bundle.albums[0].id)
        .await
        .expect("album detail");
    assert_eq!(alb_det.tracks.len(), 1);

    let art_det = fetch_detail(&[src.clone()], "local-artist", &bundle.artists[0].id)
        .await
        .expect("artist detail");
    assert_eq!(art_det.tracks.len(), 1);
    assert_eq!(art_det.related_albums.len(), 1);

    let fld_det = fetch_detail(&[src.clone()], "local-folder", &bundle.folders[0].id)
        .await
        .expect("folder detail");
    assert_eq!(fld_det.tracks.len(), 1);

    let pl_det = fetch_detail(&[src.clone()], "local-playlist", &bundle.playlists[0].id)
        .await
        .expect("playlist detail");
    assert_eq!(pl_det.tracks.len(), 1);

    let radio = fetch_radio_tracks(&[src.clone()]).await.expect("radio");
    assert_eq!(radio.len(), 1);

    let stream = resolve_track_stream(&[src], &bundle.songs[0].id)
        .await
        .expect("resolve local stream");
    assert_eq!(stream.local_path.as_deref(), Some(wav_path.to_string_lossy().as_ref()));
    assert!(!stream.use_range_stream);
    assert_eq!(stream.file_ext, "wav");
    assert_eq!(stream.codec, "WAV");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn test_nested_local_folders_stay_out_of_playlists_and_search_playlists() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_local_nested_folders_{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(3)
    ));
    let alb_a = tmp_dir.join("ArtistOne").join("UniqueFolderAlpha");
    let alb_b = tmp_dir.join("ArtistTwo").join("UniqueFolderBeta");
    fs::create_dir_all(&alb_a).expect("create album dir a");
    fs::create_dir_all(&alb_b).expect("create album dir b");

    fs::write(
        alb_a.join("01 - ArtistOne - SongA.wav"),
        build_test_wav(44_100, 2, 16, 1),
    )
    .expect("write wav a");
    fs::write(
        alb_b.join("01 - ArtistTwo - SongB.wav"),
        build_test_wav(44_100, 2, 16, 1),
    )
    .expect("write wav b");
    fs::write(
        alb_a.join("RealPlaylist.m3u8"),
        "#EXTM3U\n01 - ArtistOne - SongA.wav\n",
    )
    .expect("write m3u8");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
        name: "NestedNAS".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: tmp_dir.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };

    let bundle = scan_and_fetch_home(&[src.clone()], true)
        .await
        .expect("scan nested library");
    assert_eq!(bundle.folders.len(), 2);
    assert!(bundle.folders.iter().all(|c| c.kind == "local-folder"));
    assert_eq!(bundle.playlists.len(), 1);
    assert!(bundle.playlists.iter().all(|c| c.kind == "local-playlist"));

    for folder in &bundle.folders {
        let det = fetch_detail(&[src.clone()], "local-folder", &folder.id)
            .await
            .expect("folder detail remains accessible");
        assert_eq!(det.tracks.len(), 1);
    }

    let sr_folder = search_library(&[src.clone()], "UniqueFolderAlpha")
        .await
        .expect("search by album folder name");
    assert_eq!(sr_folder.songs.len(), 1);
    assert!(
        sr_folder
            .playlists
            .iter()
            .all(|c| c.kind != "local-folder" && c.kind != "webdav-folder"),
        "album folder name must not leak folder cards into search playlists: {:?}",
        sr_folder.playlists
    );

    let sr_folder_beta = search_library(&[src.clone()], "UniqueFolderBeta")
        .await
        .expect("search by album folder name without playlist");
    assert_eq!(sr_folder_beta.songs.len(), 1);
    assert!(
        sr_folder_beta.playlists.is_empty(),
        "album folder without m3u8 must yield zero search playlists: {:?}",
        sr_folder_beta.playlists
    );

    let sr_playlist = search_library(&[src], "RealPlaylist")
        .await
        .expect("search by real playlist name");
    assert_eq!(sr_playlist.playlists.len(), 1);
    assert_eq!(sr_playlist.playlists[0].kind, "local-playlist");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn test_resolve_webdav_and_subsonic_streams() {
    let wd_src = LocalNasSource {
        id: make_source_id(LocalSourceKind::WebDav, "https://nas.local/dav/music"),
        name: "MyWebDAV".to_string(),
        kind: LocalSourceKind::WebDav,
        path_or_url: "https://nas.local/dav/music".to_string(),
        username: "admin".to_string(),
        password: "pw".to_string(),
        enabled: true,
        recursive: true,
    };
    let wd_tid = build_webdav_track_id(&wd_src.id, "周杰伦/01 晴天.flac");
    let wd_stream = resolve_track_stream(&[wd_src.clone()], &wd_tid)
        .await
        .expect("webdav stream");
    assert!(wd_stream.use_range_stream);
    assert!(wd_stream.local_path.is_none());
    assert_eq!(wd_stream.file_ext, "flac");
    assert!(wd_stream.url.starts_with("https://nas.local/dav/music/"));
    assert!(wd_stream.url.ends_with(".flac"));
    assert_eq!(wd_stream.extra_headers.len(), 1);
    assert_eq!(wd_stream.extra_headers[0].0, "Authorization");
    assert!(wd_stream.extra_headers[0].1.starts_with("Basic "));

    let sub_src = LocalNasSource {
        id: make_source_id(LocalSourceKind::Subsonic, "https://nav.local:4533"),
        name: "MyNav".to_string(),
        kind: LocalSourceKind::Subsonic,
        path_or_url: "https://nav.local:4533".to_string(),
        username: "u1".to_string(),
        password: "p1".to_string(),
        enabled: true,
        recursive: true,
    };
    // Seed track record via parse_subsonic_song so resolve_track_stream doesn't need network
    let song_json: Value = serde_json::json!({
        "id": "track-7",
        "title": "Test Song",
        "artist": "Test Artist",
        "album": "Test Album",
        "duration": 200,
        "suffix": "flac",
        "bitRate": 1000,
        "samplingRate": 48000,
        "bitDepth": 24
    });
    let tr = parse_subsonic_song(&sub_src, &song_json).expect("song");
    let sub_stream = resolve_track_stream(&[sub_src], &tr.id)
        .await
        .expect("subsonic stream");
    assert!(sub_stream.use_range_stream);
    assert!(sub_stream.local_path.is_none());
    assert_eq!(sub_stream.file_ext, "flac");
    assert_eq!(sub_stream.codec, "FLAC");
    assert!(sub_stream.url.contains("/rest/stream.view?"));
    assert!(sub_stream.url.contains("id=track-7"));
    assert!(sub_stream.url.contains("u=u1"));
}

#[tokio::test]
async fn test_check_path_exists_with_timeout_offloads_off_async_worker() {
    let missing = std::env::temp_dir().join("amlight_definitely_missing_smb_check_file_xyz.flac");
    let exists = check_path_exists_with_timeout(missing, LOCAL_PATH_EXISTS_TIMEOUT)
        .await
        .expect("missing local path should resolve quickly");
    assert!(!exists);

    let cur = std::env::current_dir().expect("cwd");
    let cur_exists = check_path_exists_with_timeout(cur, LOCAL_PATH_EXISTS_TIMEOUT)
        .await
        .expect("existing dir should resolve quickly");
    assert!(cur_exists);
    assert_eq!(LOCAL_PATH_EXISTS_TIMEOUT, Duration::from_secs(4));
    assert_eq!(
        LOCAL_PATH_EXISTS_TIMEOUT_ERR,
        "无法访问文件，请检查网络连接"
    );
}

#[tokio::test]
async fn test_rescan_prunes_deleted_and_renamed_tracks_from_disk_index_and_caches() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_prune_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(3)
    ));
    fs::create_dir_all(&tmp_dir).expect("create tmp dir");
    let idx_path = tmp_dir.join("local_library.json");
    let wav_a = tmp_dir.join("track_a.wav");
    let wav_b = tmp_dir.join("track_b.wav");
    fs::write(&wav_a, build_test_wav(44_100, 2, 16, 1)).expect("write wav a");
    fs::write(&wav_b, build_test_wav(44_100, 2, 16, 1)).expect("write wav b");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
        name: "PruneDisk".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: tmp_dir.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };

    // 1. Scan with explicit DiskIndex path -> both tracks persisted to local_library.json
    let (recs1, _, _, _) =
        scan_local_and_smb_sources_with_index(vec![src.clone()], Some(idx_path.clone()));
    assert_eq!(recs1.len(), 2);
    let disk1 = load_disk_index_from_path(&idx_path);
    assert!(disk1.entries.contains_key(&canonical_path_key(&wav_a)));
    assert!(disk1.entries.contains_key(&canonical_path_key(&wav_b)));

    // Also populate runtime snapshot / caches via ensure_snapshot
    let bundle1 = scan_and_fetch_home(&[src.clone()], true)
        .await
        .expect("initial scan");
    assert_eq!(bundle1.songs.len(), 2);
    let id_a = make_local_track_id(&wav_a);
    let id_b = make_local_track_id(&wav_b);
    assert_eq!(find_local_track_path(&id_a), Some(wav_a.clone()));
    assert_eq!(find_local_track_path(&id_b), Some(wav_b.clone()));

    // 2. Delete track_a and rename track_b -> track_b_renamed.wav
    fs::remove_file(&wav_a).expect("remove wav a");
    let wav_b_renamed = tmp_dir.join("track_b_renamed.wav");
    fs::rename(&wav_b, &wav_b_renamed).expect("rename wav b");

    // 3. Rescan DiskIndex -> stale paths pruned from local_library.json
    let (recs2, _, _, _) =
        scan_local_and_smb_sources_with_index(vec![src.clone()], Some(idx_path.clone()));
    assert_eq!(recs2.len(), 1);
    let disk2 = load_disk_index_from_path(&idx_path);
    assert_eq!(disk2.entries.len(), 1);
    assert!(!disk2.entries.contains_key(&canonical_path_key(&wav_a)));
    assert!(!disk2.entries.contains_key(&canonical_path_key(&wav_b)));
    assert!(disk2.entries.contains_key(&canonical_path_key(&wav_b_renamed)));

    // 4. Rescan runtime snapshot -> stale IDs pruned from LOCAL_TRACK_PATHS, TRACK_RECORDS_BY_ID & lyrics
    let bundle2 = scan_and_fetch_home(&[src.clone()], true)
        .await
        .expect("rescan after delete/rename");
    assert_eq!(bundle2.songs.len(), 1);
    let id_b_new = make_local_track_id(&wav_b_renamed);
    assert!(find_local_track_path(&id_a).is_none());
    assert!(find_local_track_path(&id_b).is_none());
    assert_eq!(find_local_track_path(&id_b_new), Some(wav_b_renamed.clone()));
    {
        let guard = TRACK_RECORDS_BY_ID.read().expect("records lock");
        assert!(!guard.contains_key(&id_a));
        assert!(!guard.contains_key(&id_b));
        assert!(guard.contains_key(&id_b_new));
    }
    assert!(resolve_track_stream(&[src], &id_a).await.is_err());

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_embedded_lyrics_id3v2_uslt_sylt_and_wav() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_emb_id3_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(4)
    ));
    fs::create_dir_all(&tmp_dir).expect("create tmp dir");

    // 1. MP3 with ID3v2.3 USLT UTF-8
    let mut uslt_utf8 = vec![3u8]; // UTF-8
    uslt_utf8.extend_from_slice(b"zho");
    uslt_utf8.extend_from_slice(b"desc\0");
    uslt_utf8.extend_from_slice("[00:01.00]晴天故事\r\n[00:05.00]小黄花".as_bytes());
    let f_uslt = make_id3_frame_v23(b"USLT", &uslt_utf8);
    let mut mp3_utf8 = Vec::new();
    mp3_utf8.extend_from_slice(b"ID3");
    mp3_utf8.extend_from_slice(&[3, 0, 0]);
    mp3_utf8.extend_from_slice(&encode_synchsafe(f_uslt.len() as u32));
    mp3_utf8.extend_from_slice(&f_uslt);
    let p_utf8 = tmp_dir.join("uslt_utf8.mp3");
    fs::write(&p_utf8, &mp3_utf8).expect("write mp3 utf8");
    assert_eq!(
        extract_embedded_lyrics(&p_utf8).as_deref(),
        Some("[00:01.00]晴天故事\n[00:05.00]小黄花")
    );

    // 2. MP3 with ID3v2.3 USLT UTF-16LE with BOM
    let mut uslt_u16 = vec![1u8]; // UTF-16 with BOM
    uslt_u16.extend_from_slice(b"chi");
    uslt_u16.extend_from_slice(&[0xFF, 0xFE, b'd', 0x00, 0x00, 0x00]); // desc "d\0"
    uslt_u16.extend_from_slice(&[0xFF, 0xFE]); // text BOM
    for cu in "[00:02.50]夜曲回响".encode_utf16() {
        uslt_u16.extend_from_slice(&cu.to_le_bytes());
    }
    let f_u16 = make_id3_frame_v23(b"USLT", &uslt_u16);
    let mut mp3_u16 = Vec::new();
    mp3_u16.extend_from_slice(b"ID3");
    mp3_u16.extend_from_slice(&[3, 0, 0]);
    mp3_u16.extend_from_slice(&encode_synchsafe(f_u16.len() as u32));
    mp3_u16.extend_from_slice(&f_u16);
    let p_u16 = tmp_dir.join("uslt_u16.mp3");
    fs::write(&p_u16, &mp3_u16).expect("write mp3 u16");
    assert_eq!(
        extract_embedded_lyrics(&p_u16).as_deref(),
        Some("[00:02.50]夜曲回响")
    );

    // 3. MP3 with ID3v2.4 USLT Latin-1
    let mut uslt_l1 = vec![0u8]; // ISO-8859-1
    uslt_l1.extend_from_slice(b"eng");
    uslt_l1.push(0); // empty descriptor
    uslt_l1.extend_from_slice(b"[00:03.00]Caf\xE9 Lights");
    let f_l1 = make_id3_frame_v24(b"USLT", &uslt_l1);
    let mut mp3_l1 = Vec::new();
    mp3_l1.extend_from_slice(b"ID3");
    mp3_l1.extend_from_slice(&[4, 0, 0]);
    mp3_l1.extend_from_slice(&encode_synchsafe(f_l1.len() as u32));
    mp3_l1.extend_from_slice(&f_l1);
    let p_l1 = tmp_dir.join("uslt_l1.mp3");
    fs::write(&p_l1, &mp3_l1).expect("write mp3 l1");
    assert_eq!(
        extract_embedded_lyrics(&p_l1).as_deref(),
        Some("[00:03.00]Café Lights")
    );

    // 4. MP3 with ID3v2.3 SYLT (synced ms timestamps -> LRC)
    let mut sylt = vec![3u8]; // UTF-8
    sylt.extend_from_slice(b"eng");
    sylt.push(2); // timestamp format = milliseconds
    sylt.push(1); // content type = lyrics
    sylt.push(0); // empty descriptor
    sylt.extend_from_slice(b"First synced line\0");
    sylt.extend_from_slice(&12_340u32.to_be_bytes());
    sylt.extend_from_slice(b"Second synced line\0");
    sylt.extend_from_slice(&65_000u32.to_be_bytes());
    let f_sylt = make_id3_frame_v23(b"SYLT", &sylt);
    let mut mp3_sylt = Vec::new();
    mp3_sylt.extend_from_slice(b"ID3");
    mp3_sylt.extend_from_slice(&[3, 0, 0]);
    mp3_sylt.extend_from_slice(&encode_synchsafe(f_sylt.len() as u32));
    mp3_sylt.extend_from_slice(&f_sylt);
    let p_sylt = tmp_dir.join("sylt.mp3");
    fs::write(&p_sylt, &mp3_sylt).expect("write mp3 sylt");
    assert_eq!(
        extract_embedded_lyrics(&p_sylt).as_deref(),
        Some("[00:12.34]First synced line\n[01:05.00]Second synced line")
    );

    // 5. WAV containing an `id3 ` chunk with USLT
    let mut wav = build_test_wav(44_100, 2, 16, 1);
    wav.extend_from_slice(b"id3 ");
    wav.extend_from_slice(&(mp3_utf8.len() as u32).to_le_bytes());
    wav.extend_from_slice(&mp3_utf8);
    if mp3_utf8.len() % 2 == 1 {
        wav.push(0);
    }
    let riff_sz = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&riff_sz.to_le_bytes());
    let p_wav = tmp_dir.join("with_id3.wav");
    fs::write(&p_wav, &wav).expect("write wav");
    assert_eq!(
        extract_embedded_lyrics(&p_wav).as_deref(),
        Some("[00:01.00]晴天故事\n[00:05.00]小黄花")
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_embedded_lyrics_flac_ogg_vorbis_and_mp4_lyr_and_size_cap() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_emb_containers_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(5)
    ));
    fs::create_dir_all(&tmp_dir).expect("create tmp dir");

    // 1. FLAC with Vorbis Comment LYRICS & UNSYNCEDLYRICS (synced LYRICS takes precedence)
    let mut vc = Vec::new();
    let vendor = b"AM-Light-Test";
    vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    vc.extend_from_slice(vendor);
    let comments = [
        "TITLE=青花瓷",
        "UNSYNCEDLYRICS=天青色等烟雨",
        "LYRICS=[00:04.00]天青色等烟雨\n[00:08.00]而我在等你",
    ];
    vc.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in comments {
        vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
        vc.extend_from_slice(c.as_bytes());
    }
    let mut flac = Vec::new();
    flac.extend_from_slice(b"fLaC");
    flac.push(0x84); // last block + VORBIS_COMMENT (type 4)
    flac.extend_from_slice(&[
        ((vc.len() >> 16) & 0xFF) as u8,
        ((vc.len() >> 8) & 0xFF) as u8,
        (vc.len() & 0xFF) as u8,
    ]);
    flac.extend_from_slice(&vc);
    let p_flac = tmp_dir.join("song.flac");
    fs::write(&p_flac, &flac).expect("write flac");
    assert_eq!(
        extract_embedded_lyrics(&p_flac).as_deref(),
        Some("[00:04.00]天青色等烟雨\n[00:08.00]而我在等你")
    );

    // 2. Ogg Vorbis with valid OggS pages carrying `\x03vorbis` comment header
    let make_ogg_page = |payload: &[u8]| -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut rem = payload.len();
        while rem >= 255 {
            lacing.push(255u8);
            rem -= 255;
        }
        lacing.push(rem as u8);
        let mut page = vec![0u8; 27];
        page[0..4].copy_from_slice(b"OggS");
        page[26] = lacing.len() as u8;
        page.extend_from_slice(&lacing);
        page.extend_from_slice(payload);
        page
    };
    let mut ogg_ident = b"\x01vorbis".to_vec();
    ogg_ident.extend_from_slice(&[0u8; 23]);
    let mut ogg_comment = b"\x03vorbis".to_vec();
    ogg_comment.extend_from_slice(&vc);
    let mut ogg = Vec::new();
    ogg.extend_from_slice(&make_ogg_page(&ogg_ident));
    ogg.extend_from_slice(&make_ogg_page(&ogg_comment));
    let p_ogg = tmp_dir.join("song.ogg");
    fs::write(&p_ogg, &ogg).expect("write ogg");
    assert_eq!(
        extract_embedded_lyrics(&p_ogg).as_deref(),
        Some("[00:04.00]天青色等烟雨\n[00:08.00]而我在等你")
    );

    // 3. MP4 / M4A with `moov/udta/meta/ilst/©lyr`
    fn make_box(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(8 + body.len());
        v.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        v.extend_from_slice(fourcc);
        v.extend_from_slice(body);
        v
    }
    let mut data_body = Vec::new();
    data_body.extend_from_slice(&1u32.to_be_bytes()); // UTF-8
    data_body.extend_from_slice(&0u32.to_be_bytes());
    data_body.extend_from_slice("[00:10.00]MP4 Embedded Line".as_bytes());
    let lyr_atom = make_box(b"\xA9lyr", &make_box(b"data", &data_body));
    let ilst = make_box(b"ilst", &lyr_atom);
    let mut meta_body = vec![0u8; 4]; // FullBox ver/flags
    meta_body.extend_from_slice(&ilst);
    let moov = make_box(b"moov", &make_box(b"udta", &make_box(b"meta", &meta_body)));
    let mut m4a = make_box(b"ftyp", b"M4A \0\0\0\0M4A ");
    m4a.extend_from_slice(&moov);
    let p_m4a = tmp_dir.join("song.m4a");
    fs::write(&p_m4a, &m4a).expect("write m4a");
    assert_eq!(
        extract_embedded_lyrics(&p_m4a).as_deref(),
        Some("[00:10.00]MP4 Embedded Line")
    );

    // 4. Corrupted FLAC claiming 12 MiB VORBIS_COMMENT must never OOM and returns None
    let mut bad_flac = b"fLaC".to_vec();
    bad_flac.extend_from_slice(&[0x84, 0xC0, 0x00, 0x00]); // type 4, len = 12 MiB > 2 MiB cap
    bad_flac.extend_from_slice(&[0u8; 32]);
    let p_bad = tmp_dir.join("corrupt.flac");
    fs::write(&p_bad, &bad_flac).expect("write corrupt flac");
    assert!(extract_embedded_lyrics(&p_bad).is_none());

    let _ = fs::remove_dir_all(&tmp_dir);
}

/// A cover of more than 2 MB in front of the lyrics must not hide them.
#[test]
fn embedded_lyrics_behind_a_large_cover_are_found() {
    use std::io::Cursor;
    let cover = vec![0x55u8; 3 * 1024 * 1024];
    let find = |bytes: Vec<u8>, ext: &str| {
        let size = bytes.len() as u64;
        extract_embedded_lyrics_from_reader(&mut Cursor::new(bytes), ext, size)
    };
    let text = "[00:01.00]Behind the cover";
    let uslt = [b"\x03eng\0".as_slice(), text.as_bytes()].concat();

    for version in [3u8, 4] {
        let frame = if version == 3 { make_id3_frame_v23 } else { make_id3_frame_v24 };
        let frames = [frame(b"APIC", &cover), frame(b"USLT", &uslt)].concat();
        let size = encode_synchsafe(frames.len() as u32);
        let tag = [b"ID3".as_slice(), &[version, 0, 0], &size, &frames].concat();
        assert_eq!(find(tag.clone(), "mp3").as_deref(), Some(text), "ID3v2.{version}");
        assert_eq!(find([tag, b"fLaC".to_vec()].concat(), "flac").as_deref(), Some(text));
    }

    let atom = |name: &[u8], body: &[u8]| {
        [&(body.len() as u32 + 8).to_be_bytes(), name, body].concat()
    };
    let data = |body: &[u8]| atom(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], body].concat());
    let ilst = [atom(b"covr", &data(&cover)), atom(b"\xA9lyr", &data(text.as_bytes()))].concat();
    let meta = [[0u8; 4].to_vec(), atom(b"ilst", &ilst)].concat();
    let m4a = atom(b"moov", &atom(b"udta", &atom(b"meta", &meta)));
    assert_eq!(find(m4a, "m4a").as_deref(), Some(text));
}

#[test]
fn test_native_directory_watcher_detects_audio_and_lyrics_and_stops_cleanly() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_watcher_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(6)
    ));
    let music_dir = tmp_dir.join("Music");
    let extra_lyrics_dir = tmp_dir.join("ExternalLyrics");
    fs::create_dir_all(&music_dir).expect("create music dir");
    fs::create_dir_all(&extra_lyrics_dir).expect("create lyrics dir");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &music_dir.to_string_lossy()),
        name: "WatchMusic".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: music_dir.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };

    let events = Arc::new((Mutex::new(Vec::<WatchEvent>::new()), Condvar::new()));
    let events_cb = Arc::clone(&events);
    let cb: Arc<dyn Fn(WatchEvent) + Send + Sync> = Arc::new(move |ev| {
        let (lock, cv) = &*events_cb;
        if let Ok(mut list) = lock.lock() {
            list.push(ev);
            cv.notify_all();
        }
    });

    stop_watcher();
    assert!(!is_watcher_active());

    let lyrics_dirs = vec![extra_lyrics_dir.to_string_lossy().to_string()];
    start_or_update_watcher(&[src.clone()], &lyrics_dirs, Arc::clone(&cb));
    assert!(is_watcher_active());

    // Calling again with identical watch specs is a clean no-op
    start_or_update_watcher(&[src.clone()], &lyrics_dirs, Arc::clone(&cb));
    assert!(is_watcher_active());

    // Create an audio file in music_dir + lyric file in extra_lyrics_dir
    fs::write(music_dir.join("new_track.flac"), b"fLaC").expect("write flac");
    fs::write(extra_lyrics_dir.join("new_track.lrc"), b"[00:01.00]Hi\n").expect("write lrc");

    // Wait up to 3s for debounced WatchEvent(s) covering both audio_changed and lyrics_changed
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_audio = false;
    let mut saw_lyrics = false;
    {
        let (lock, cv) = &*events;
        let mut list = lock.lock().unwrap();
        while Instant::now() < deadline {
            saw_audio = list.iter().any(|e| e.audio_changed);
            saw_lyrics = list.iter().any(|e| e.lyrics_changed);
            if saw_audio && saw_lyrics {
                break;
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            let (nl, _) = cv.wait_timeout(list, rem).unwrap();
            list = nl;
        }
    }
    assert!(saw_audio, "watcher must detect new .flac audio file");
    assert!(saw_lyrics, "watcher must detect new .lrc lyrics file");

    stop_watcher();
    assert!(!is_watcher_active());
    let _ = fs::remove_dir_all(&tmp_dir);
}

fn build_test_ogg_opus_with_picture(
    title: &str,
    artist: &str,
    album: &str,
    png_bytes: &[u8],
) -> Vec<u8> {
    // Build FLAC METADATA_BLOCK_PICTURE payload
    let mime = b"image/png";
    let mut pic = Vec::new();
    pic.extend_from_slice(&3u32.to_be_bytes()); // front cover
    pic.extend_from_slice(&(mime.len() as u32).to_be_bytes());
    pic.extend_from_slice(mime);
    pic.extend_from_slice(&0u32.to_be_bytes()); // desc len
    pic.extend_from_slice(&[0u8; 16]); // width, height, depth, colors
    pic.extend_from_slice(&(png_bytes.len() as u32).to_be_bytes());
    pic.extend_from_slice(png_bytes);
    let pic_b64 = general_purpose::STANDARD.encode(&pic);

    let comments = vec![
        format!("TITLE={title}"),
        format!("ARTIST={artist}"),
        format!("ALBUM={album}"),
        format!("METADATA_BLOCK_PICTURE={pic_b64}"),
    ];
    let vendor = b"am-light-test";
    let mut comment_pkt = Vec::new();
    comment_pkt.extend_from_slice(b"OpusTags");
    comment_pkt.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    comment_pkt.extend_from_slice(vendor);
    comment_pkt.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in &comments {
        let b = c.as_bytes();
        comment_pkt.extend_from_slice(&(b.len() as u32).to_le_bytes());
        comment_pkt.extend_from_slice(b);
    }

    let mut head_pkt = Vec::new();
    head_pkt.extend_from_slice(b"OpusHead");
    head_pkt.push(1); // version
    head_pkt.push(2); // channels
    head_pkt.extend_from_slice(&0u16.to_le_bytes()); // pre-skip
    head_pkt.extend_from_slice(&48_000u32.to_le_bytes()); // rate
    head_pkt.extend_from_slice(&[0u8; 3]);

    fn make_ogg_pages(packet: &[u8], granule: u64, seq_start: &mut u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        let mut first = true;
        loop {
            let mut lacing = Vec::new();
            let mut page_payload = Vec::new();
            while lacing.len() < 255 {
                let rem = packet.len().saturating_sub(pos);
                if rem >= 255 {
                    lacing.push(255u8);
                    page_payload.extend_from_slice(&packet[pos..pos + 255]);
                    pos += 255;
                } else {
                    lacing.push(rem as u8);
                    page_payload.extend_from_slice(&packet[pos..pos + rem]);
                    pos += rem;
                    break;
                }
            }
            let done = lacing.last().copied().unwrap_or(0) < 255;
            out.extend_from_slice(b"OggS");
            out.push(0); // version
            out.push(if first { 0 } else { 1 }); // continuation flag
            out.extend_from_slice(&granule.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes()); // serial
            out.extend_from_slice(&(*seq_start).to_le_bytes());
            *seq_start += 1;
            out.extend_from_slice(&0u32.to_le_bytes()); // crc placeholder
            out.push(lacing.len() as u8);
            out.extend_from_slice(&lacing);
            out.extend_from_slice(&page_payload);
            first = false;
            if done {
                break;
            }
        }
        out
    }

    let mut seq = 0u32;
    let mut ogg = Vec::new();
    ogg.extend_from_slice(&make_ogg_pages(&head_pkt, 0, &mut seq));
    ogg.extend_from_slice(&make_ogg_pages(&comment_pkt, 0, &mut seq));
    ogg.extend_from_slice(&make_ogg_pages(b"audio-frame", 48_000 * 120, &mut seq));
    ogg
}

#[test]
fn test_id3v22_pic_and_ogg_opus_multipage_embedded_picture() {
    // 1. ID3v2.2 `PIC` + `TT2` + `TP1` + `TAL`
    let fake_png = [
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
        1, 2, 3, 4,
    ];
    let mut body = Vec::new();
    let push_v22 = |buf: &mut Vec<u8>, id: &[u8; 3], payload: &[u8]| {
        buf.extend_from_slice(id);
        let len = payload.len();
        buf.push(((len >> 16) & 0xFF) as u8);
        buf.push(((len >> 8) & 0xFF) as u8);
        buf.push((len & 0xFF) as u8);
        buf.extend_from_slice(payload);
    };
    let mut tt2 = vec![0u8];
    tt2.extend_from_slice(b"Retro Song");
    push_v22(&mut body, b"TT2", &tt2);
    let mut tp1 = vec![0u8];
    tp1.extend_from_slice(b"Classic Artist");
    push_v22(&mut body, b"TP1", &tp1);
    let mut pic = vec![0u8, b'P', b'N', b'G', 3u8, 0u8];
    pic.extend_from_slice(&fake_png);
    push_v22(&mut body, b"PIC", &pic);

    let mut mp3_v22 = Vec::new();
    mp3_v22.extend_from_slice(b"ID3");
    mp3_v22.extend_from_slice(&[2, 0, 0]);
    mp3_v22.extend_from_slice(&encode_synchsafe(body.len() as u32));
    mp3_v22.extend_from_slice(&body);
    let parsed_v22 = parse_mp3_bytes(&mp3_v22);
    assert_eq!(parsed_v22.title.as_deref(), Some("Retro Song"));
    assert_eq!(parsed_v22.artist.as_deref(), Some("Classic Artist"));
    assert_eq!(parsed_v22.embedded_artwork.as_deref(), Some(fake_png.as_slice()));

    // 2. Multi-page Ogg Opus with large base64 `METADATA_BLOCK_PICTURE` (> 70 KB spanning pages)
    let mut big_png = fake_png.to_vec();
    big_png.resize(70_000, 0xAB);
    let ogg_bytes = build_test_ogg_opus_with_picture(
        "Opus Night",
        "Synthwave Lab",
        "Neon Waves",
        &big_png,
    );
    let mut cur = std::io::Cursor::new(&ogg_bytes);
    let parsed_ogg = parse_ogg_reader(&mut cur, ogg_bytes.len() as u64, "opus");
    assert_eq!(parsed_ogg.codec, "Opus");
    assert_eq!(parsed_ogg.title.as_deref(), Some("Opus Night"));
    assert_eq!(parsed_ogg.artist.as_deref(), Some("Synthwave Lab"));
    assert_eq!(parsed_ogg.album.as_deref(), Some("Neon Waves"));
    assert_eq!(
        parsed_ogg.embedded_artwork.as_deref(),
        Some(big_png.as_slice())
    );
    assert!((parsed_ogg.duration_sec - 120.0).abs() < 0.5);
}

#[tokio::test]
async fn test_stem_sidecar_cover_priority_and_album_sibling_inheritance() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_art_inherit_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(7)
    ));
    let album_dir = tmp_dir.join("RealAlbum");
    let loose_dir = tmp_dir.join("Downloads");
    fs::create_dir_all(&album_dir).expect("create album dir");
    fs::create_dir_all(&loose_dir).expect("create loose dir");

    let mut png_a = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    png_a.extend_from_slice(b"STEM_IMAGE_AAAA");
    let mut webp_folder = b"RIFF\x24\x00\x00\x00WEBP".to_vec();
    webp_folder.extend_from_slice(b"FOLDER_WEBP_BBBB");
    let mut jpeg_emb = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16];
    jpeg_emb.extend_from_slice(b"JFIF_EMBEDDED_CCCC");

    // Helper to build a minimal ID3v2.3 MP3 with title/artist/album and optional APIC
    let make_mp3 = |title: &str, artist: &str, album: Option<&str>, apic_img: Option<&[u8]>| {
        let mut frames = Vec::new();
        let mut t = vec![3u8];
        t.extend_from_slice(title.as_bytes());
        frames.extend_from_slice(&make_id3_frame_v23(b"TIT2", &t));
        let mut a = vec![3u8];
        a.extend_from_slice(artist.as_bytes());
        frames.extend_from_slice(&make_id3_frame_v23(b"TPE1", &a));
        if let Some(alb) = album {
            let mut al = vec![3u8];
            al.extend_from_slice(alb.as_bytes());
            frames.extend_from_slice(&make_id3_frame_v23(b"TALB", &al));
        }
        if let Some(img) = apic_img {
            let mut ap = vec![0u8];
            ap.extend_from_slice(b"image/jpeg\0");
            ap.push(3u8);
            ap.push(0u8);
            ap.extend_from_slice(img);
            frames.extend_from_slice(&make_id3_frame_v23(b"APIC", &ap));
        }
        let mut mp3 = Vec::new();
        mp3.extend_from_slice(b"ID3");
        mp3.extend_from_slice(&[3, 0, 0]);
        mp3.extend_from_slice(&encode_synchsafe(frames.len() as u32));
        mp3.extend_from_slice(&frames);
        mp3
    };

    // Album folder: track1 has embedded cover, track2 has NO embedded cover (must inherit!),
    // track3 has a track-stem `.webp` sidecar (must win over sibling & folder).
    let t1_path = album_dir.join("01 - Track One.mp3");
    let t2_path = album_dir.join("02 - Track Two.mp3");
    let t3_path = album_dir.join("03 - Track Three.mp3");
    fs::write(
        &t1_path,
        make_mp3("Track One", "Aimer", Some("Sun Dance"), Some(&jpeg_emb)),
    )
    .expect("write t1");
    fs::write(&t2_path, make_mp3("Track Two", "Aimer", Some("Sun Dance"), None))
        .expect("write t2");
    fs::write(
        &t3_path,
        make_mp3("Track Three", "Aimer", Some("Sun Dance"), None),
    )
    .expect("write t3");
    fs::write(album_dir.join("03 - Track Three.webp"), &webp_folder)
        .expect("write stem webp");

    // Loose Downloads folder: loose1 has stem `.png` cover, loose2 has NO album tag and NO cover.
    // loose2 MUST NOT inherit loose1's cover because folder "Downloads" is generic!
    let l1_path = loose_dir.join("Single A.mp3");
    let l2_path = loose_dir.join("Single B.mp3");
    fs::write(&l1_path, make_mp3("Single A", "Artist X", None, None)).expect("write l1");
    fs::write(loose_dir.join("Single A.png"), &png_a).expect("write l1 stem png");
    fs::write(&l2_path, make_mp3("Single B", "Artist Y", None, None)).expect("write l2");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &tmp_dir.to_string_lossy()),
        name: "CoverTest".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: tmp_dir.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };

    let bundle = scan_and_fetch_home(&[src], true).await.expect("scan");
    let find_art = |name: &str| {
        bundle
            .songs
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.artwork_url.clone())
    };

    let a1 = find_art("Track One").expect("t1 embedded art");
    let a2 = find_art("Track Two").expect("t2 must inherit sibling art");
    let a3 = find_art("Track Three").expect("t3 stem sidecar art");
    let al1 = find_art("Single A").expect("loose1 stem png art");
    let al2 = find_art("Single B");

    assert!(a1.starts_with("local-art://emb-"));
    assert_eq!(a2, a1, "coverless track in same album must inherit sibling cover");
    assert!(a3.starts_with("local-art://stem-"), "stem .webp sidecar must work");
    assert_ne!(a3, a1, "stem sidecar must remain distinct from sibling cover");
    assert!(al1.starts_with("local-art://stem-"));
    assert!(
        al2.is_none(),
        "loose single in generic Downloads folder must NOT inherit unrelated cover"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_online_cover_scoring_url_upscaling_dedup_and_disk_cache() {
    // 1. iTunes URL upscaling
    assert_eq!(
        upscale_itunes_artwork_url(
            "http://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/100x100bb.jpg"
        ),
        "https://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/600x600bb.jpg"
    );
    assert_eq!(
        upscale_itunes_artwork_url(
            "https://is2-ssl.mzstatic.com/image/thumb/Music/60x60bb-85.png"
        ),
        "https://is2-ssl.mzstatic.com/image/thumb/Music/600x600bb.jpg"
    );

    // 2. Deduplication key collapses entire album into 1 key; generic folder uses track key
    let k_alb_1 = make_online_cover_lookup_key("晴天", "周杰伦", "叶惠美");
    let k_alb_2 = make_online_cover_lookup_key("以父之名", "周杰伦", "叶惠美");
    assert_eq!(k_alb_1, k_alb_2, "same album + artist must deduplicate to 1 key");
    assert!(k_alb_1.as_deref().unwrap().starts_with("alb:"));

    let k_loose_1 = make_online_cover_lookup_key("晴天 [FLAC]", "周杰伦", "Downloads");
    let k_loose_2 = make_online_cover_lookup_key("夜曲 [320kbps]", "周杰伦", "Downloads");
    assert_ne!(k_loose_1, k_loose_2);
    assert!(k_loose_1.as_deref().unwrap().starts_with("trk:"));

    // Non-music ASMR must be skipped
    assert!(make_online_cover_lookup_key("雨声助眠白噪音", "ASMR", "助眠").is_none());

    // 3. Strict candidate scoring: accept exact studio match, reject wrong artist/title/edition/placeholder
    let good_url = "https://is1-ssl.mzstatic.com/image/thumb/Music/600x600bb.jpg";
    let sc_exact = score_online_cover_candidate(
        "晴天 [FLAC]",
        "周杰伦",
        "叶惠美",
        269.0,
        "晴天",
        "周杰伦",
        "叶惠美",
        269.5,
        good_url,
    );
    assert!(sc_exact >= ONLINE_COVER_MATCH_THRESHOLD, "exact match score={sc_exact}");

    // Wrong artist MUST be strictly rejected (0.0) even with identical title!
    let sc_wrong_artist = score_online_cover_candidate(
        "晴天",
        "周杰伦",
        "叶惠美",
        269.0,
        "晴天",
        "翻唱达人",
        "翻唱合集",
        269.0,
        good_url,
    );
    assert_eq!(sc_wrong_artist, 0.0, "wrong artist must always be rejected");

    // Wrong title (different song, different album) MUST be rejected
    let sc_wrong_title = score_online_cover_candidate(
        "晴天",
        "周杰伦",
        "Downloads",
        269.0,
        "稻香",
        "周杰伦",
        "魔杰座",
        223.0,
        good_url,
    );
    assert_eq!(sc_wrong_title, 0.0, "unrelated song title must be rejected");

    // DJ Remix / Cover mismatch MUST be rejected
    let sc_remix = score_online_cover_candidate(
        "Blinding Lights",
        "The Weeknd",
        "Downloads",
        200.0,
        "Blinding Lights (DJ Remix Cover)",
        "The Weeknd",
        "Club Mixes",
        260.0,
        good_url,
    );
    assert_eq!(sc_remix, 0.0, "DJ remix/cover mismatch must be rejected");

    // Placeholder URL MUST be rejected
    let sc_placeholder = score_online_cover_candidate(
        "晴天",
        "周杰伦",
        "叶惠美",
        269.0,
        "晴天",
        "周杰伦",
        "叶惠美",
        269.0,
        "https://y.gtimg.cn/music/photo_new/T002R500x500M000000MkMni19ClKG.jpg",
    );
    assert_eq!(sc_placeholder, 0.0);

    // Album-level candidate scoring
    assert!(
        score_online_album_cover_candidate("After Hours", "The Weeknd", "After Hours", "The Weeknd", good_url)
            >= ONLINE_COVER_ALBUM_MATCH_THRESHOLD
    );
    assert_eq!(
        score_online_album_cover_candidate("After Hours", "The Weeknd", "After Hours", "Other Band", good_url),
        0.0
    );

    // 4. Persistent disk cache roundtrip + negative-hit TTL + bounded eviction
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_cover_cache_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(8)
    ));
    let cache_path = tmp_dir.join("local_cover_cache.json");
    set_test_cover_cache_path_override(Some(cache_path.clone()));

    let now = 1_750_000_000u64;
    cover_cache_put_at("alb:afterhours|theweeknd".to_string(), Some(good_url.to_string()), "itunes", now);
    cover_cache_put_at("trk:rareunreleased|nobody".to_string(), None, "", now);
    assert!(cache_path.is_file(), "atomic disk save must create cache file");

    // Simulate restart by reloading from disk
    set_test_cover_cache_path_override(Some(cache_path.clone()));
    assert_eq!(
        cover_cache_get_at("alb:afterhours|theweeknd", now + 3600),
        CoverCacheLookup::Hit(good_url.to_string())
    );
    assert_eq!(
        cover_cache_get_at("trk:rareunreleased|nobody", now + 3600),
        CoverCacheLookup::NegativeFresh
    );
    // Past negative TTL (7 days + 1s) -> Miss so it can retry later
    assert_eq!(
        cover_cache_get_at(
            "trk:rareunreleased|nobody",
            now + LOCAL_COVER_NEGATIVE_TTL_SECS + 1
        ),
        CoverCacheLookup::Miss
    );

    // Bounded eviction drops negative hits & oldest entries cleanly
    let mut bounded = LocalCoverCacheFile {
        version: LOCAL_COVER_CACHE_VERSION,
        entries: HashMap::new(),
    };
    bounded.entries.insert(
        "neg_old".to_string(),
        LocalCoverCacheEntry {
            url: None,
            source: String::new(),
            updated_at: now,
            last_used_at: now,
        },
    );
    bounded.entries.insert(
        "pos_old".to_string(),
        LocalCoverCacheEntry {
            url: Some(good_url.to_string()),
            source: "itunes".to_string(),
            updated_at: now,
            last_used_at: now,
        },
    );
    bounded.entries.insert(
        "pos_new".to_string(),
        LocalCoverCacheEntry {
            url: Some(good_url.to_string()),
            source: "itunes".to_string(),
            updated_at: now + 100,
            last_used_at: now + 100,
        },
    );
    prune_cover_cache_entries(&mut bounded, now + 120, 2);
    assert_eq!(bounded.entries.len(), 2);
    assert!(!bounded.entries.contains_key("neg_old"));
    assert!(bounded.entries.contains_key("pos_old"));
    assert!(bounded.entries.contains_key("pos_new"));

    // 5. Batch matcher applies cached album cover to ALL album tracks with 0 network lookups
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let now_real = unix_now_secs();
    cover_cache_put_at(
        "alb:afterhours|theweeknd".to_string(),
        Some(good_url.to_string()),
        "itunes",
        now_real,
    );
    cover_cache_put_at(
        "trk:rareunreleased|nobody".to_string(),
        None,
        "",
        now_real,
    );
    let batch_tracks = vec![
        AgentTrackInput {
            id: "local:ah1".to_string(),
            name: "Blinding Lights".to_string(),
            artist_name: "The Weeknd".to_string(),
            album_name: "After Hours".to_string(),
            ..Default::default()
        },
        AgentTrackInput {
            id: "local:ah2".to_string(),
            name: "Save Your Tears".to_string(),
            artist_name: "The Weeknd".to_string(),
            album_name: "After Hours".to_string(),
            ..Default::default()
        },
        AgentTrackInput {
            id: "local:neg1".to_string(),
            name: "Rare Unreleased".to_string(),
            artist_name: "Nobody".to_string(),
            album_name: "Downloads".to_string(),
            ..Default::default()
        },
    ];
    // `max_lookups = 0` proves ZERO network calls happen while cached hits fan out to every sibling!
    let batch_matched = rt.block_on(match_online_covers_for_tracks(&batch_tracks, 0));
    assert_eq!(batch_matched.len(), 2);
    assert_eq!(batch_matched.get("local:ah1").map(String::as_str), Some(good_url));
    assert_eq!(batch_matched.get("local:ah2").map(String::as_str), Some(good_url));
    assert!(!batch_matched.contains_key("local:neg1"));

    // 6. `apply_matched_covers_to_bundle` patches songs, albums, artists, and shelves
    let mut bundle = LocalHomeBundle {
        songs: vec![AgentTrackInput {
            id: "local:abc".to_string(),
            name: "晴天".to_string(),
            artist_name: "周杰伦".to_string(),
            album_name: "叶惠美".to_string(),
            ..Default::default()
        }],
        albums: vec![LocalCard {
            id: "alb-1".to_string(),
            kind: "local-album".to_string(),
            title: "叶惠美".to_string(),
            ..Default::default()
        }],
        artists: vec![LocalCard {
            id: "art-1".to_string(),
            kind: "local-artist".to_string(),
            title: "周杰伦".to_string(),
            ..Default::default()
        }],
        shelves: vec![EditorialShelf {
            title: "最近添加".to_string(),
            subtitle: String::new(),
            kind: EditorialShelfKind::SquareShelf,
            items: vec![EditorialItem {
                id: "alb-1".to_string(),
                kind: "local-album".to_string(),
                play_kind: "local-album".to_string(),
                title: "叶惠美".to_string(),
                ..Default::default()
            }],
        }],
        ..Default::default()
    };
    let mut matched = HashMap::new();
    matched.insert("local:abc".to_string(), good_url.to_string());
    let patched = apply_matched_covers_to_bundle(&mut bundle, &matched);
    assert_eq!(patched, 4);
    assert_eq!(bundle.songs[0].artwork_url.as_deref(), Some(good_url));
    assert_eq!(bundle.albums[0].artwork_url.as_deref(), Some(good_url));
    assert_eq!(bundle.artists[0].artwork_url.as_deref(), Some(good_url));
    assert_eq!(bundle.shelves[0].items[0].artwork_url, good_url);

    set_test_cover_cache_path_override(None);
    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_dir_image_inventory_corrupt_fallback_and_multidisc_parent_cover() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_dir_inv_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(9)
    ));
    let album_root = tmp_dir.join("MultiDiscAlbum");
    let cd1_dir = album_root.join("CD1");
    fs::create_dir_all(&cd1_dir).expect("create cd1 dir");

    let mut valid_png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    valid_png.extend_from_slice(b"PARENT_VALID_PNG");
    let mut stem_png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    stem_png.extend_from_slice(b"STEM_VALID_PNG!!");

    // Parent album dir has a corrupt `cover.jpg` AND a valid `folder.png` -> must fall through to `folder.png`
    fs::write(album_root.join("cover.jpg"), b"not actually a valid jpeg file header").expect("write bad cover");
    fs::write(album_root.join("folder.png"), &valid_png).expect("write valid folder.png");

    // CD1 has track A (no stem cover -> inherits parent `folder.png` via cached DirImageInventory)
    // and track B (corrupt `.jpg` + valid `.png` stem -> must fall through to valid `.png` stem)
    let track_a = cd1_dir.join("01 - Overture.wav");
    let track_b = cd1_dir.join("02 - Finale.wav");
    fs::write(&track_a, build_test_wav(44_100, 2, 16, 1)).expect("write track a");
    fs::write(&track_b, build_test_wav(44_100, 2, 16, 1)).expect("write track b");
    fs::write(cd1_dir.join("02 - Finale.jpg"), b"corrupt stem jpeg payload bytes").expect("write bad stem jpg");
    fs::write(cd1_dir.join("02 - Finale.png"), &stem_png).expect("write good stem png");

    let mut dir_cache: HashMap<String, DirImageInventory> = HashMap::new();
    let art_a = find_local_artwork_for_path(&track_a, None, &mut dir_cache)
        .expect("CD1 track A must resolve parent folder cover");
    let art_b = find_local_artwork_for_path(&track_b, None, &mut dir_cache)
        .expect("CD1 track B must fall through corrupt .jpg to valid .png stem");

    assert!(art_a.starts_with("local-art://dir-"));
    assert!(art_b.starts_with("local-art://stem-"));
    assert_ne!(art_a, art_b);
    // Both `CD1` and `MultiDiscAlbum` are now cached in `dir_cache` (exact 2 entries, zero extra read_dir!)
    assert_eq!(dir_cache.len(), 2);

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_id3_gbk_vs_latin1_and_compact_filename_parsing() {
    // 1. GBK-encoded Chinese in ID3v2 enc=0 decodes cleanly to UTF-8 ("周杰伦 - 晴天")
    let gbk_bytes: &[u8] = &[
        0xD6, 0xDC, 0xBD, 0xDC, 0xC2, 0xD7, b' ', b'-', b' ', 0xC7, 0xE7, 0xCC, 0xEC,
    ];
    assert_eq!(decode_id3_latin1_or_gbk(gbk_bytes), "周杰伦 - 晴天");
    // Western European ISO-8859-1 stays preserved without garbling
    let cafe_latin1 = [b'C', b'a', b'f', 0xE9];
    assert_eq!(decode_id3_latin1_or_gbk(&cafe_latin1), "Café");
    let bjork_latin1 = [b'B', b'j', 0xF6, b'r', b'k'];
    assert_eq!(decode_id3_latin1_or_gbk(&bjork_latin1), "Björk");

    // 2. Compact `Artist-Title` / `Artist_Title` splits cleanly without breaking hyphenated words
    let (tr1, ar1, ti1) = split_artist_title_from_stem("周杰伦-晴天");
    assert_eq!(tr1, None);
    assert_eq!(ar1.as_deref(), Some("周杰伦"));
    assert_eq!(ti1, "晴天");

    let (tr2, ar2, ti2) = split_artist_title_from_stem("03. 周杰伦_七里香");
    assert_eq!(tr2, Some(3));
    assert_eq!(ar2.as_deref(), Some("周杰伦"));
    assert_eq!(ti2, "七里香");

    // Hyphenated song titles / numeric dates / Hi-Res must NOT be split as artist-title
    let (_, ar3, ti3) = split_artist_title_from_stem("Anti-Hero");
    assert_eq!(ar3, None);
    assert_eq!(ti3, "Anti-Hero");

    let (_, ar4, ti4) = split_artist_title_from_stem("2024-01-01 Live");
    assert_eq!(ar4, None);
    assert!(ti4.contains("2024-01-01"));
}

#[test]
fn test_single_image_folder_cover_fallback_and_generic_dir_rejection() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_single_img_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(11)
    ));
    let album_dir = tmp_dir.join("叶惠美");
    let generic_dir = tmp_dir.join("Downloads");
    fs::create_dir_all(&album_dir).expect("create album dir");
    fs::create_dir_all(&generic_dir).expect("create generic dir");

    let mut valid_png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    valid_png.extend_from_slice(b"SINGLE_IMG_PNG!!");

    // Non-generic album folder with a single custom-named image (`叶惠美.png`) -> accepted!
    let track_album = album_dir.join("01 - 晴天.wav");
    fs::write(&track_album, build_test_wav(44_100, 2, 16, 1)).expect("write album wav");
    fs::write(album_dir.join("叶惠美.png"), &valid_png).expect("write single cover");

    // Generic folder (`Downloads`) with an unrelated single image -> MUST be rejected!
    let track_dl = generic_dir.join("random_song.wav");
    fs::write(&track_dl, build_test_wav(44_100, 2, 16, 1)).expect("write dl wav");
    fs::write(generic_dir.join("screenshot.png"), &valid_png).expect("write screenshot");

    let mut dir_cache = HashMap::new();
    let art_album = find_local_artwork_for_path(&track_album, None, &mut dir_cache)
        .expect("single image in dedicated album dir must be adopted");
    assert!(art_album.starts_with("local-art://dir-"));

    let art_dl = find_local_artwork_for_path(&track_dl, None, &mut dir_cache);
    assert!(
        art_dl.is_none(),
        "single arbitrary image inside generic Downloads folder must not be adopted"
    );

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_online_cover_key_isolation_trad_simp_scoring_and_cache_clearing() {
    // 1. `album_from_tag == false` uses `trk:` key so unrelated songs in the same folder never collide
    let k1 = make_online_cover_lookup_key_ex("晴天", "周杰伦", "我的音乐", false).unwrap();
    let k2 = make_online_cover_lookup_key_ex("七里香", "周杰伦", "我的音乐", false).unwrap();
    assert!(k1.starts_with("trk:"));
    assert!(k2.starts_with("trk:"));
    assert_ne!(k1, k2);

    let k_tag = make_online_cover_lookup_key_ex("晴天", "周杰伦", "叶惠美", true).unwrap();
    assert!(k_tag.starts_with("alb:"));

    // 2. Trad/Simp scoring + unknown artist relaxed threshold (>= 0.74)
    let good_url = "https://p2.music.126.net/test_cover_600.jpg";
    let score_ts = score_online_cover_candidate(
        "晴天",
        "周杰倫",
        "葉惠美",
        269.0,
        "晴天",
        "周杰伦",
        "叶惠美",
        269.0,
        good_url,
    );
    assert!(
        score_ts >= ONLINE_COVER_MATCH_THRESHOLD,
        "Trad/Simp match must exceed threshold, got {score_ts}"
    );

    let score_no_artist = score_online_cover_candidate(
        "晴天",
        "未知艺人",
        "未知专辑",
        269.0,
        "晴天",
        "周杰伦",
        "叶惠美",
        269.0,
        good_url,
    );
    assert!(
        score_no_artist >= ONLINE_COVER_MATCH_NO_ARTIST_THRESHOLD,
        "exact title + exact duration with 未知艺人 must exceed 0.74 threshold, got {score_no_artist}"
    );

    // 3. Clearing negative cache vs clearing single track cache in isolated temp file
    let tmp_dir = std::env::temp_dir().join(format!(
        "amlight_cov_clear_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(13)
    ));
    fs::create_dir_all(&tmp_dir).expect("create tmp dir");
    let cache_path = tmp_dir.join("local_cover_cache.json");
    set_test_cover_cache_path_override(Some(cache_path.clone()));

    let mut file = LocalCoverCacheFile {
        version: LOCAL_COVER_CACHE_VERSION,
        entries: HashMap::new(),
    };
    let now = unix_now_secs();
    let key_pos = make_online_cover_lookup_key_ex("稻香", "周杰伦", "魔杰座", true).unwrap();
    let key_neg = make_online_cover_lookup_key_ex("测试未命中", "歌手甲", "专辑乙", true).unwrap();
    file.entries.insert(
        key_pos.clone(),
        LocalCoverCacheEntry {
            url: Some(good_url.to_string()),
            source: "netease".to_string(),
            updated_at: now,
            last_used_at: now,
        },
    );
    file.entries.insert(
        key_neg.clone(),
        LocalCoverCacheEntry {
            url: None,
            source: String::new(),
            updated_at: now,
            last_used_at: now,
        },
    );
    save_cover_cache_file_to_path(&cache_path, &file).expect("save cache");
    if let Ok(mut st) = LOCAL_COVER_CACHE.lock() {
        st.loaded_path = None;
        st.file = LocalCoverCacheFile::default();
    }

    let removed_neg = clear_negative_cover_cache();
    assert_eq!(removed_neg, 1);
    let reloaded = load_cover_cache_file_from_path(&cache_path);
    assert!(reloaded.entries.contains_key(&key_pos));
    assert!(!reloaded.entries.contains_key(&key_neg));

    clear_cover_cache_for_track("稻香", "周杰伦", "魔杰座", None);
    let reloaded2 = load_cover_cache_file_from_path(&cache_path);
    assert!(!reloaded2.entries.contains_key(&key_pos));

    set_test_cover_cache_path_override(None);
    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_numeric_titles_preserved_and_explicit_track_separators_stripped() {
    // Legitimate numeric titles MUST NEVER be stripped
    assert_eq!(
        parse_filename_fallback("21 Guns"),
        (None, None, "21 Guns".to_string())
    );
    assert_eq!(
        parse_filename_fallback("1989"),
        (None, None, "1989".to_string())
    );
    assert_eq!(
        parse_filename_fallback("99 Red Balloons"),
        (None, None, "99 Red Balloons".to_string())
    );
    assert_eq!(
        parse_filename_fallback("3.14"),
        (None, None, "3.14".to_string())
    );
    assert_eq!(
        parse_filename_fallback("9-5"),
        (None, None, "9-5".to_string())
    );
    assert_eq!(clean_cover_query_text("21 Guns"), "21 Guns");
    assert_eq!(clean_cover_query_text("1989"), "1989");
    assert_eq!(clean_cover_query_text("21 Guns [FLAC]"), "21 Guns");
    assert_eq!(clean_cover_query_text("1989 (Hi-Res)"), "1989");

    // Explicit track separators MUST strip ONLY the track number prefix
    assert_eq!(
        parse_filename_fallback("01 - 21 Guns"),
        (Some(1), None, "21 Guns".to_string())
    );
    assert_eq!(
        parse_filename_fallback("03. Track Name"),
        (Some(3), None, "Track Name".to_string())
    );
    assert_eq!(
        parse_filename_fallback("01_21 Guns"),
        (Some(1), None, "21 Guns".to_string())
    );
    assert_eq!(
        parse_filename_fallback("01、晴天"),
        (Some(1), None, "晴天".to_string())
    );
    assert_eq!(clean_cover_query_text("01 - 21 Guns"), "21 Guns");
    assert_eq!(clean_cover_query_text("03. Track Name"), "Track Name");
    assert_eq!(clean_cover_query_text("01_21 Guns"), "21 Guns");
    assert_eq!(clean_cover_query_text("01、晴天 [24bit]"), "晴天");
    assert_eq!(
        clean_cover_query_text("01 - Green Day - 21 Guns"),
        "Green Day - 21 Guns"
    );
}

#[test]
fn test_sylt_word_level_vs_line_level_and_syllable_frame_priority() {
    // 1. Word-level SYLT with distinct word timestamps emits enhanced `<mm:ss.xx>` LRC
    let mut sylt_word = vec![3u8]; // UTF-8
    sylt_word.extend_from_slice(b"eng");
    sylt_word.push(2); // ms
    sylt_word.push(1); // lyrics
    sylt_word.push(0); // empty descriptor
    sylt_word.extend_from_slice(b"Hel\0");
    sylt_word.extend_from_slice(&1_000u32.to_be_bytes());
    sylt_word.extend_from_slice(b"lo\0");
    sylt_word.extend_from_slice(&1_500u32.to_be_bytes());
    sylt_word.extend_from_slice(b"\n\0");
    sylt_word.extend_from_slice(&2_200u32.to_be_bytes());
    let parsed_word_raw = parse_id3_sylt_payload(&sylt_word).expect("word sylt");
    let parsed_word = crate::lyrics::parse_any_lyrics_file(&parsed_word_raw).expect("parse word");
    assert!(parsed_word.is_syllable_synced);
    assert_eq!(parsed_word.lines[0].text, "Hello");
    assert_eq!(parsed_word.lines[0].syllables.len(), 2);
    assert!((parsed_word.lines[0].syllables[1].end_sec - 2.2).abs() < 0.02);

    // 2. Line-level SYLT with trailing whitespace chunk at same timestamp MUST NOT fake word sync
    let mut sylt_fake = vec![3u8];
    sylt_fake.extend_from_slice(b"eng");
    sylt_fake.push(2);
    sylt_fake.push(1);
    sylt_fake.push(0);
    sylt_fake.extend_from_slice(b"Line one\0");
    sylt_fake.extend_from_slice(&1_000u32.to_be_bytes());
    sylt_fake.extend_from_slice(b" \0");
    sylt_fake.extend_from_slice(&1_000u32.to_be_bytes());
    sylt_fake.extend_from_slice(b"\nLine two\0");
    sylt_fake.extend_from_slice(&4_000u32.to_be_bytes());
    let parsed_line_raw = parse_id3_sylt_payload(&sylt_fake).expect("line sylt");
    let parsed_line = crate::lyrics::parse_any_lyrics_file(&parsed_line_raw).expect("parse line");
    assert!(
        !parsed_line.is_syllable_synced,
        "line-level SYLT with whitespace/duplicate timestamps must stay line-only"
    );

    // 3. When ID3v2 has line-only SYLT + syllable-synced USLT (YRC), syllable-synced USLT wins
    let f_sylt_line = make_id3_frame_v23(b"SYLT", &sylt_fake);
    let mut uslt_yrc = vec![3u8];
    uslt_yrc.extend_from_slice(b"zho");
    uslt_yrc.push(0);
    uslt_yrc.extend_from_slice("[1000,2000](1000,1000,0)逐(2000,1000,0)字".as_bytes());
    let f_uslt_yrc = make_id3_frame_v23(b"USLT", &uslt_yrc);
    let mut body = Vec::new();
    body.extend_from_slice(&f_sylt_line);
    body.extend_from_slice(&f_uslt_yrc);
    let mut id3 = Vec::new();
    id3.extend_from_slice(b"ID3");
    id3.extend_from_slice(&[3, 0, 0]);
    id3.extend_from_slice(&encode_synchsafe(body.len() as u32));
    id3.extend_from_slice(&body);
    let extracted = extract_id3v2_lyrics_bytes(&id3).expect("extract id3");
    assert!(looks_like_syllable_synced_lyrics_text(&extracted));
    assert!(extracted.contains("逐"));
}

#[test]
fn local_media_file_size_formatting_and_bundle_metadata_exposure() {
    assert_eq!(format_file_size_mb(0), "--");
    assert_eq!(format_file_size_mb(512), "512B");
    assert_eq!(format_file_size_mb(845 * 1024), "845K");
    assert_eq!(format_file_size_mb((12.4 * 1024.0 * 1024.0) as u64), "12.4M");
    assert_eq!(format_file_size_mb((90.2 * 1024.0 * 1024.0) as u64), "90.2M");
    assert_eq!(
        format_file_size_mb((1.25 * 1024.0 * 1024.0 * 1024.0) as u64),
        "1.25G"
    );

    assert_eq!(
        extract_parent_folder_from_track_id("local:D:\\Music\\Lossless\\01.flac").as_deref(),
        Some("D:\\Music\\Lossless")
    );
    assert_eq!(
        extract_parent_folder_from_track_id("local:0123456789abcdef0123"),
        None
    );

    // DiskIndexEntry backward compatibility when legacy cache omits `file_size`
    let legacy_json = r#"{"mtime_secs":100,"title":"Legacy","artist":"Art","album":"Alb","track_number":null,"year":null,"duration_sec":120.0,"sample_rate":44100,"bit_depth":16,"bitrate_kbps":320,"codec":"FLAC","audio_traits":[],"artwork_url":null}"#;
    let parsed: DiskIndexEntry = serde_json::from_str(legacy_json).expect("legacy DiskIndexEntry");
    assert_eq!(parsed.file_size, 0);

    // Real scan populates `track_file_sizes`, `track_folder_paths`, and `find_local_track_file_size`
    let tmp = std::env::temp_dir().join(format!(
        "amlight_local_size_meta_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(11)
    ));
    let sub_dir = tmp.join("StudioMaster");
    fs::create_dir_all(&sub_dir).expect("mkdir");
    let wav_path = sub_dir.join("01 - Horizon.wav");
    let payload = vec![0u8; 4096];
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + payload.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&44_100u32.to_le_bytes());
    wav.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    wav.extend_from_slice(&payload);
    fs::write(&wav_path, &wav).expect("write wav");

    let src = LocalNasSource {
        id: make_source_id(LocalSourceKind::LocalFolder, &tmp.to_string_lossy()),
        name: "TestSize".to_string(),
        kind: LocalSourceKind::LocalFolder,
        path_or_url: tmp.to_string_lossy().to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    };
    let (recs, pls, warns, _) = scan_local_and_smb_sources_with_index(vec![src.clone()], None);
    let snap = build_snapshot(&[src], "fp-size-test".to_string(), recs, pls, Vec::new(), warns);
    assert_eq!(snap.bundle.songs.len(), 1);
    let tid = &snap.bundle.songs[0].id;
    assert_eq!(
        snap.bundle.track_file_sizes.get(tid).copied(),
        Some(wav.len() as u64)
    );
    assert_eq!(find_local_track_file_size(tid), Some(wav.len() as u64));
    let folder = snap
        .bundle
        .track_folder_paths
        .get(tid)
        .expect("folder path");
    assert!(folder.ends_with("StudioMaster"), "unexpected folder: {folder}");
    assert_eq!(find_local_track_folder_path(tid).as_deref(), Some(folder.as_str()));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn watch_events_cover_dotted_folders_and_cover_images() {
    let dir = std::env::temp_dir().join(format!("amlight_watch_classify_{}", std::process::id()));
    fs::create_dir_all(dir.join("Live. 2")).unwrap();
    let spec = WatchSpec {
        canonical_key: canonical_path_key(&dir),
        path: dir.clone(),
        recursive: true,
        watch_audio: true,
        watch_lyrics: true,
    };
    let hits = |removed: bool, name: &str| {
        let (mut audio, mut lyrics) = (false, false);
        classify_watch_relative_path(&spec, removed, name, &mut audio, &mut lyrics);
        (audio, lyrics)
    };
    assert_eq!(hits(true, "Vol. 1"), (true, true));
    assert_eq!(hits(true, "Best Of [2020.05]"), (true, true));
    assert_eq!(hits(false, "Live. 2"), (true, true));
    assert_eq!(hits(false, "Vol. 1"), (false, false));
    assert_eq!(hits(true, "song.flac.tmp"), (false, false));
    assert_eq!(hits(false, r"Album\cover.jpg"), (true, false));
    let _ = fs::remove_dir_all(&dir);
}

fn id3_text(id: &[u8; 4], enc: u8, text: &[u8]) -> Vec<u8> {
    let mut frame = id.to_vec();
    frame.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
    frame.extend_from_slice(&[0, 0, enc]);
    frame.extend_from_slice(text);
    frame
}

fn id3_tag(version: u8, frames: &[Vec<u8>]) -> Vec<u8> {
    let body = frames.concat();
    let n = body.len() as u32;
    let size = [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
    [b"ID3".as_slice(), &[version, 0, 0], &size, &body].concat()
}

#[test]
fn id3_reads_disc_album_artist_and_every_artist() {
    let mut meta = ParsedAudioMeta::default();
    let tag = id3_tag(
        4,
        &[
            id3_text(b"TPE1", 3, "周杰伦\0费玉清".as_bytes()),
            b"TCOM\0\0\0\0\0\0".to_vec(),
            id3_text(b"TPE2", 3, "周杰伦".as_bytes()),
            id3_text(b"TPOS", 0, b"2/3"),
            id3_text(b"TCMP", 0, b"1"),
            id3_text(b"TRCK", 0, b"07/12"),
        ],
    );
    parse_id3v2_bytes(&tag, &mut meta);
    assert_eq!(meta.artist.as_deref(), Some("周杰伦 / 费玉清"));
    assert_eq!(meta.album_artist.as_deref(), Some("周杰伦"));
    assert_eq!((meta.disc_number, meta.track_number), (Some(2), Some(7)));
    assert!(meta.compilation);

    let utf16: Vec<u8> = "\u{FEFF}A\0\u{FEFF}B".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut meta = ParsedAudioMeta::default();
    parse_id3v2_bytes(&id3_tag(4, &[id3_text(b"TPE1", 1, &utf16)]), &mut meta);
    assert_eq!(meta.artist.as_deref(), Some("A / B"));
}

#[test]
fn id3v24_with_plain_frame_sizes_keeps_the_frames_after_a_long_one() {
    // 256 bytes written as a plain number read as 128 when taken for a synchsafe one.
    let long = id3_text(b"TIT2", 0, &[b'x'; 255]);
    assert_eq!(long[4..8], [0, 0, 1, 0]);
    let mut meta = ParsedAudioMeta::default();
    parse_id3v2_bytes(&id3_tag(4, &[long, id3_text(b"TALB", 0, b"Album")]), &mut meta);
    assert_eq!(meta.title.map(|t| t.len()), Some(255));
    assert_eq!(meta.album.as_deref(), Some("Album"));
}

#[test]
fn text_without_a_byte_order_mark_is_read_in_the_right_order() {
    let be: Vec<u8> = "Song".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let le: Vec<u8> = "Song".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(decode_id3_text(1, &be), "Song");
    assert_eq!(decode_id3_text(1, &le), "Song");
    assert_eq!(decode_id3_text(2, &be), "Song");
    let one: Vec<u8> = "一生".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(decode_id3_text(1, &one), "一生");
    let marked: Vec<u8> = "\u{FEFF}晴天".encode_utf16().flat_map(u16::to_be_bytes).collect();
    assert_eq!(decode_id3_text(2, &marked), "晴天");
}

#[test]
fn shift_jis_tags_are_readable_and_others_stay_as_they_are() {
    // "さくら", "千本桜", "Love ソング" in Shift-JIS.
    assert_eq!(decode_id3_latin1_or_gbk(b"\x82\xB3\x82\xAD\x82\xE7"), "さくら");
    assert_eq!(decode_id3_latin1_or_gbk(b"\x90\xE7\x96\x7B\x8D\xF7"), "千本桜");
    assert_eq!(decode_id3_latin1_or_gbk(b"Love \x83\x5C\x83\x93\x83\x4F"), "Love ソング");
    // "七里香" in GBK, and Western names.
    assert_eq!(decode_id3_latin1_or_gbk(b"\xC6\xDF\xC0\xEF\xCF\xE3"), "七里香");
    assert_eq!(decode_id3_latin1_or_gbk(b"Mot\xF6rhead"), "Motörhead");
    assert_eq!(decode_id3_latin1_or_gbk(b"H\xE4agen D\xF8ds"), "Häagen Døds");
}

#[test]
fn every_artist_field_of_a_flac_is_kept() {
    let mut block = 0u32.to_le_bytes().to_vec();
    let fields = ["ARTIST=A", "ARTIST=B", "ALBUMARTIST=A", "DISCNUMBER=2/2", "COMPILATION=0"];
    block.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    for f in fields {
        block.extend_from_slice(&(f.len() as u32).to_le_bytes());
        block.extend_from_slice(f.as_bytes());
    }
    let mut meta = ParsedAudioMeta::default();
    parse_vorbis_comment_block(&block, &mut meta);
    assert_eq!(meta.artist.as_deref(), Some("A / B"));
    assert_eq!(meta.album_artist.as_deref(), Some("A"));
    assert_eq!(meta.disc_number, Some(2));
    assert!(!meta.compilation);
}

fn album_song(dir: &str, album: &str, artist: &str, no: u32) -> TrackRecord {
    let path = PathBuf::from(format!(r"D:\Music\{dir}\{no:02}.mp3"));
    let folder_name = dir.rsplit('\\').next().unwrap().to_string();
    TrackRecord {
        track: AgentTrackInput {
            id: format!("{dir}/{artist}/{no}"),
            catalog_id: None,
            kind: None,
            name: format!("{artist} {no}"),
            artist_name: artist.to_string(),
            album_name: album.to_string(),
            duration_sec: 1.0,
            artwork_url: None,
            audio_traits: Vec::new(),
        },
        track_number: Some(no),
        disc_number: disc_subfolder_number(&folder_name),
        folder_id: dir.to_string(),
        folder_name,
        album_from_tag: true,
        local_path: Some(path),
        ..Default::default()
    }
}

fn snapshot_of(records: Vec<TrackRecord>) -> CachedSnapshot {
    build_snapshot(&[], String::new(), records, Vec::new(), Vec::new(), Vec::new())
}

fn album_song_ids(snap: &CachedSnapshot, card: &LocalCard) -> Vec<String> {
    snap.album_tracks[&card.id].1.iter().map(|&i| snap.records[i].track.id.clone()).collect()
}

#[test]
fn discs_of_an_album_follow_each_other() {
    let snap = snapshot_of(vec![
        album_song(r"X\CD2", "Double", "A", 1),
        album_song(r"X\CD1", "Double", "A", 2),
        album_song(r"X\CD2", "Double", "A", 2),
        album_song(r"X\CD1", "Double", "A", 1),
    ]);
    assert_eq!(snap.bundle.albums.len(), 1);
    assert_eq!(
        album_song_ids(&snap, &snap.bundle.albums[0]),
        [r"X\CD1/A/1", r"X\CD1/A/2", r"X\CD2/A/1", r"X\CD2/A/2"]
    );
}

#[test]
fn albums_with_the_same_name_by_two_artists_stay_apart() {
    let snap = snapshot_of(vec![
        album_song(r"Queen\GH", "Greatest Hits", "Queen", 1),
        album_song(r"Queen\GH", "Greatest Hits", "Queen / David Bowie", 2),
        album_song(r"ABBA\GH", "Greatest Hits", "ABBA", 1),
        album_song(r"ABBA\GH", "Greatest Hits", "ABBA", 2),
    ]);
    let mut subtitles: Vec<&str> =
        snap.bundle.albums.iter().map(|c| c.subtitle.as_str()).collect();
    subtitles.sort_unstable();
    assert_eq!(subtitles, ["ABBA · 2 首", "Queen · 2 首"]);
    for artist in &snap.bundle.artists {
        assert_eq!(snap.artist_tracks[&artist.id].2.len(), 1);
    }
}

#[test]
fn a_compilation_is_one_album() {
    // One folder and no album artist.
    let snap = snapshot_of(vec![
        album_song("Now", "Now 50", "A", 1),
        album_song("Now", "Now 50", "B", 2),
        album_song("Now", "Now 50", "C", 3),
    ]);
    assert_eq!(snap.bundle.albums.len(), 1);
    assert_eq!(snap.bundle.albums[0].subtitle, "群星 · 3 首");
    // A folder per artist, with the album artist tag.
    let mut songs = vec![
        album_song("A", "Now 50", "A", 1),
        album_song("B", "Now 50", "B", 1),
        album_song("C", "Now 50", "C", 3),
    ];
    for s in &mut songs {
        s.album_artist = Some("Various Artists".to_string());
    }
    let snap = snapshot_of(songs);
    assert_eq!(snap.bundle.albums.len(), 1);
    assert_eq!(snap.bundle.albums[0].subtitle, "Various Artists · 3 首");
    // The id of an album with a unique name does not depend on its artists.
    assert_eq!(
        snap.bundle.albums[0].id,
        format!("alb-{}", &md5_hex(b"now 50")[..16])
    );
}

#[test]
fn playlist_paths_through_a_parent_folder_lead_to_the_scanned_song() {
    let dir = crate::paths::ScopedTestDataDir::temp_unique("m3u_parent");
    let (songs, lists) = (dir.root().join("Songs"), dir.root().join("Lists"));
    fs::create_dir_all(&songs).unwrap();
    fs::create_dir_all(&lists).unwrap();
    fs::write(songs.join("a.wav"), build_test_wav(44_100, 2, 16, 1)).unwrap();
    fs::write(lists.join("mix.m3u8"), "..\\Songs\\a.wav\n").unwrap();
    let src = LocalNasSource {
        id: "s".to_string(),
        path_or_url: dir.root().to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
        ..Default::default()
    };
    let (records, lists, _, extra) =
        scan_local_and_smb_sources_with_index(vec![src], None);
    assert_eq!(records.len(), 1);
    assert!(extra.is_empty());
    assert_eq!(lists[0].tracks[0].id, records[0].track.id);
}

#[test]
fn western_apostrophes_are_not_read_as_kanji() {
    for (raw, want) in [
        (&b"Don\x92t Think Twice, It\x92s All Right"[..], "Don’t Think Twice, It’s All Right"),
        (b"\x91Cause I\x92m a Man", "‘Cause I’m a Man"),
        (b"Rock \x91n\x92 Roll Ain\x92t Noise", "Rock ‘n’ Roll Ain’t Noise"),
        (b"Wait\x85what\x85now", "Wait…what…now"),
    ] {
        assert_eq!(decode_id3_latin1_or_gbk(raw), want);
    }
    // "天地", "本田" and "DJ 地地" in Shift-JIS consist of the same first bytes.
    assert_eq!(decode_id3_latin1_or_gbk(b"\x93\x56\x92\x6E"), "天地");
    assert_eq!(decode_id3_latin1_or_gbk(b"\x96\x7B\x93\x63"), "本田");
    assert_eq!(decode_id3_latin1_or_gbk(b"DJ \x92\x6E\x92\x6E"), "DJ 地地");
}

#[test]
fn a_compilation_stays_one_album_whatever_its_album_artists_say() {
    let artists = ["周杰伦", "蔡依林", "林俊杰", "王力宏"];
    let albums = |owners: [Option<&str>; 4], flagged: [bool; 4], numbers: [u32; 4]| {
        let songs = (0..4).map(|i| {
            let mut song = album_song("OST", "电影原声带", artists[i], numbers[i]);
            song.album_artist = owners[i].map(str::to_string);
            song.compilation = flagged[i];
            song
        });
        let snap = snapshot_of(songs.collect());
        let mut cards: Vec<String> =
            snap.bundle.albums.iter().map(|c| c.subtitle.clone()).collect();
        cards.sort();
        cards
    };
    let own = artists.map(Some);
    let one = albums([None; 4], [false; 4], [1, 2, 3, 4]);
    assert_eq!(one.len(), 1);
    assert_eq!(albums(own, [false; 4], [1, 2, 3, 4]), one, "each song names its own artist");
    assert_eq!(albums(own, [false, true, false, true], [1, 2, 3, 4]), one);
    let mixed = [Some("Various Artists"), Some("群星"), None, None];
    assert_eq!(albums(mixed, [false, false, true, true], [1, 2, 3, 4]).len(), 1);
    // Two artists with a first song each: albums that only share a name and a folder.
    assert_eq!(albums(own, [false; 4], [1, 1, 2, 2]).len(), 4);
}

#[test]
fn a_song_by_two_artists_is_listed_under_both() {
    let snap = snapshot_of(vec![
        album_song("X", "One", "周杰伦", 1),
        album_song("X", "One", "周杰伦 / 费玉清", 2),
        album_song("Y", "Two", "AC/DC", 1),
        album_song("Z", "Three", "A / A", 1),
    ]);
    let mut artists: Vec<(String, usize)> = (snap.bundle.artists.iter())
        .map(|c| (c.title.clone(), snap.artist_tracks[&c.id].1.len()))
        .collect();
    artists.sort();
    let want = [("A", 1), ("AC/DC", 1), ("周杰伦", 2), ("费玉清", 1)];
    assert_eq!(artists, want.map(|(name, n)| (name.to_string(), n)));
}

fn test_source(kind: LocalSourceKind, path_or_url: &str) -> LocalNasSource {
    LocalNasSource {
        id: make_source_id(kind, path_or_url),
        name: "Test".to_string(),
        kind,
        path_or_url: path_or_url.to_string(),
        username: String::new(),
        password: String::new(),
        enabled: true,
        recursive: true,
    }
}

#[test]
fn songs_of_an_unplugged_drive_stay_and_those_of_a_deleted_folder_go() {
    let dir = std::env::temp_dir().join(format!("amlight_offline_{}", std::process::id()));
    let music = dir.join("Music");
    let index = dir.join("index.json");
    fs::create_dir_all(music.join("Album")).unwrap();
    fs::write(music.join("Album").join("01 Song.wav"), build_test_wav(44_100, 2, 16, 1)).unwrap();
    let here = test_source(LocalSourceKind::LocalFolder, music.to_str().unwrap());
    let scan = |src: &LocalNasSource| {
        scan_local_and_smb_sources_with_index(vec![src.clone()], Some(index.clone()))
    };
    assert_eq!(scan(&here).0.len(), 1);

    // The same library on a drive that is not there.
    let mut saved = load_disk_index_from_path(&index);
    let (root, root_key) = (music.to_str().unwrap().to_string(), canonical_path_key(&music));
    let moved: HashMap<String, DiskIndexEntry> = (saved.entries.iter())
        .map(|(key, e)| {
            let mut e = e.clone();
            e.path = e.path.map(|p| p.replace(&root, r"Q:\Music"));
            (key.replace(&root_key, r"q:\music"), e)
        })
        .collect();
    saved.entries.extend(moved);
    save_disk_index_to_path(&index, &saved).unwrap();
    let away = test_source(LocalSourceKind::LocalFolder, r"Q:\Music");
    for _ in 0..2 {
        let (records, _, warnings, _) = scan(&away);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].source_id, away.id);
        assert_eq!(records[0].local_path.as_deref(), Some(Path::new(r"Q:\Music\Album\01 Song.wav")));
        assert_eq!(records[0].folder_name, "Album");
        assert_eq!(warnings.len(), 1);
    }

    fs::write(music.join("Album").join("02 Song.wav"), build_test_wav(44_100, 2, 16, 1)).unwrap();
    assert_eq!(scan(&here).0.len(), 2);
    fs::remove_dir_all(&music).unwrap();
    assert!(scan(&here).0.is_empty(), "the drive is there, the folder was deleted");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sources_are_found_by_the_drive_they_are_on() {
    let on_e = test_source(LocalSourceKind::LocalFolder, r"E:\Music");
    let share = test_source(LocalSourceKind::LocalFolder, r"\\nas\music");
    let mut off = on_e.clone();
    off.enabled = false;
    assert!(has_source_on_drives(&[share.clone(), on_e.clone()], 1 << 4));
    assert!(!has_source_on_drives(&[share, on_e], 1 << 5));
    assert!(!has_source_on_drives(&[off], 1 << 4));
}

/// Serves `folders` songs, each in a folder of its own, until it is told to break off.
async fn webdav_test_server(
    folders: usize,
) -> (String, Arc<AtomicBool>, Arc<std::sync::atomic::AtomicUsize>) {
    webdav_test_server_lasting(folders, usize::MAX).await
}

/// Breaks off by itself after `lasts` answers.
async fn webdav_test_server_lasting(
    folders: usize,
    lasts: usize,
) -> (String, Arc<AtomicBool>, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/dav", listener.local_addr().unwrap());
    let down = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (is_down, count) = (down.clone(), asked.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let is_down =
                count.fetch_add(1, Ordering::Relaxed) >= lasts || is_down.load(Ordering::Relaxed);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                if is_down {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let item = |href: String, dir: bool| {
                    let kind = if dir { "<d:collection/>" } else { "" };
                    format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>{kind}</d:resourcetype></d:prop></d:propstat></d:response>")
                };
                let items: String = if path == "/dav/" {
                    (0..folders).map(|i| item(format!("/dav/a{i}/"), true)).collect()
                } else {
                    item(format!("{path}song.mp3"), false)
                };
                let body = format!("<d:multistatus xmlns:d=\"DAV:\">{items}</d:multistatus>");
                let answer = format!(
                    "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    (url, down, asked)
}

#[tokio::test]
async fn a_server_is_not_asked_about_local_files_and_keeps_its_songs_while_it_is_away() {
    let (url, down, asked) = webdav_test_server(9).await;
    let src = test_source(LocalSourceKind::WebDav, &url);
    let songs = |snap: Arc<CachedSnapshot>| {
        snap.records.iter().filter(|r| r.source_id == src.id).count()
    };
    let sources = [src.clone()];
    assert_eq!(songs(ensure_snapshot(&sources, LocalScan::Everything).await.unwrap()), 9);
    let after_first = asked.load(Ordering::Relaxed);
    assert_eq!(after_first, 10);
    assert_eq!(songs(ensure_snapshot(&sources, LocalScan::Folders).await.unwrap()), 9);
    assert_eq!(asked.load(Ordering::Relaxed), after_first);

    down.store(true, Ordering::Relaxed);
    let away = ensure_snapshot(&sources, LocalScan::Everything).await.unwrap();
    assert_eq!(songs(away), 9);
    assert!(has_unreached_server());
    // Now that it was away, the next change is a reason to ask again.
    let before = asked.load(Ordering::Relaxed);
    assert_eq!(songs(ensure_snapshot(&sources, LocalScan::Folders).await.unwrap()), 9);
    assert!(asked.load(Ordering::Relaxed) > before);
}

#[tokio::test]
async fn a_server_that_goes_away_during_the_scan_is_not_taken_for_a_small_one() {
    let (url, _, asked) = webdav_test_server_lasting(200, 6).await;
    let src = test_source(LocalSourceKind::WebDav, &url);
    assert!(scan_webdav_source(&src).await.is_err());
    assert!(asked.load(Ordering::Relaxed) < 30, "gives up instead of asking for every folder");
}

#[test]
fn damaged_files_are_read_without_a_panic() {
    let mp4_box = |name: &[u8; 4], body: &[u8]| {
        [&(body.len() as u32 + 8).to_be_bytes(), name.as_slice(), body].concat()
    };
    let chunk = |name: &[u8; 4], body: &[u8]| {
        [name.as_slice(), &(body.len() as u32).to_be_bytes(), body].concat()
    };
    let lyrics = id3_text(b"USLT", 3, b"eng\0[00:01.00]one\n[00:02.00]two");
    let sylt = id3_text(b"SYLT", 1, b"eng\x02\x01\xFF\xFE\0\0\xFF\xFEa\0\0\0\0\0\0\x01");
    let picture = [b"\0image/png\0\x03\0".as_slice(), &fake_png_bytes()].concat();
    let id3 = |version| {
        id3_tag(version, &[
            id3_text(b"TPE1", 3, "周杰伦\0费玉清".as_bytes()),
            id3_text(b"TIT2", 1, b"\xFF\xFEa\0b\0"),
            id3_text(b"TRCK", 0, b"3/12"),
            id3_text(b"TXXX", 3, b"replaygain_track_gain\0-7.1 dB"),
            lyrics.clone(),
            sylt.clone(),
            make_id3_frame_v23(b"APIC", &picture),
        ])
    };
    let comments = |entries: &[&str]| {
        let mut out = [&4u32.to_le_bytes(), b"test".as_slice(), &(entries.len() as u32).to_le_bytes()].concat();
        for e in entries {
            out.extend_from_slice(&(e.len() as u32).to_le_bytes());
            out.extend_from_slice(e.as_bytes());
        }
        out
    };
    let comments = comments(&["TITLE=歌", "ARTIST=A", "DATE=2003-07-31", "TRACKNUMBER=1/11", "LYRICS=[00:01.00]one\n[00:02.00]two"]);
    let flac_block = |kind: u8, body: &[u8]| {
        [&[kind], &(body.len() as u32).to_be_bytes()[1..], body].concat()
    };
    let flac_picture = [
        &3u32.to_be_bytes(), &9u32.to_be_bytes(), b"image/png".as_slice(), &0u32.to_be_bytes(),
        &[0; 16], &(fake_png_bytes().len() as u32).to_be_bytes(), &fake_png_bytes(),
    ].concat();
    let stream_info = [0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0x0A, 0xC4, 0x42, 0xF0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let flac = [
        b"fLaC".to_vec(), flac_block(0, &stream_info), flac_block(6, &flac_picture), flac_block(0x84, &comments),
    ].concat();
    let text_atom = |name: &[u8; 4], text: &[u8]| {
        mp4_box(name, &mp4_box(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], text].concat()))
    };
    let ilst = mp4_box(b"ilst", &[
        text_atom(b"\xA9nam", b"Song"),
        text_atom(b"trkn", &[0, 0, 0, 3, 0, 9, 0, 0]),
        text_atom(b"covr", &fake_jpeg_bytes()),
        text_atom(b"\xA9lyr", b"[00:01.00]one\n[00:02.00]two"),
    ].concat());
    let sound = mp4_box(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], mp4_box(b"alac", &[0x11; 64]).as_slice()].concat());
    let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mp4_box(b"minf", &mp4_box(b"stbl", &sound))));
    let udta = mp4_box(b"udta", &mp4_box(b"meta", &[&[0; 4], ilst.as_slice()].concat()));
    let moov = mp4_box(b"moov", &[mp4_box(b"mvhd", &[1; 100]), trak, udta].concat());
    let m4a = [mp4_box(b"ftyp", b"M4A \0\0\0\0M4A "), moov].concat();
    let mut wav = build_test_wav(8_000, 1, 8, 1);
    wav.extend_from_slice(b"id3 ");
    wav.extend_from_slice(&(id3(3).len() as u32).to_le_bytes());
    wav.extend_from_slice(&id3(3));
    let aiff_body = [
        b"AIFF".to_vec(),
        chunk(b"COMM", &[0, 2, 0, 0, 0xAC, 0x44, 0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]),
        chunk(b"NAME", b"Song"),
        chunk(b"ID3 ", &id3(4)),
    ].concat();
    let mp3 = |version| [id3(version), [&[0xFF, 0xFB, 0x90, 0x64], [0u8; 413].as_slice()].concat().repeat(3)].concat();
    let seeds = [
        ("mp3", mp3(3)),
        ("mp3", mp3(4)),
        ("mp3", [id3(2), vec![0xFF, 0xFB]].concat()),
        ("flac", flac),
        ("m4a", m4a),
        ("wav", wav),
        ("aiff", chunk(b"FORM", &aiff_body)),
        ("opus", build_test_ogg_opus_with_picture("Song", "A", "B", &fake_png_bytes())),
    ];

    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    for (ext, whole) in &seeds {
        for round in 0..1500 {
            let mut data = whole.clone();
            // The fields that say how long something is are near the front.
            let reach = if round % 2 == 0 { data.len() } else { data.len().min(200) };
            for _ in 0..1 + random(4) {
                let at = random(reach);
                match random(4) {
                    0 => data[at] = random(256) as u8,
                    1 => {
                        let n = [0u32, 1, 7, 8, 0x7FFF_FFFF, u32::MAX, u32::MAX - 7][random(7)];
                        let end = (at + 4).min(data.len());
                        data[at..end].copy_from_slice(&n.to_be_bytes()[..end - at]);
                    }
                    2 => data[at] ^= 1 << random(8),
                    _ => data.extend_from_within(at..),
                }
            }
            if random(3) == 0 {
                data.truncate(random(data.len()));
            }
            let size = data.len() as u64;
            let mut file = std::io::Cursor::new(data);
            let _ = match *ext {
                "mp3" => parse_mp3_reader(&mut file, size),
                "flac" => parse_flac_reader(&mut file, size),
                "m4a" => parse_mp4_reader(&mut file, size),
                "wav" => parse_wav_reader(&mut file, size),
                "aiff" => parse_aiff_reader(&mut file, size),
                _ => parse_ogg_reader(&mut file, size, ext),
            };
            file.set_position(0);
            let _ = extract_embedded_lyrics_from_reader(&mut file, ext, size);
        }
    }
}
