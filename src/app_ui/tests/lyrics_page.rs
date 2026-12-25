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
