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

#[test]
fn a_column_title_cycles_through_both_directions_and_back() {
    let start = DetailSortMode::default();
    let up = start.cycled(DetailSortField::Artist);
    let down = up.cycled(DetailSortField::Artist);
    assert_eq!(up, DetailSortMode { field: DetailSortField::Artist, descending: false });
    assert_eq!(down, DetailSortMode { field: DetailSortField::Artist, descending: true });
    assert_eq!(down.cycled(DetailSortField::Artist), start);
    // Another column starts ascending, whatever the last one was.
    assert_eq!(
        down.cycled(DetailSortField::Album),
        DetailSortMode { field: DetailSortField::Album, descending: false }
    );
}

#[test]
fn footer_counts_and_dates_read_naturally_in_every_language() {
    use crate::i18n::{translate_ui_text_for as tr, ResolvedLang::*};
    assert_eq!(songs_and_length(12, 2891.0), "12 首歌曲 · 48 分钟");
    assert_eq!(songs_and_length(3, 0.0), "3 首歌曲");
    let long = songs_and_length(50, 3.0 * 3600.0 + 12.0 * 60.0);
    assert_eq!(long, "50 首歌曲 · 3 小时 12 分钟");
    assert_eq!(tr(&long, En), "50 songs, 3 hr 12 min");
    assert_eq!(tr(&long, Ja), "50曲・3時間12分");
    assert_eq!(tr(&long, Ko), "50곡 · 3시간 12분");
    assert_eq!(tr(&long, ZhTw), "50 首歌曲 · 3 小時 12 分鐘");
    assert_eq!(tr(&songs_and_length(1, 240.0), En), "1 song, 4 min");
    assert_eq!(tr(&songs_and_length(21, 7200.0), En), "21 songs, 2 hr");
    assert_eq!(long_date("2003-07-31", En).as_deref(), Some("July 31, 2003"));
    assert_eq!(long_date("2003/7/31", ZhCn).as_deref(), Some("2003年7月31日"));
    assert_eq!(long_date("2003-07-31T12:00:00Z", Ko).as_deref(), Some("2003년 7월 31일"));
    // The year alone already stands in the header.
    assert_eq!(long_date("2003", En), None);
}

#[test]
fn every_artist_in_the_credit_line_gets_a_link_of_its_own() {
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let line = "周杰伦 & 费玉清";
    let spans = name_spans(line, &names(&["周杰伦", "费玉清"])).unwrap();
    assert_eq!(spans.iter().map(|s| &line[s.clone()]).collect::<Vec<_>>(), ["周杰伦", "费玉清"]);
    assert_eq!(name_spans(line, &names(&["林俊杰"])), None);
    assert_eq!(name_spans(line, &[]), None);
}

#[test]
fn album_facts_skip_what_the_page_says_elsewhere() {
    i18n::set_active_language(AppLanguage::ZhCn);
    let mut album = ContainerDetailData {
        id: "1".into(),
        kind: "albums".into(),
        title: "叶惠美".into(),
        subtitle: "周杰伦 · 2003-07-31 · 11 首".into(),
        description: String::new(),
        artwork_url: None,
        motion_video_url: None,
        tracks: vec![song("晴天", "周杰伦", "叶惠美", &["lossless"])],
        related_albums: Vec::new(),
        release_sections: Vec::new(),
    };
    assert_eq!(hero_facts(&album, &DetailAbout::default()), "2003 · 无损");
    let about = DetailAbout {
        genre: Some("国语流行".into()),
        release_date: Some("2003-07-31".into()),
        copyright: None,
    };
    assert_eq!(hero_facts(&album, &about), "国语流行 · 2003 · 无损");
    // The Hi-Res mark stands next to the line, so the word isn't needed as well.
    album.tracks = vec![song("晴天", "周杰伦", "叶惠美", &["hi-res-lossless", "atmos"])];
    assert_eq!(hero_facts(&album, &about), "国语流行 · 2003 · 杜比全景声");
    album.kind = "playlists".into();
    assert_eq!(hero_facts(&album, &about), "");
}

#[test]
fn apple_music_album_facts_come_from_the_catalog_when_the_library_lacks_them() {
    let library = serde_json::json!({
        "attributes": { "name": "X", "genreNames": ["Pop"], "releaseDate": "2020-01-02" },
        "relationships": { "catalog": { "data": [ { "attributes": {
            "genreNames": ["Rock"], "copyright": "℗ 2020 Label"
        } } ] } }
    });
    let about = DetailAbout::from_am_album(&library);
    assert_eq!(about.genre.as_deref(), Some("Pop"));
    assert_eq!(about.release_date.as_deref(), Some("2020-01-02"));
    assert_eq!(about.copyright.as_deref(), Some("℗ 2020 Label"));
}

#[test]
fn the_description_opens_smoothly_and_comes_to_rest() {
    let mut ui = DetailPageUi::default();
    assert!(!ui.is_animating());
    ui.desc_open = true;
    assert!(ui.is_animating());
    let mut last = 0.0;
    for _ in 0..240 {
        ui.step(1.0 / 120.0, false);
        assert!(ui.desc_spring.value >= last - 0.01, "opening must not swing back");
        last = ui.desc_spring.value;
    }
    assert_eq!(ui.desc_spring.value, 1.0);
    assert!(!ui.is_animating());
    ui.desc_open = false;
    ui.step(1.0 / 120.0, true);
    assert_eq!(ui.desc_spring.value, 0.0);
    assert!(!ui.is_animating(), "reduce motion jumps straight to the end");
}

#[test]
fn top_songs_never_hide_just_one_or_two() {
    assert_eq!([500.0, 700.0, 1300.0].map(top_song_columns), [1, 2, 3]);
    assert_eq!(top_songs_shown(20, 3, false), 12);
    assert_eq!(top_songs_shown(20, 3, true), 20);
    assert_eq!(top_songs_shown(14, 3, false), 14);
    assert_eq!(top_songs_shown(20, 1, false), 5);
    assert_eq!(top_songs_shown(7, 1, false), 7);
}

#[test]
fn the_collapsed_title_goes_into_the_widest_gap() {
    let b = |x: f32, w: f32| RectF::new(x, 12.0, w, 36.0);
    let buttons = [b(900.0, 36.0), b(20.0, 36.0), b(856.0, 36.0), b(64.0, 36.0)];
    assert_eq!(widest_gap(6.0, 950.0, buttons.into_iter()), (100.0, 856.0));
    assert_eq!(widest_gap(6.0, 950.0, std::iter::empty()), (6.0, 950.0));
    // Overlapping hit areas count once.
    let nested = [b(20.0, 200.0), b(40.0, 20.0), b(500.0, 36.0)];
    assert_eq!(widest_gap(6.0, 700.0, nested.into_iter()), (220.0, 500.0));
}

#[test]
fn an_unfolded_page_is_found_as_it_was_left() {
    let mut ui = DetailPageUi::default();
    ui.show_page("artist");
    ui.all_top_songs = true;
    ui.show_page("album");
    assert!(!ui.all_top_songs && !ui.desc_open, "another page starts folded");
    ui.desc_open = true;
    ui.show_page("artist");
    assert!(ui.all_top_songs && !ui.desc_open);
    ui.show_page("album");
    assert!(ui.desc_open && !ui.is_animating(), "it opens without replaying the motion");
}

fn open(ui: &mut AppUi, kind: &str, subtitle: &str, tracks: Vec<AgentTrackInput>) {
    let detail = ContainerDetailData {
        id: format!("test-{kind}"),
        kind: kind.to_string(),
        title: "叶惠美".to_string(),
        subtitle: subtitle.to_string(),
        description: String::new(),
        artwork_url: None,
        motion_video_url: None,
        tracks,
        related_albums: Vec::new(),
        release_sections: Vec::new(),
    };
    ui.route = PageRoute::ContainerDetail {
        kind: detail.kind.clone(),
        id: detail.id.clone(),
        title_hint: detail.title.clone(),
    };
    ui.detail_data = Some(detail);
    ui.detail_data_rev = ui.detail_data_rev.wrapping_add(1);
    ui.detail_loading = false;
    ui.route_trans = 1.0;
    ui.mouse_pos = (-1.0, -1.0);
    ui.scroll_y = 0.0;
    ui.scroll_target_y = 0.0;
}

fn row_tops(ui: &AppUi) -> Vec<f32> {
    ui.hit_regions
        .iter()
        .filter(|h| {
            matches!(h.action, UiAction::PlayTrackList { source: TrackListSource::DetailTracks, .. })
        })
        .map(|h| h.rect.y)
        .collect()
}

#[test]
fn detail_page_rows_header_and_buttons_react_where_they_are_drawn() {
    i18n::set_active_language(AppLanguage::ZhCn);
    super::page_bili_tests::with_renderer(|r| {
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = true;
        let on_disc = |name: &str, artist: &str, d: u64, n: u64| {
            let mut tr = song(name, artist, "叶惠美", &[]);
            tr.audio_traits = album_position_traits(Some(d), Some(n));
            tr
        };

        // An album on two discs, one song with a guest.
        let songs = vec![
            on_disc("以父之名", "周杰伦", 1, 1),
            on_disc("晴天", "周杰伦", 1, 2),
            on_disc("屋顶", "周杰伦 & 温岚", 2, 1),
        ];
        open(&mut ui, "albums", "周杰伦", songs);
        ui.smtc.adam_id = Some("晴天".to_string());
        ui.smtc.status = "Playing".to_string();
        ui.step_and_render_ex(r, 0.016, false);
        let tops = row_tops(&ui);
        assert_eq!(tops.len(), 3);
        assert!((tops[1] - tops[0] - 48.0).abs() < 0.1);
        assert!((tops[2] - tops[1] - 48.0 - DISC_HEADER_H).abs() < 0.1);
        let toggles_row = |y: f32| {
            ui.hit_regions
                .iter()
                .filter(|h| matches!(h.action, UiAction::TogglePlayPause))
                .any(|h| (h.rect.y - y).abs() < 0.1)
        };
        assert!(toggles_row(tops[1]) && !toggles_row(tops[0]), "only the current song's glyph");
        let artist_hit = ui.hit_regions.iter().find(|h| {
            matches!(&h.action, UiAction::GoToArtistExact(a) if a == "周杰伦")
        });
        let artist_w = artist_hit.expect("the album artist is a link").rect.w;
        assert!(artist_w < 90.0, "the link ends with the name, got {artist_w}");

        // The guest's name turns into a link under the pointer.
        let row = ui
            .hit_regions
            .iter()
            .filter(|h| matches!(h.action, UiAction::PlayTrackList { index: 2, .. }))
            .map(|h| h.rect)
            .next_back()
            .unwrap();
        ui.mouse_pos = (row.x + 60.0, row.y + 34.0);
        ui.step_and_render_ex(r, 0.016, false);
        let hit = ui.hit_regions.iter().rev().find(|h| h.rect.contains(ui.mouse_pos.0, ui.mouse_pos.1));
        assert!(
            matches!(hit.map(|h| &h.action), Some(UiAction::GoToArtistByName(a)) if a == "周杰伦 & 温岚")
        );

        // A playlist has column titles that sort.
        let songs = ["b", "c", "a"].map(|n| song(n, "x", "y", &[])).to_vec();
        open(&mut ui, "playlists", "x", songs);
        ui.step_and_render_ex(r, 0.016, false);
        let titles = ui
            .hit_regions
            .iter()
            .filter(|h| matches!(h.action, UiAction::CycleDetailSort(_)))
            .count();
        assert_eq!(titles, 4, "title, artist, album and time at this width");
        ui.execute_action(UiAction::CycleDetailSort(DetailSortField::Title));
        ui.step_and_render_ex(r, 0.016, false);
        let order: Vec<String> = ui.detail_tracks_sorted().into_iter().map(|t| t.name).collect();
        assert_eq!(order, ["a", "b", "c"]);
        ui.execute_action(UiAction::CycleDetailSort(DetailSortField::Title));
        ui.execute_action(UiAction::CycleDetailSort(DetailSortField::Title));
        assert_eq!(ui.detail_sort_mode, DetailSortMode::default());

        // Nothing to play: the header buttons don't pretend.
        let plays = |ui: &AppUi| {
            ui.hit_regions
                .iter()
                .any(|h| matches!(h.action, UiAction::PlayDetailTracks { .. }))
        };
        assert!(plays(&ui));
        open(&mut ui, "playlists", "x", Vec::new());
        ui.step_and_render_ex(r, 0.016, false);
        assert!(!plays(&ui));

        // An artist lists a few top songs and unfolds the rest.
        let songs = (0..40).map(|i| song(&format!("s{i}"), "x", "y", &[])).collect();
        open(&mut ui, "artists", "艺人", songs);
        ui.step_and_render_ex(r, 0.016, false);
        let folded = ui.max_scroll_y;
        assert_eq!(row_tops(&ui).len(), 8);
        ui.execute_action(UiAction::ToggleAllTopSongs);
        ui.step_and_render_ex(r, 0.016, false);
        assert!(ui.max_scroll_y > folded + 500.0);

        // The title moves into the top bar once the header is gone, and leaves again.
        assert_eq!(ui.detail_title_collapse_t(), 0.0);
        ui.scroll_y = 300.0;
        ui.scroll_target_y = 300.0;
        ui.step_and_render_ex(r, 0.016, false);
        assert_eq!(ui.detail_title_collapse_t(), 1.0);
        ui.route = PageRoute::Home;
        assert_eq!(ui.detail_title_collapse_t(), 0.0);
    });
}
