//! Cue sheets: one audio file that holds several songs is listed as separate songs. Each song
//! plays the same file limited to its part by [`AudioClip`].

use super::*;
use crate::backends::AudioClip;

const CUE_TRACK_MARK: &str = "-cue";

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CueTrack {
    pub number: u32,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub start_sec: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CueFile {
    pub name: String,
    pub tracks: Vec<CueTrack>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CueSheet {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub files: Vec<CueFile>,
}

/// The song is one part of a larger file, so lyrics and tags of that file are not its own.
pub fn is_cue_track_id(track_id: &str) -> bool {
    track_id
        .strip_prefix("local:")
        .and_then(|rest| rest.rsplit_once(CUE_TRACK_MARK))
        .is_some_and(|(hash, n)| {
            hash.len() == 20 && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// `"quoted text"` or a single bare word, and what follows it.
fn take_value(s: &str) -> (Option<String>, &str) {
    let s = s.trim();
    let (value, rest) = match s.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => s.split_once(char::is_whitespace).unwrap_or((s, "")),
    };
    let value = value.trim();
    ((!value.is_empty()).then(|| value.to_string()), rest.trim())
}

/// Text fields may be written without quotes although they contain spaces.
fn text_value(s: &str) -> Option<String> {
    let s = s.trim();
    if s.starts_with('"') {
        take_value(s).0
    } else {
        (!s.is_empty()).then(|| s.to_string())
    }
}

/// `mm:ss:ff` with 75 frames per second.
fn parse_cue_time(s: &str) -> Option<f64> {
    let mut parts = s.trim().split(':').map(|p| p.trim().parse::<u32>().ok());
    let (m, s, f) = (parts.next()??, parts.next()??, parts.next()??);
    (parts.next().is_none() && s < 60 && f < 75)
        .then(|| f64::from(m) * 60.0 + f64::from(s) + f64::from(f) / 75.0)
}

pub(super) fn parse_cue_sheet(text: &str) -> CueSheet {
    let mut sheet = CueSheet::default();
    // The track being read. It joins a file at its INDEX 01: a pregap (INDEX 00) may still sit in
    // the previous file.
    let mut current: Option<CueTrack> = None;
    let mut in_track = false;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{FEFF}');
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match command.to_ascii_uppercase().as_str() {
            "FILE" => {
                if let Some(name) = take_value(rest).0 {
                    sheet.files.push(CueFile { name, tracks: Vec::new() });
                }
            }
            "TRACK" => {
                let (number, kind) = take_value(rest);
                in_track = true;
                current = number
                    .and_then(|n| n.parse().ok())
                    .filter(|_| kind.eq_ignore_ascii_case("AUDIO"))
                    .map(|number| CueTrack { number, ..Default::default() });
            }
            "TITLE" if !in_track => sheet.title = text_value(rest),
            "PERFORMER" if !in_track => sheet.performer = text_value(rest),
            "TITLE" => {
                if let Some(t) = current.as_mut() {
                    t.title = text_value(rest);
                }
            }
            "PERFORMER" => {
                if let Some(t) = current.as_mut() {
                    t.performer = text_value(rest);
                }
            }
            "INDEX" => {
                let (index, time) = take_value(rest);
                if index.and_then(|i| i.parse::<u32>().ok()) == Some(1) {
                    if let (Some(file), Some(start_sec)) =
                        (sheet.files.last_mut(), parse_cue_time(time))
                    {
                        if let Some(track) = current.take() {
                            file.tracks.push(CueTrack { start_sec, ..track });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    sheet
}

/// Finds the audio file a cue sheet means. Sheets often keep the name of the original `.wav` after
/// the audio was converted.
fn find_cue_audio(
    cue_path: &Path,
    file: &CueFile,
    only_file: bool,
    by_path: &HashMap<String, usize>,
) -> Option<usize> {
    let dir = cue_path.parent()?;
    let named = dir.join(&file.name);
    let lookup = |p: &Path| by_path.get(&canonical_path_key(p)).copied();
    let with_other_ext = |p: &Path| {
        LOCAL_AUDIO_EXTENSIONS.iter().find_map(|ext| lookup(&p.with_extension(ext)))
    };
    lookup(&named)
        .or_else(|| with_other_ext(&named))
        .or_else(|| only_file.then(|| with_other_ext(cue_path)).flatten())
}

/// Replaces the record of every audio file that a cue sheet divides with one record per song.
pub(super) fn split_records_by_cue_sheets(
    records: &mut Vec<TrackRecord>,
    cue_files: &[PathBuf],
    disk_index: &mut DiskIndexFile,
    index_dirty: &mut bool,
) {
    if cue_files.is_empty() {
        return;
    }
    let by_path: HashMap<String, usize> = records
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((canonical_path_key(r.local_path.as_ref()?), i)))
        .collect();
    let mut parts: HashMap<usize, Vec<TrackRecord>> = HashMap::new();
    for cue_path in cue_files {
        let Ok(raw) = fs::read(cue_path) else {
            continue;
        };
        let sheet = parse_cue_sheet(&crate::lyrics::decode_sidecar_lyrics_bytes(&raw));
        for file in sheet.files.iter().filter(|f| f.tracks.len() > 1) {
            let only_file = sheet.files.len() == 1;
            let Some(i) = find_cue_audio(cue_path, file, only_file, &by_path) else {
                continue;
            };
            if parts.contains_key(&i) {
                continue;
            }
            let whole = &records[i];
            let ordered = file.tracks.windows(2).all(|w| w[0].start_sec < w[1].start_sec);
            let inside = file.tracks.last().is_some_and(|t| t.start_sec < whole.track.duration_sec);
            if ordered && inside && can_play_in_parts(whole, disk_index, index_dirty) {
                parts.insert(i, cue_track_records(whole, &sheet, file));
            }
        }
    }
    if parts.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(records.len());
    for (i, rec) in records.drain(..).enumerate() {
        match parts.remove(&i) {
            Some(songs) => {
                songs.iter().for_each(store_track_record);
                out.extend(songs);
            }
            None => out.push(rec),
        }
    }
    *records = out;
}

/// Only the built-in decoder can play a part of a file. Whether it reads this file is remembered in
/// the index, so later scans do not open the file again.
fn can_play_in_parts(
    whole: &TrackRecord,
    disk_index: &mut DiskIndexFile,
    index_dirty: &mut bool,
) -> bool {
    let Some(path) = whole.local_path.as_ref() else {
        return false;
    };
    let probe =
        || crate::ogg_decoder::OggAudioReader::open(&path.to_string_lossy(), &whole.file_ext).is_ok();
    match disk_index.entries.get_mut(&canonical_path_key(path)) {
        Some(entry) => *entry.plays_in_parts.get_or_insert_with(|| {
            *index_dirty = true;
            probe()
        }),
        None => probe(),
    }
}

fn cue_track_records(whole: &TrackRecord, sheet: &CueSheet, file: &CueFile) -> Vec<TrackRecord> {
    let file_dur_sec = whole.track.duration_sec;
    file.tracks
        .iter()
        .enumerate()
        .map(|(i, cue)| {
            let clip = AudioClip {
                start_sec: cue.start_sec,
                end_sec: file.tracks.get(i + 1).map(|next| next.start_sec),
                file_dur_sec,
            };
            let mut rec = whole.clone();
            let album = sheet.title.clone();
            rec.album_from_tag |= album.is_some();
            rec.track.id = format!("{}{CUE_TRACK_MARK}{:02}", whole.track.id, cue.number);
            rec.track.album_name = album.unwrap_or_else(|| whole.track.album_name.clone());
            rec.track.name = cue
                .title
                .clone()
                .unwrap_or_else(|| format!("{} {:02}", rec.track.album_name, cue.number));
            rec.track.artist_name = cue
                .performer
                .clone()
                .or_else(|| sheet.performer.clone())
                .unwrap_or_else(|| whole.track.artist_name.clone());
            rec.track.duration_sec = clip.duration_sec();
            rec.track_number = Some(cue.number);
            rec.album_artist = whole.album_artist.clone().or_else(|| sheet.performer.clone());
            rec.file_size_bytes = clip.share_of(whole.file_size_bytes);
            rec.clip = Some(clip);
            rec
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const SHEET: &str = "REM DATE 2003\r\nPERFORMER \"周杰伦\"\r\nTITLE \"叶惠美\"\r\n\
        FILE \"original rip.wav\" WAVE\r\n  TRACK 01 AUDIO\r\n    TITLE \"以父之名\"\r\n\
        \x20   INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    TITLE \"懦夫\"\r\n\
        \x20   PERFORMER \"Guest\"\r\n    INDEX 00 00:00:70\r\n    INDEX 01 00:01:15\r\n\
        \x20 TRACK 03 AUDIO\r\n    INDEX 01 00:02:00\r\n";

    /// Three seconds of 44.1 kHz stereo in which every frame differs from its neighbours.
    pub(in crate::local_media) fn numbered_wav() -> Vec<u8> {
        let frames = 44_100u32 * 3;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + frames * 4).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
        wav.extend_from_slice(b"\x04\0\x10\0data");
        wav.extend_from_slice(&(frames * 4).to_le_bytes());
        for i in 0..frames {
            wav.extend_from_slice(&((i % 30_011) as i16).to_le_bytes());
            wav.extend_from_slice(&((i / 30_011) as i16).to_le_bytes());
        }
        wav
    }

    #[test]
    fn cue_sheet_text_is_parsed() {
        let sheet = parse_cue_sheet(SHEET);
        assert_eq!(sheet.title.as_deref(), Some("叶惠美"));
        assert_eq!(sheet.performer.as_deref(), Some("周杰伦"));
        assert_eq!(sheet.files.len(), 1);
        assert_eq!(sheet.files[0].name, "original rip.wav");
        let tracks = &sheet.files[0].tracks;
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[1].performer.as_deref(), Some("Guest"));
        assert_eq!(tracks[1].start_sec, 1.2, "INDEX 01 counts, not the pregap");
        assert_eq!(tracks[2].title, None);

        // Data tracks are no songs; a pregap in one file and the song in the next belong together.
        let sheet = parse_cue_sheet(
            "FILE a.wav WAVE\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nTRACK 02 AUDIO\n\
             TITLE Bare words\nINDEX 00 01:00:00\nFILE b.wav WAVE\nINDEX 01 00:00:00\nINDEX 01 x",
        );
        assert!(sheet.files[0].tracks.is_empty());
        assert_eq!(sheet.files[1].tracks[0].title.as_deref(), Some("Bare words"));
        assert_eq!(parse_cue_time("80:59:74"), Some(4859.0 + 74.0 / 75.0));
        assert_eq!(parse_cue_time("00:00:75"), None);
    }

    #[test]
    fn scan_lists_the_songs_of_a_cue_sheet_instead_of_the_whole_file() {
        let data = crate::paths::ScopedTestDataDir::temp_unique("cue_scan");
        let dir = data.root().join("album");
        fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("叶惠美.wav");
        fs::write(&audio, numbered_wav()).unwrap();
        // The sheet names another file and is encoded in GBK.
        let (mut gbk, names) = (Vec::new(), [("周杰伦", "\u{0}1"), ("叶惠美", "\u{0}2"),
            ("以父之名", "\u{0}3"), ("懦夫", "\u{0}4")]);
        let codes: [&[u8]; 4] = [
            b"\xD6\xDC\xBD\xDC\xC2\xD7",
            b"\xD2\xB6\xBB\xDD\xC3\xC0",
            b"\xD2\xD4\xB8\xB8\xD6\xAE\xC3\xFB",
            b"\xC5\xB3\xB7\xF2",
        ];
        let marked = names.iter().fold(SHEET.to_string(), |s, (name, mark)| s.replace(name, mark));
        let mut bytes = marked.bytes();
        while let Some(b) = bytes.next() {
            match b {
                0 => gbk.extend_from_slice(codes[(bytes.next().unwrap() - b'1') as usize]),
                b => gbk.push(b),
            }
        }
        fs::write(dir.join("叶惠美.cue"), gbk).unwrap();
        let sources = vec![LocalNasSource {
            id: "cue".to_string(),
            path_or_url: dir.to_string_lossy().into_owned(),
            enabled: true,
            ..Default::default()
        }];
        let index = data.root().join("index.json");
        let (records, ..) = scan_local_and_smb_sources_with_index(sources.clone(), Some(index.clone()));
        let songs: Vec<(&str, &str, &str, f64)> = records
            .iter()
            .map(|r| {
                let t = &r.track;
                let ms = (t.duration_sec * 1000.0).round() / 1000.0;
                (t.name.as_str(), t.artist_name.as_str(), t.album_name.as_str(), ms)
            })
            .collect();
        assert_eq!(
            songs,
            [
                ("以父之名", "周杰伦", "叶惠美", 1.2),
                ("懦夫", "Guest", "叶惠美", 0.8),
                ("叶惠美 03", "周杰伦", "叶惠美", 1.0),
            ]
        );
        assert!(records.iter().all(|r| is_cue_track_id(&r.track.id)));
        assert!(!is_cue_track_id(&make_local_track_id(&audio)));

        // Ids stay the same in the next scan, and the stream carries the song's part of the file.
        let (again, ..) = scan_local_and_smb_sources_with_index(sources.clone(), Some(index.clone()));
        let ids = |r: &[TrackRecord]| r.iter().map(|r| r.track.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&records), ids(&again));
        prune_stale_runtime_caches(&again, &[], &HashSet::new());
        let stream = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(resolve_track_stream(&sources, &again[1].track.id))
            .unwrap();
        let clip = stream.clip.unwrap();
        assert_eq!((clip.start_sec, clip.end_sec), (1.2, Some(2.0)));

        // Without the sheet the file is one song again.
        fs::remove_file(dir.join("叶惠美.cue")).unwrap();
        let (whole, ..) = scan_local_and_smb_sources_with_index(sources, Some(index));
        assert_eq!(whole.len(), 1);
        assert!(whole[0].clip.is_none());
    }
}
