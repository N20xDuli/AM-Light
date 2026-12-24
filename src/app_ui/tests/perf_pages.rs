//! Frame cost of each page with a large library. Run alone, in release:
//! `cargo test --release --lib perf_pages -- --ignored --nocapture`
use super::*;

const SONGS: usize = 20_000;
const SCALE: f32 = 2.0;

#[path = "sampler.rs"]
mod sampler;

fn thread_cpu_ms() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut t = [FILETIME::default(); 4];
    let [a, b, k, u] = &mut t;
    unsafe { GetThreadTimes(GetCurrentThread(), a, b, k, u).expect("GetThreadTimes") };
    let ticks = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64;
    (ticks(&t[2]) + ticks(&t[3])) / 10_000.0
}

fn library() -> Vec<AgentTrackInput> {
    (0..SONGS)
        .map(|i| AgentTrackInput {
            id: format!("local:{i:05}"),
            name: format!("歌曲标题 Song Title {i}"),
            artist_name: format!("Artist {}", i % 900),
            album_name: format!("Album {}", i % 2000),
            ..Default::default()
        })
        .collect()
}

fn lyrics() -> ParsedLyrics {
    let lines = (0..60)
        .map(|i| {
            let start = i as f64 * 4.0;
            let words = ["Hold ", "me ", "closer ", "under ", "the ", "neon ", "light"];
            let mut at = 0u32;
            let syllables: Vec<_> = words
                .iter()
                .enumerate()
                .map(|(w, t)| {
                    let s = crate::lyrics::LyricSyllable {
                        text: t.to_string(),
                        start_sec: start + w as f64 * 0.5,
                        end_sec: start + (w + 1) as f64 * 0.5,
                        utf16_start: at,
                        utf16_len: t.len() as u32,
                        ..Default::default()
                    };
                    at += t.len() as u32;
                    s
                })
                .collect();
            crate::lyrics::LyricLine {
                start_sec: start,
                end_sec: start + 4.0,
                text: words.concat(),
                syllables,
                has_word_sync: true,
                translation: Some("在霓虹灯下抱紧我".to_string()),
                ..Default::default()
            }
        })
        .collect();
    ParsedLyrics {
        source_name: "AMLL".to_string(),
        is_syllable_synced: true,
        lines,
        songwriters: Vec::new(),
        source_lang: Some("en".to_string()),
    }
}

#[test]
#[ignore = "measurement, not a check"]
fn perf_pages() {
    let _data = crate::paths::ScopedTestDataDir::temp_unique("perf_pages");
    let (hwnd, com_init, small) =
        create_offscreen_test_renderer(windows::core::w!("AMLightPerfPages"));
    drop(small);
    let (w, h) = (1400.0 * SCALE, 880.0 * SCALE);
    let mut r = D2DRenderer::new(hwnd, w as u32, h as u32, SCALE).expect("D2DRenderer::new");
    let mut ui = AppUi::new(0);
    let be = PlaybackBackend::Local;
    ui.settings.playback_backend = be;
    ui.playing_backend = Some(be);
    ui.settings.theme_mode = AppThemeMode::Light;
    ui.settings.ui_surface_style = UiSurfaceStyle::FrostedGlass;
    ui.settings.frosted_glass_resolution = 0.5;
    ui.settings.frosted_glass_opacity = 0.62;
    ui.settings.window_corner_radius = 12.0;
    ui.settings.perf_policy.mode = PerfPolicyMode::MaxVisuals;
    ui.settings.visual_render_tier = VisualRenderTier::Lossless;
    ui.settings.lyrics_free_blur = false;
    ui.lyrics_view.music_free_blur = false;
    ui.current_monitor_hz = 164;
    ui.is_window_focused = true;
    let songs = library();
    let t0 = Instant::now();
    ui.local_songs = songs.clone();
    ui.local_lib_rev = ui.local_lib_rev.wrapping_add(1);
    ui.lib_songs = songs;
    println!("[PERF] copy library {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
    ui.on_playback_state_changed(SmtcState {
        active: true,
        status: "Playing".to_string(),
        title: "歌曲标题 Song Title 7".to_string(),
        artist: "Artist 7".to_string(),
        adam_id: Some("local:00007".to_string()),
        position_sec: 60.0,
        duration_sec: 240.0,
        position_is_calibrated: true,
        backend_mode: be.mode_tag().to_string(),
        ..Default::default()
    });
    ui.current_lyrics = Some(lyrics());

    let mut run = |label: &str, ui: &mut AppUi, each: &mut dyn FnMut(&mut AppUi, usize)| {
        for i in 0..40 {
            each(ui, i);
            ui.step_and_render_ex(&mut r, 1.0 / 60.0, true);
        }
        let (n, cpu, wall) = (150usize, thread_cpu_ms(), Instant::now());
        let mut worst = 0.0f64;
        for i in 0..n {
            each(ui, i);
            let f = Instant::now();
            ui.hint_live_tick(i % 24 != 0 && !label.contains("scroll") && !label.contains("typing"));
            ui.step_and_render_ex(&mut r, 1.0 / 164.0, true);
            worst = worst.max(f.elapsed().as_secs_f64() * 1000.0);
        }
        let (cpu, wall) = (thread_cpu_ms() - cpu, wall.elapsed().as_secs_f64() * 1000.0);
        let (m, both) = (60usize, Instant::now());
        for i in 0..m {
            each(ui, i);
            ui.hint_live_tick(i % 24 != 0 && !label.contains("scroll") && !label.contains("typing"));
            ui.step_and_render_ex(&mut r, 1.0 / 164.0, true);
            r.wait_for_gpu();
        }
        println!(
            "[PERF] {label:<26} cpu {:.3} ms  wall {:.3} ms  worst {worst:.2} ms  with GPU {:.3} ms  pacing {:?}",
            cpu / n as f64,
            wall / n as f64,
            both.elapsed().as_secs_f64() * 1000.0 / m as f64,
            ui.effective_frame_pacing(),
        );
        if std::env::var("AM_LIGHT_PROFILE").is_ok_and(|p| label.contains(&p)) {
            let sampler = sampler::Sampler::start();
            let until = Instant::now() + std::time::Duration::from_secs(4);
            let mut i = 0;
            while Instant::now() < until {
                each(ui, i % 150);
                ui.step_and_render_ex(&mut r, 1.0 / 164.0, true);
                i += 1;
            }
            sampler.report(label);
        }
    };
    let still = &mut |_: &mut AppUi, _: usize| {};
    let scroll = &mut |ui: &mut AppUi, i: usize| {
        ui.scroll_y = 400.0 + i as f32 * 37.0;
        ui.scroll_target_y = ui.scroll_y;
    };
    for (style, tag) in [
        (UiSurfaceStyle::FrostedGlass, "frosted"),
        (UiSurfaceStyle::LiquidGlass, "liquid"),
        (UiSurfaceStyle::Solid, "solid"),
    ] {
        ui.settings.ui_surface_style = style;
        ui.show_lyrics_overlay = false;
        ui.route = PageRoute::LocalMusic;
        run(&format!("{tag} local still"), &mut ui, still);
        run(&format!("{tag} local scroll"), &mut ui, scroll);
        let typing = &mut |ui: &mut AppUi, i: usize| {
            ui.local_filter_query = format!("song title {}", i % 50);
        };
        run(&format!("{tag} local typing"), &mut ui, typing);
        ui.local_filter_query.clear();
        ui.route = PageRoute::LibSongs;
        run(&format!("{tag} songs scroll"), &mut ui, scroll);
        ui.scroll_y = 0.0;
        ui.scroll_target_y = 0.0;
        ui.route = PageRoute::Home;
        run(&format!("{tag} home still"), &mut ui, still);
        ui.route = PageRoute::Settings;
        run(&format!("{tag} settings"), &mut ui, still);
        ui.route = PageRoute::Visualizer;
        for viz in crate::visualizers::VizStyle::ALL {
            ui.viz_state.style = viz;
            run(&format!("{tag} viz {viz:?}"), &mut ui, still);
        }
        ui.route = PageRoute::LocalMusic;
        ui.show_lyrics_overlay = true;
        let play = &mut |ui: &mut AppUi, i: usize| {
            ui.playhead_anchor_sec = 60.0 + i as f64 / 60.0;
            ui.playhead_anchor_inst = Instant::now();
        };
        run(&format!("{tag} lyrics"), &mut ui, play);
    }
    drop(ui);
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}
