//! The full lyrics page, driven through the real frame loop: every eased state has to come to rest
//! while playback is paused. With `AMLIGHT_LYRICS_PROOF_DIR` set, each scene is saved as a PNG.
use super::*;
use crate::lyrics_view::LyricsHitAction;

const DT: f32 = 1.0 / 60.0;

const SONG: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word" xml:lang="en">
<head><metadata><ttm:agent type="person" xml:id="v1"/><ttm:agent type="person" xml:id="v2"/></metadata></head><body><div>
<p begin="10.0" end="13.8" ttm:agent="v1"><span begin="10.0" end="10.6">Floating </span><span begin="10.6" end="11.2">through </span><span begin="11.2" end="11.7">the </span><span begin="11.7" end="13.6">night</span></p>
<p begin="14.0" end="18.0" ttm:agent="v1"><span begin="14.0" end="14.6">City </span><span begin="14.6" end="15.2">lights </span><span begin="15.2" end="15.8">keep </span><span begin="15.8" end="16.4">calling </span><span begin="16.4" end="17.4">home</span><span ttm:role="x-bg" begin="16.8" end="18.0"><span begin="16.8" end="17.4">(calling </span><span begin="17.4" end="18.0">home)</span></span></p>
<p begin="18.4" end="22.0" ttm:agent="v2"><span begin="18.4" end="19.2">Hold </span><span begin="19.2" end="20.0">me </span><span begin="20.0" end="20.8">under </span><span begin="20.8" end="22.0">neon rain</span></p>
<p begin="22.4" end="26.0" ttm:agent="v1"><span begin="22.4" end="23.0">Every </span><span begin="23.0" end="23.8">heartbeat </span><span begin="23.8" end="24.4">paints </span><span begin="24.4" end="25.0">the </span><span begin="25.0" end="26.0">horizon</span></p>
<p begin="40.0" end="43.0" ttm:agent="v1"><span begin="40.0" end="41.0">After </span><span begin="41.0" end="43.0">the storm</span></p>
<p begin="43.5" end="47.0" ttm:agent="v1"><span begin="43.5" end="45.0">Only </span><span begin="45.0" end="47.0">morning</span></p>
</div></body></tt>"#;

struct Page {
    ui: AppUi,
    r: D2DRenderer,
    dir: Option<PathBuf>,
}

impl Page {
    fn new(title: windows::core::PCWSTR) -> (Self, windows::Win32::Foundation::HWND, bool) {
        let (hwnd, com, mut r) = create_offscreen_test_renderer(title);
        r.resize(1280, 820, 1.0);
        let mut ui = AppUi::new(0);
        ui.settings.language = AppLanguage::ZhCn;
        i18n::set_active_language(AppLanguage::ZhCn);
        ui.settings.reduce_motion = false;
        ui.smtc.active = true;
        ui.smtc.duration_sec = 218.0;
        ui.smtc.volume = Some(0.6);
        let dir = std::env::var_os("AMLIGHT_LYRICS_PROOF_DIR").map(PathBuf::from);
        if let Some(ref dir) = dir {
            std::fs::create_dir_all(dir).unwrap();
        }
        (Self { ui, r, dir }, hwnd, com)
    }

    fn cover(&mut self, url: &str, colors: [(u8, u8, u8); 3]) {
        for hero in [false, true] {
            let px = make_procedural_artwork_bgra(512, colors[0], colors[1], colors[2]);
            assert!(self.r.upload_decoded_artwork(url.into(), px, hero));
        }
    }

    fn song(&mut self, key: &str, title: &str, artist: &str, cover: &str, lyrics: Option<ParsedLyrics>) {
        self.ui.smtc.title = title.into();
        self.ui.smtc.artist = artist.into();
        self.ui.smtc.artwork_url = Some(cover.into());
        self.ui.current_lyrics_key = key.into();
        self.ui.attach_current_lyrics(lyrics);
        self.ui.lyrics_loading = false;
    }

    fn open(&mut self) {
        self.ui.show_lyrics_overlay = true;
        self.ui.lyrics_open_spring.snap(1.0);
    }

    fn set_playing(&mut self, playing: bool) {
        self.ui.smtc.status = if playing { "Playing" } else { "Paused" }.into();
    }

    fn frame(&mut self, at: f64) {
        self.ui.smtc.position_sec = at;
        self.ui.playhead_anchor_sec = at;
        self.ui.playhead_anchor_inst = Instant::now();
        self.ui.step_and_render_ex(&mut self.r, DT, true);
    }

    /// Plays from `from` to `to`, one frame each 1/60 s.
    fn play(&mut self, from: f64, to: f64) {
        self.set_playing(true);
        let n = ((to - from) / DT as f64).round().max(1.0) as usize;
        for i in 1..=n {
            self.frame(from + (to - from) * i as f64 / n as f64);
        }
    }

    /// Holds the playhead for `frames` frames.
    fn hold(&mut self, at: f64, frames: usize) {
        for _ in 0..frames {
            self.frame(at);
        }
    }

    fn point_at(&mut self, x: f32, y: f32) {
        self.ui.mouse_pos = (x, y);
        self.ui.last_mouse_move_at = Instant::now();
    }

    fn zone(&self, pick: impl Fn(&LyricsHitAction) -> bool) -> RectF {
        self.ui
            .lyrics_view
            .hit_zones
            .iter()
            .find(|z| pick(&z.action))
            .expect("hit zone")
            .rect
    }

    fn shot(&self, name: &str) {
        if let Some(ref dir) = self.dir {
            self.r.save_backbuffer_to_png(&dir.join(format!("{name}.png"))).unwrap();
        }
    }

    /// Whether the paused page has nothing left to animate within `limit`. The fades run on real
    /// time, everything else by the frame, so both get that long: a slow computer draws few frames
    /// a second.
    fn rests_within(&mut self, at: f64, limit: std::time::Duration) -> bool {
        self.set_playing(false);
        // Long past the pointer-idle timers of the corner controls.
        self.ui.last_mouse_move_at = Instant::now() - std::time::Duration::from_secs(9);
        let start = Instant::now();
        let mut shown = 0.0;
        while start.elapsed() < limit || shown < limit.as_secs_f32() {
            self.frame(at);
            shown += DT;
            let view = &self.ui.lyrics_view;
            if !view.has_active_animation(false, false)
                && !view.animator.is_moving()
                && (view.cover_scale - 0.83).abs() <= 0.005
            {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        false
    }
}

#[test]
fn switched_off_pronunciation_leaves_every_line() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_romaji");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsRomaji"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    let mut song = lyrics::parse_any_lyrics_file(SONG).expect("ttml");
    for line in &mut song.lines {
        line.romaji = Some("yo-zo-ra no na-ka o tada-yo-t-te".into());
    }
    p.ui.settings.lyrics_show_romaji = false;
    p.ui.lyrics_view.show_romaji = false;
    p.song("lp:r", "Velvet Horizon", "Aurora", "lp://night", Some(song));
    p.open();
    p.set_playing(false);
    // The lines that wait, away from the moving background, drawn from their pictures.
    let lines = |p: &mut Page| {
        p.hold(11.0, 150);
        let (w, _, px) = p.r.readback_backbuffer_bgra().expect("picture");
        let mut out = Vec::new();
        for y in 100..720usize {
            let row = (y * w as usize + 660) * 4..(y * w as usize + 1240) * 4;
            out.extend(px[row].chunks_exact(4).map(|c| c[1] as i32));
        }
        out
    };
    let apart = |a: &[i32], b: &[i32]| {
        a.iter().zip(b).filter(|(x, y)| (*x - *y).abs() > 40).count()
    };
    let without = lines(&mut p);
    p.ui.execute_action(UiAction::ToggleLyricsShowRomaji);
    let with = lines(&mut p);
    p.shot("romaji_on");
    p.ui.execute_action(UiAction::ToggleLyricsShowRomaji);
    let again = lines(&mut p);
    p.shot("romaji_off");
    let (shown, left) = (apart(&without, &with), apart(&without, &again));
    assert!(shown > 2000, "the pronunciation is seen: {shown}");
    assert!(left * 20 < shown, "{left} of {shown} pixels stay behind");
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn lyrics_page_scenes_draw_cleanly_and_come_to_rest() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_page");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsPage"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    p.cover("lp://sun", [(240, 150, 60), (120, 40, 30), (250, 210, 120)]);
    p.cover("lp://white", [(250, 250, 248), (238, 240, 242), (255, 255, 255)]);

    let mut song = lyrics::parse_any_lyrics_file(SONG).expect("ttml");
    let extra = ["夜空の中を漂って", "街の灯りが呼んでいる", "ネオンの雨の中で抱きしめて"];
    for (line, tr) in song.lines.iter_mut().zip(extra) {
        line.translation = Some(tr.into());
        line.romaji = Some("yo-zo-ra no na-ka o".into());
    }
    song.songwriters = vec!["Mio Hart".into(), "J. Lin".into()];

    // Word-synced song with a duet, background vocals, translation and pronunciation
    p.song("lp:1", "Velvet Horizon", "Aurora Synth Ensemble", "lp://night", Some(song.clone()));
    p.open();
    p.hold(9.0, 40);
    p.play(9.0, 17.2);
    p.shot("01_wide_word_synced");
    p.play(17.2, 18.45);
    p.shot("02_line_change");
    p.play(18.45, 20.5);
    p.shot("03_duet_right");

    // Pointing at a line
    let seek = |a: &LyricsHitAction| matches!(a, LyricsHitAction::SeekToSec(_));
    let last_line = p.ui.lyrics_view.hit_zones.iter().rfind(|z| seek(&z.action)).unwrap().rect;
    p.point_at(last_line.center_x(), last_line.center_y());
    p.hold(20.5, 3);
    let early = p.ui.lyrics_view.animator.line_states.iter().map(|s| s.hover_blend.value).fold(0.0, f32::max);
    assert!(early > 0.0 && early < 0.6, "the hover plate eases in, got {early}");
    p.hold(20.5, 40);
    p.shot("04_line_hover");

    // Browsing with the wheel
    p.point_at(1000.0, 400.0);
    p.ui.on_wheel(-2.0);
    p.hold(20.5, 60);
    p.shot("05_browsing");
    p.ui.lyrics_view.release_user_scroll_for_seek();

    // Dragging the progress bar
    p.point_at(-1.0, -1.0);
    let bar = p.zone(|a| matches!(a, LyricsHitAction::ScrubProgressBar(_)));
    let idle_h = p.ui.lyrics_view.progress_bar_rect.h;
    p.point_at(bar.x + bar.w * 0.12, bar.center_y());
    p.ui.mouse_down = true;
    p.hold(26.0, 40);
    assert!(p.ui.lyrics_view.progress_bar_rect.h > idle_h + 2.0);
    p.shot("06_progress_held");
    p.ui.mouse_down = false;
    p.point_at(-1.0, -1.0);

    // Instrumental break, half way and at the swell before the vocals
    p.play(26.0, 33.5);
    p.shot("07_interlude");
    p.play(33.5, 39.1);
    p.shot("08_interlude_swell");
    p.play(39.1, 48.5);
    p.shot("09_last_line_credits");
    let limit = std::time::Duration::from_secs(5);
    assert!(p.rests_within(48.5, limit), "paused page keeps asking for frames");
    p.shot("10_paused");

    // Next song: cover, title, background and lines fade over
    let plain = (0..18).map(|i| format!("Plain lyric number {i} without a time")).collect::<Vec<_>>();
    let plain = lyrics::parse_unsynced_plain_lyrics(&plain.join("\n"), 218.0, "t").expect("plain");
    p.set_playing(true);
    p.song(
        "lp:2",
        "A Very Long Song Title That Cannot Possibly Fit Beside The Menu Button (Extended Night Version)",
        "The Sun Collective",
        "lp://sun",
        Some(plain),
    );
    p.hold(1.0, 4);
    p.shot("11_track_change_early");
    p.hold(1.0, 9);
    p.shot("11_track_change_mid");
    assert!(p.ui.lyrics_view.has_active_animation(false, false));
    p.hold(1.0, 60);
    p.shot("12_plain_lyrics");
    assert!(
        !p.ui.lyrics_view.hit_zones.iter().any(|z| seek(&z.action)),
        "a line without a time is no seek target"
    );

    // Bright cover, line-synced, no lyrics
    let lrc = (0..12).map(|i| format!("[00:{:02}.00]白い光の中で 第{i}行", i * 4)).collect::<Vec<_>>().join("\n");
    p.song("lp:3", "White Noise", "Snowfield", "lp://white", lyrics::parse_lrc_lyrics(&lrc, None, "t"));
    p.hold(17.0, 100);
    p.shot("13_bright_cover");
    p.song("lp:4", "Interlude No. 4", "Snowfield", "lp://night", None);
    p.hold(5.0, 120);
    p.shot("14_no_lyrics");
    assert!(!p.ui.lyrics_view.lyrics_available());
    p.ui.handle_lyrics_action(LyricsHitAction::ToggleLyricsVisible);
    assert!(p.ui.lyrics_view.show_lyrics, "lyrics stay on for the next song");
    assert!(p.ui.banner_text.is_some());
    p.ui.banner_text = None;

    // Long queue opens on the song that plays
    p.ui.test_base_queue = Some(
        (0..90)
            .map(|i| AgentTrackInput {
                id: format!("q{i}"),
                name: format!("设置 {i}"),
                artist_name: "Aurora Synth Ensemble".into(),
                artwork_url: Some(if i % 2 == 0 { "lp://night" } else { "lp://sun" }.into()),
                duration_sec: 200.0 + i as f64,
                ..Default::default()
            })
            .collect(),
    );
    p.song("lp:5", "设置 70", "Aurora Synth Ensemble", "lp://night", Some(song.clone()));
    p.hold(12.0, 30);
    p.ui.handle_lyrics_action(LyricsHitAction::ToggleLyricsQueue);
    p.hold(12.0, 60);
    p.shot("15_queue");
    let list = p.ui.lyrics_view.queue_column_rect;
    let row = p.zone(|a| matches!(a, LyricsHitAction::JumpLyricsQueueIndex(70)));
    assert!(row.y >= list.y && row.bottom() <= list.bottom(), "current song out of view: {row:?}");
    p.ui.handle_lyrics_action(LyricsHitAction::ToggleLyricsQueue);
    p.hold(12.0, 60);

    // Narrow window
    p.r.resize(420, 760, 1.0);
    p.ui.lyrics_view.on_viewport_changed();
    p.song(
        "lp:6",
        "A Very Long Song Title That Cannot Possibly Fit",
        "Aurora Synth Ensemble",
        "lp://night",
        Some(song.clone()),
    );
    p.ui.repeat_mode = crate::backends::RepeatMode::One;
    p.hold(20.0, 120);
    p.shot("16_narrow_lyrics");

    // Low window: the lines keep most of a short column
    p.r.resize(420, 520, 1.0);
    p.ui.lyrics_view.on_viewport_changed();
    p.hold(20.0, 40);
    p.shot("16_narrow_low");

    // Reduce motion: a new song is simply there
    p.ui.settings.reduce_motion = true;
    p.r.resize(1280, 820, 1.0);
    p.ui.lyrics_view.on_viewport_changed();
    p.hold(20.0, 4);
    p.song("lp:7", "Still", "Snowfield", "lp://sun", Some(song.clone()));
    p.hold(15.0, 2);
    p.shot("18_reduce_motion");
    assert!(p.ui.lyrics_view.animator.line_states.iter().all(|s| s.y_spring.is_settled()));
    let limit = std::time::Duration::from_secs(2);
    assert!(p.rests_within(15.0, limit), "keeps moving under reduce motion");
    p.ui.settings.reduce_motion = false;
    p.set_playing(true);

    // 200 % scale, wide column
    p.r.resize(2560, 1640, 2.0);
    p.ui.lyrics_view.on_viewport_changed();
    p.ui.settings.lyrics_antialiasing_enabled = true;
    p.ui.settings.lyrics_antialiasing_mode = crate::d2d_renderer::LyricsAntialiasingMode::High;
    p.hold(12.0, 90);
    p.shot("17_200_percent_high_aa");

    assert_eq!(p.r.total_d2d_end_draw_errors(), 0);
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

/// Five lines of our own: a row that wraps, readings wider than their kanji, a word read as one.
const JAPANESE: &str = "[1000,4000](1000,600,0)朝(1600,400,0)の(2000,600,0)光(2600,400,0)が(3000,600,0)窓(3600,400,0)に(4000,500,0)射(4500,500,0)す\n\
    [5000,5000](5000,800,0)志(5800,400,0)を(6200,800,0)承(7000,800,0)る(7800,800,0)侍\n\
    [10000,5000](10000,500,0)今日(10500,500,0)も(11000,500,0)誰(11500,500,0)かの(12000,500,0)小さな(12500,500,0)物語が(13000,500,0)静かに(13500,500,0)始まる(14000,500,0)予感\n\
    [15000,4000](15000,900,0)ひらがな(15900,900,0)だけ(16800,900,0)のうた\n\
    [19000,4000](19000,900,0)夜空(19900,900,0)を(20800,900,0)見上げて";

#[test]
fn readings_stand_above_the_kanji_and_go_away_again() {
    if !crate::furigana::can_read() {
        return;
    }
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_furigana");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsFurigana"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    let song = lyrics::parse_yrc_lyrics(JAPANESE, None).expect("yrc");
    assert!(!p.ui.settings.lyrics_show_furigana, "off until the user asks for it");
    p.song("lp:f", "朝の光", "試験", "lp://night", Some(song.clone()));
    p.open();
    p.hold(6.4, 60);
    p.shot("furigana_off");
    let heights = |p: &Page| -> Vec<f32> {
        p.ui.lyrics_view.animator.line_states.iter().map(|s| s.measured_height).collect()
    };
    let without = heights(&p);

    p.ui.execute_action(UiAction::ToggleLyricsShowFurigana);
    let readings = {
        let start = Instant::now();
        loop {
            p.hold(6.4, 1);
            if let Some(found) = crate::furigana::for_song(song.content_hash(), &song) {
                break found;
            }
            assert!(p.ui.lyrics_view.has_active_animation(false, false), "the page keeps drawing");
            assert!(start.elapsed().as_secs() < 20, "the readings never came");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let kana = |i: usize| readings[i].iter().map(|r| r.kana.as_str()).collect::<Vec<_>>().join(" ");
    assert_eq!(kana(1), "こころざし うけたまわ さむらい");
    assert!(readings[2].iter().any(|r| r.len == 2 && r.kana == "きょう"), "今日 is read as one");
    assert!(readings[3].is_empty());
    p.hold(6.4, 60);
    p.shot("furigana_long_readings");
    let with = heights(&p);
    for (i, (a, b)) in without.iter().zip(&with).enumerate() {
        if readings[i].is_empty() {
            assert!((a - b).abs() < 0.5, "line {i} has no kanji and keeps its height");
        } else {
            assert!(b - a > 8.0, "line {i} makes room: {a} -> {b}");
        }
    }
    p.play(6.4, 7.4);
    p.shot("furigana_long_readings_sung");
    let button = p.ui.lyrics_view.last_draw_translate_btn_rect;
    p.ui.handle_lyrics_action(LyricsHitAction::OpenTranslationMenu(button));
    p.hold(7.4, 60);
    p.shot("furigana_menu");
    let material = p.ui.settings.ui_surface_style;
    p.ui.settings.set_surface_style(UiSurfaceStyle::FrostedGlass);
    p.hold(7.4, 10);
    p.shot("furigana_menu_frosted");
    p.ui.settings.set_surface_style(material);
    assert!(p.ui.hit_regions.iter().any(|z| matches!(z.action, UiAction::ToggleLyricsShowFurigana)));
    let dead = |a: &UiAction| {
        matches!(a, UiAction::ToggleLyricsShowTranslation | UiAction::ToggleLyricsShowRomaji)
    };
    assert!(!p.ui.hit_regions.iter().any(|z| dead(&z.action)), "this song has neither");
    p.ui.context_menu = None;
    p.hold(7.4, 20);
    p.play(10.0, 12.2);
    p.shot("furigana_wrapped");
    assert!(p.rests_within(12.2, std::time::Duration::from_secs(12)), "the page comes to rest");

    p.ui.execute_action(UiAction::ToggleLyricsShowFurigana);
    p.hold(12.2, 40);
    assert_eq!(heights(&p), without);
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn readings_never_meet_in_any_window() {
    if !crate::furigana::can_read() {
        return;
    }
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_furigana_sizes");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsFuriganaSizes"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    let mut song = lyrics::parse_yrc_lyrics(JAPANESE, None).expect("yrc");
    for line in &mut song.lines {
        line.translation = Some("今天也有一个小小的故事静静开始".into());
        line.romaji = Some("kyo o mo da re ka no chi i sa na mo no ga ta ri".into());
    }
    song.lines[1].is_duet_secondary = true;
    p.ui.settings.lyrics_show_furigana = true;
    p.ui.lyrics_view.show_furigana = true;
    p.song("lp:g", "朝の光", "試験", "lp://night", Some(song.clone()));
    p.open();
    while crate::furigana::for_song(song.content_hash(), &song).is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for (name, w, h, dpi, center) in [
        ("usual", 1280, 820, 1.0, false),
        ("large", 2050, 1330, 1.5, false),
        ("centered", 1280, 820, 1.0, true),
        ("narrow", 860, 760, 1.0, false),
        ("small", 640, 620, 1.0, false),
        ("light_cover", 1280, 820, 1.0, false),
    ] {
        if name == "light_cover" {
            p.cover("lp://day", [(244, 236, 214), (250, 214, 190), (206, 228, 246)]);
            p.ui.smtc.artwork_url = Some("lp://day".into());
            p.hold(10.0, 200);
        }
        p.r.resize(w, h, dpi);
        p.ui.settings.lyrics_center_axis = center;
        p.hold(10.0, 50);
        p.play(10.0, 11.7);
        p.shot(&format!("furigana_size_{name}"));
        let (lines, width) = p.ui.lyrics_view.reading_rects();
        let count: usize = lines.iter().map(Vec::len).sum();
        assert!(count >= 15, "{name}: only {count} readings");
        for (i, line) in lines.iter().enumerate() {
            for (n, a) in line.iter().enumerate() {
                assert!(a.x >= -0.5 && a.right() <= width + 1.0, "{name}: line {i} keeps {a:?} inside");
                for b in &line[n + 1..] {
                    let same_row = (a.y - b.y).abs() < 1.0;
                    assert!(!same_row || b.x >= a.right(), "{name}: line {i}, {a:?} meets {b:?}");
                }
            }
        }
    }
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

#[test]
fn only_rows_with_readings_are_taller() {
    if !crate::furigana::can_read() {
        return;
    }
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_furigana_rows");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsFuriganaRows"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    // Kanji only in the second row, only in the first, and in neither.
    let text = "[1000,5000](1000,1500,0)ずっとキラキラッキ(2500,1500,0)ラッとまわる　(4000,1000,0)強制(5000,1000,0)スイッチ🎵！\n\
        [6000,5000](6000,2500,0)とんとんとんと手と手(8500,1500,0)をつなぐ(10000,1000,0)よね\n\
        [11000,4000](11000,4000,0)ひらがなだけのながいながいうたのことば\n\
        [15000,5000](15000,3000,0)きっと笑顔でいこう (18000,2000,0)Baby, sing it all night long";
    let song = lyrics::parse_yrc_lyrics(text, None).expect("yrc");
    p.song("lp:r", "朝の光", "試験", "lp://night", Some(song.clone()));
    p.open();
    p.hold(3.0, 60);
    let heights = |p: &Page| -> Vec<f32> {
        p.ui.lyrics_view.animator.line_states.iter().map(|s| s.measured_height).collect()
    };
    let without = heights(&p);
    p.play(3.0, 5.4);
    p.shot("furigana_rows_off");
    p.ui.execute_action(UiAction::ToggleLyricsShowFurigana);
    while crate::furigana::for_song(song.content_hash(), &song).is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    p.hold(3.0, 60);
    let with = heights(&p);
    let added: Vec<f32> = with.iter().zip(&without).map(|(a, b)| a - b).collect();
    let (lines, _) = p.ui.lyrics_view.reading_rects();
    let reading_rows = |rects: &[RectF]| -> usize {
        let mut ys: Vec<f32> = Vec::new();
        for rc in rects {
            if ys.iter().all(|y| (y - rc.y).abs() > 1.0) {
                ys.push(rc.y);
            }
        }
        ys.len()
    };
    for i in [0, 1, 3] {
        let n = reading_rows(&lines[i]);
        let max_h = lines[i].iter().map(|rc| rc.h).fold(0.0f32, f32::max);
        let room = (max_h / 1.22) * 1.04;
        assert!(n >= 1, "line {i} should have readings: {:?}", lines[i]);
        assert!(
            (added[i] - room * n as f32).abs() < 0.8,
            "line {i}: added {} != {n} * {room} (all added={added:?})",
            added[i]
        );
    }
    assert!(lines[2].is_empty() && added[2].abs() < 0.5, "no kanji: {added:?}");
    p.play(3.0, 5.4);
    p.shot("furigana_rows_second");
    p.play(5.4, 5.95);
    p.shot("furigana_rows_sung");
    p.play(5.95, 9.2);
    p.shot("furigana_rows_first");
    p.play(9.2, 12.5);
    p.shot("furigana_rows_none");
    p.play(12.5, 18.8);
    p.shot("furigana_rows_english");
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

/// Switching a row on or off moves the lines without a jump, leaves the other rows alone, and
/// ends where a page just opened would be.
#[test]
fn switched_rows_make_room_without_a_jump() {
    let can_read = crate::furigana::can_read();
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_rows");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsRows"));
    p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
    let mut song = lyrics::parse_yrc_lyrics(JAPANESE, None).expect("yrc");
    for line in &mut song.lines {
        line.translation = Some("今天也有一个小小的故事静静开始".into());
        line.romaji = Some("kyo o mo da re ka no chi i sa na mo no ga ta ri".into());
    }
    p.ui.settings.lyrics_show_furigana = true;
    p.ui.lyrics_view.show_furigana = true;
    p.song("lp:r", "朝の光", "試験", "lp://night", Some(song));
    // The page opens with everything in its place, also the first time.
    p.set_playing(true);
    p.ui.show_lyrics_overlay = true;
    let mut opened = Vec::new();
    for _ in 0..90 {
        p.frame(5.5);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let places = p.ui.lyrics_view.line_places_for_test();
        if !places.is_empty() {
            opened.push(places);
        }
    }
    for (a, b) in opened.iter().zip(&opened[1..]) {
        for (a, b) in a.iter().zip(b) {
            assert!((a.1 - b.1).abs() < 0.1 && a.2 == b.2, "nothing comes later: {a:?} {b:?}");
        }
    }
    let rest = opened.last().unwrap().clone();
    let anchor = p.ui.lyrics_view.animator.anchor_idx();
    for (row, action) in [
        (1, UiAction::ToggleLyricsShowFurigana),
        (3, UiAction::ToggleLyricsShowTranslation),
        (2, UiAction::ToggleLyricsShowRomaji),
    ] {
        if row == 1 && !can_read {
            continue;
        }
        for on in [false, true] {
            p.ui.execute_action(action.clone());
            let mut before = p.ui.lyrics_view.line_places_for_test();
            let mut between = false;
            for _ in 0..60 {
                p.frame(5.5);
                let now = p.ui.lyrics_view.line_places_for_test();
                for (i, (a, b)) in before.iter().zip(&now).enumerate() {
                    let far = i.abs_diff(anchor).max(1) as f32;
                    assert!((a.0 - b.0).abs() < 14.0 * far, "line {i} jumps: {a:?} {b:?}");
                    for other in (1..4).filter(|x| *x != row && (*x != 1 || can_read)) {
                        assert_eq!(b.2[other], 1.0, "row {other} while {row} is switched");
                    }
                }
                assert!((now[anchor].0 - rest[anchor].0).abs() < 0.6, "the sung line stays");
                between |= now[anchor].2[row] > 0.05 && now[anchor].2[row] < 0.95;
                before = now;
            }
            assert!(between, "row {row} fades");
            assert_eq!(p.ui.lyrics_view.rows.is_moving(), false);
            if on {
                for (a, b) in rest.iter().zip(&before) {
                    assert!((a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.1, "{a:?} {b:?}");
                }
            } else {
                assert!(before[anchor].1 < rest[anchor].1 - 8.0, "the room is given back");
            }
        }
    }
    // Whoever has scrolled on keeps the line before their eyes.
    let seen = (anchor + 2).min(rest.len() - 1);
    let eye = |p: &Page| {
        let lines = &p.ui.lyrics_view.animator;
        lines.line_states[seen].y_spring.value - lines.user_scroll_offset
    };
    let far = rest[seen].0 - rest[anchor].0;
    p.ui.lyrics_view.animator.on_user_wheel(-far);
    for _ in 0..40 {
        p.frame(5.5);
    }
    let at = eye(&p);
    assert!(at < rest[seen].0 - far * 0.8, "scrolled there");
    p.ui.execute_action(UiAction::ToggleLyricsShowTranslation);
    for _ in 0..30 {
        p.frame(5.5);
        assert!((eye(&p) - at).abs() < 1.5, "it moves from {at} to {}", eye(&p));
    }
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}

/// Without the Japanese feature of Windows there are no readings: the switch says what is missing
/// and stays off.
#[test]
fn readings_ask_for_the_japanese_feature_of_windows() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("lyrics_reader");
    let mut ui = AppUi::new(0);
    ui.settings.lyrics_show_furigana = false;
    crate::furigana::set_reader_for_test(Some(false));
    ui.execute_action(UiAction::ToggleLyricsShowFurigana);
    crate::furigana::set_reader_for_test(None);
    assert!(!ui.settings.lyrics_show_furigana);
    assert!(ui.banner_text.as_ref().is_some_and(|(text, error, _)| *error && !text.is_empty()));
    if std::env::var_os("AMLIGHT_LYRICS_PROOF_DIR").is_some() {
        let banner = ui.banner_text.clone();
        let (mut p, hwnd, com) = Page::new(windows::core::w!("LyricsReader"));
        p.cover("lp://night", [(24, 42, 118), (186, 44, 92), (56, 128, 216)]);
        p.song("lp:n", "朝の光", "試験", "lp://night", lyrics::parse_yrc_lyrics(JAPANESE, None));
        p.open();
        p.ui.banner_text = banner;
        p.hold(5.5, 30);
        p.shot("furigana_missing");
        drop(p);
        destroy_offscreen_test_window(hwnd, com);
    }
    ui.execute_action(UiAction::ToggleLyricsShowFurigana);
    assert!(ui.settings.lyrics_show_furigana);
}

const BLOSSOM_TTML: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word" xml:lang="en">
<head><metadata><ttm:agent type="person" xml:id="v1"/></metadata></head><body><div>
<p begin="6.2" end="11.4" ttm:agent="v1"><span begin="6.2" end="6.66">Watch </span><span begin="6.66" end="7.00">how </span><span begin="7.00" end="7.48">every </span><span begin="7.48" end="8.12">silver </span><span begin="8.12" end="8.78">wave </span><span begin="8.78" end="9.20">will </span><span begin="9.20" end="11.40">Glow</span></p>
<p begin="12.5" end="18.35" ttm:agent="v1"><span begin="12.5" end="13.22">微光</span><span begin="13.22" end="13.90">轻轻</span><span begin="13.90" end="14.54">落在</span><span begin="14.54" end="15.89">指尖</span><span begin="15.89" end="16.55">漫过</span><span begin="16.55" end="18.35">整片海面</span></p>
<p begin="19.0" end="25.0" ttm:agent="v1"><span begin="19.0" end="19.36">We </span><span begin="19.36" end="19.70">are </span><span begin="19.70" end="21.45">Unstoppable </span><span begin="21.45" end="21.79">in </span><span begin="21.79" end="22.11">the </span><span begin="22.11" end="23.66">Dark</span></p>
<p begin="29.4" end="36.22" ttm:agent="v1"><span begin="29.4" end="30.60">별빛이 </span><span begin="30.60" end="31.38">천천히 </span><span begin="31.38" end="32.02">내려와 </span><span begin="32.02" end="34.17">빛나 </span><span begin="34.17" end="36.22">영원히</span></p>
</div></body></tt>"#;

#[test]
fn blossom_lyrics_lift_and_glow_renders_cleanly() {
    let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("blossom_lyrics_proof");
    let _viz_lock = crate::audio_viz::lock_viz_globals();
    let (mut p, hwnd, com) = Page::new(windows::core::w!("BlossomLyricsProof"));
    p.cover("lp://blossom", [(34, 48, 128), (118, 36, 108), (22, 92, 146)]);
    let song = lyrics::parse_ttml_lyrics(BLOSSOM_TTML, "test").expect("blossom ttml");
    assert!(
        !p.ui.settings.lyrics_blossom_base_glow,
        "base glow must be OFF by default"
    );
    p.ui.settings.lyrics_blossom_motion = true;
    p.ui.settings.lyrics_blossom_lift_level = 2;
    p.ui.settings.lyrics_blossom_glow_boost = 1.6;
    p.ui.lyrics_view.blossom_cfg = p.ui.settings.blossom_motion_config();
    p.ui.lyrics_view.animator.blossom_cfg = p.ui.settings.blossom_motion_config();
    p.song("lp:blossom", "Glass Horizons", "AM-Light Demo", "lp://blossom", Some(song));
    p.open();

    let proof_dir = std::env::var_os("AMLIGHT_BLOSSOM_PROOF_DIR").map(PathBuf::from);
    if let Some(ref d) = proof_dir {
        std::fs::create_dir_all(d).unwrap();
    }

    // 1. Non-emphasized English words have ZERO base glow
    p.play(6.0, 7.80);
    assert_eq!(
        p.ui.lyrics_view.animator.line_states[0].blossom.peak_glow(),
        0.0,
        "non-emphasized English words must not emit base glow"
    );
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_en_normal_no_glow.png"))
            .expect("save en normal png");
    }

    // 2. English Emphasis Peak ("Watch how every silver wave will Glow")
    p.play(7.80, 10.35);
    assert!(
        p.ui.lyrics_view.animator.line_states[0].blossom.peak_glow() > 0.15,
        "expected strong emphasis glow on Glow"
    );
    let glow_word = p.ui.lyrics_view.animator.line_states[0]
        .blossom
        .words
        .last()
        .expect("Glow word");
    assert!(glow_word.chars.iter().any(|c| c.lift_dp > 6.0 && c.scale > 1.05));
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_en_glow.png")).expect("save en png");
    }

    // 3. English emphasis line-end completion ("Glow" at t=11.36s)
    p.play(10.35, 11.36);
    assert!(
        p.ui.lyrics_view.animator.line_states[0].blossom.peak_glow() > 0.25,
        "expected strong emphasis glow held through line end"
    );
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_en_tail_glow.png"))
            .expect("save en tail png");
    }

    // 4. CJK Character Wave Mid-Sweep ("微光轻轻落在指尖漫过整片海面")
    // Verify silky graduated wave heights across consecutive CJK units (finished > 3.5dp, rising < 3.5dp).
    p.play(12.3, 17.45);
    let cjk_words = &p.ui.lyrics_view.animator.line_states[1].blossom.words;
    assert!(
        cjk_words.iter().any(|w| w.display_lift_dp() > 3.5),
        "expected settled earlier CJK chars > 3.5dp"
    );
    assert!(
        cjk_words
            .iter()
            .any(|w| w.display_lift_dp() > 0.1 && w.display_lift_dp() < 3.5),
        "expected actively rising CJK char between 0.1..3.5dp for silky Blossom wave"
    );
    assert!(cjk_words.iter().all(|w| w.glow_intensity == 0.0));
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_cjk_wave.png")).expect("save cjk png");
    }

    // 5. CJK line-end ("面" at t=18.30s)
    p.play(17.45, 18.30);
    let cjk_words = &p.ui.lyrics_view.animator.line_states[1].blossom.words;
    assert!(cjk_words.iter().all(|w| w.glow_intensity == 0.0));
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_cjk_tail.png"))
            .expect("save cjk tail png");
    }

    // 6. LONG_ASCII single-pass smooth lift ("We are Unstoppable in the Dark")
    p.play(19.0, 20.30);
    let long_w = p.ui.lyrics_view.animator.line_states[2]
        .blossom
        .words
        .iter()
        .find(|w| w.meta.is_long_ascii)
        .expect("Unstoppable LONG_ASCII word");
    assert!(long_w.long_ascii_lift_dp() > 0.3);
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_long_ascii.png"))
            .expect("save long ascii png");
    }

    p.play(20.30, 23.62);
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_dark_tail.png"))
            .expect("save dark tail png");
    }

    // 7. Hangul 80-frame Motion Echo & line-end tail glow ("별빛이 천천히 내려와 빛나 영원히")
    p.play(29.2, 36.12);
    let ko_last = p.ui.lyrics_view.animator.line_states[3]
        .blossom
        .words
        .last()
        .expect("final Hangul unit");
    assert!(
        ko_last.glow_intensity > 0.25 && ko_last.sample_char_echo(0).is_some(),
        "expected final Hangul syllable with echo & glow > 0.25 at t=36.12, got glow={}",
        ko_last.glow_intensity
    );
    if let Some(ref d) = proof_dir {
        p.r.save_backbuffer_to_png(&d.join("blossom_ko_tail_echo.png"))
            .expect("save ko tail png");
    }

    assert_eq!(p.r.total_d2d_end_draw_errors(), 0);
    drop(p);
    destroy_offscreen_test_window(hwnd, com);
}
