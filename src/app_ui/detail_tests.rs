use super::*;

fn song(name: &str, artist: &str, album: &str, traits: &[&str]) -> AgentTrackInput {
    AgentTrackInput {
        id: name.to_string(),
        name: name.to_string(),
        artist_name: artist.to_string(),
        album_name: album.to_string(),
        duration_sec: 200.0,
        audio_traits: traits.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn track_columns_drop_out_before_they_overlap() {
    let playlist = TrackRowStyle { has_albums: true, ..Default::default() };
    let mut last_columns = 0;
    for w in (240..1440).step_by(4) {
        for reserve in [false, true] {
            let w = w as f32;
            let c = playlist.columns(w, reserve);
            assert!(c.title_right > c.title_x + 40.0, "title squeezed at {w}");
            assert!(c.title_right < c.dur_x, "title under the duration at {w}");
            let mut edge = c.title_right;
            for (x, cw) in [c.artist, c.album].into_iter().flatten() {
                assert!(x >= edge && cw >= 90.0, "column too narrow at {w}: {c:?}");
                edge = x + cw;
            }
            assert!(edge < c.dur_x, "columns reach the duration at {w}: {c:?}");
        }
        let c = playlist.columns(w as f32, false);
        let n = c.artist.is_some() as usize + c.album.is_some() as usize;
        assert!(n >= last_columns, "a wider list must not lose a column");
        last_columns = n;
    }
    assert_eq!(last_columns, 2);
}

#[test]
fn a_row_names_the_artist_only_where_it_adds_something() {
    let album = TrackRowStyle { numbered: true, album_artist: "周杰伦", ..Default::default() };
    let cols = album.columns(900.0, false);
    assert!(cols.artist.is_none() && cols.album.is_none());
    assert_eq!(album.sub_line(&cols, &song("晴天", "周杰伦", "叶惠美", &[])), None);
    assert_eq!(
        album.sub_line(&cols, &song("屋顶", "周杰伦 & 温岚", "叶惠美", &[])),
        Some((TrackLink::Artist, "周杰伦 & 温岚"))
    );

    let narrow = TrackRowStyle { has_albums: true, ..Default::default() };
    let tr = song("晴天", "周杰伦", "叶惠美", &[]);
    assert_eq!(
        narrow.sub_line(&narrow.columns(420.0, false), &tr),
        Some((TrackLink::Artist, "周杰伦"))
    );
    assert_eq!(narrow.sub_line(&narrow.columns(700.0, false), &tr), None);

    let artist_page = TrackRowStyle { album_sub: true, ..Default::default() };
    assert_eq!(
        artist_page.sub_line(&artist_page.columns(700.0, false), &tr),
        Some((TrackLink::Album, "叶惠美"))
    );
}

#[test]
fn durations_read_like_a_clock() {
    assert_eq!(format_row_duration(0.0), "");
    assert_eq!(format_row_duration(f64::NAN), "");
    assert_eq!(format_row_duration(187.9), "3:07");
    assert_eq!(format_row_duration(3599.9), "59:59");
    assert_eq!(format_row_duration(3765.0), "1:02:45");
}

#[test]
fn song_names_are_never_translated() {
    use crate::i18n::{translate_ui_text_for, ResolvedLang};
    // The interface has its own word for this, but here it is a title.
    assert_eq!(translate_ui_text_for("播放列表", ResolvedLang::En), "Playlists");
    assert_eq!(track_text("播放列表"), "播放列表");
}

#[test]
fn discs_are_marked_only_on_complete_ordered_sets() {
    let disc = |d: u64, n: u64| {
        let traits = album_position_traits(Some(d), Some(n));
        let refs: Vec<&str> = traits.iter().map(String::as_str).collect();
        song("s", "a", "b", &refs)
    };
    let set = vec![disc(1, 1), disc(1, 2), disc(2, 1), disc(2, 2), disc(3, 1)];
    assert_eq!(disc_starts(&set), vec![(0, 1), (2, 2), (4, 3)]);
    assert_eq!(track_number(&set[2], 2), 1, "numbering restarts on the second disc");
    assert!(disc_starts(&set[..2]).is_empty(), "one disc needs no header");
    assert!(disc_starts(&[disc(2, 1), disc(1, 1)]).is_empty());
    assert!(disc_starts(&[disc(1, 1), song("s", "a", "b", &[]), disc(2, 1)]).is_empty());
    assert_eq!(track_number(&song("s", "a", "b", &[]), 6), 7);
}

#[test]
fn apple_music_marks_reach_the_rows() {
    let item = serde_json::json!({
        "id": "1", "attributes": {
            "name": "Song", "contentRating": "explicit", "discNumber": 2, "trackNumber": 5
        }
    });
    let tr = with_am_marks(song("Song", "a", "b", &["lossless"]), &item, true);
    assert_eq!(tr.audio_traits, ["lossless", TRAIT_EXPLICIT, "disc:2", "track-no:5"]);
    assert_eq!((track_disc(&tr), track_number(&tr, 0)), (Some(2), 5));
    // A playlist keeps its own order, so the album position is left out.
    let tr = with_am_marks(song("Song", "a", "b", &[]), &item, false);
    assert_eq!(tr.audio_traits, [TRAIT_EXPLICIT]);
}
