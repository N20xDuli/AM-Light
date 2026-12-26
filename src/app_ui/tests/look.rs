//! Icons and hairlines checked on real pixels. Set `AM_LIGHT_LOOK_PROOF_DIR` to keep
//! the pictures.

use super::*;

const ALL_ICONS: [SfIcon; 64] = {
    use SfIcon::*;
    [
        House, Grid, Radio, Visualizer, Clock, Mic, Albums, MusicNote, PersonSquare,
        DownloadCircle, PlaylistGrid, Star, Search, ChevronLeft, ChevronRight, ChevronUp,
        ChevronDown, SidebarLeft, Play, Pause, Prev, Next, Shuffle, Repeat, RepeatOne, Translate,
        LyricsBubble, QueueList, MoreDots, Plus, Check, Gear, Speaker, Folder, Trash, Refresh,
        Sparkles, WinMinimize, WinMaximize, WinRestore, WinClose, FullscreenEnter, FullscreenExit,
        MinimalMode, ExpandWindow, NetEaseCloud, UploadCloud, ListenTogetherPeople, Heartbeat,
        Comment, ThumbUp, ThumbUpFilled, Sun, Moon, SparklesOutline, Monitor, Layers, SquareBox,
        Bell, Flame, BiliTv, PlaylistNote, Share, Phonetic,
    ]
};

fn finish(r: &mut D2DRenderer, name: &str) -> (usize, Vec<u8>) {
    r.end_draw_and_present(false);
    assert_eq!(r.total_d2d_end_draw_errors(), 0);
    if let Some(dir) = std::env::var_os("AM_LIGHT_LOOK_PROOF_DIR") {
        r.save_backbuffer_to_png(&PathBuf::from(dir).join(name)).unwrap();
    }
    let (w, _, px) = r.readback_backbuffer_bgra().unwrap();
    (w as usize, px)
}

#[test]
fn every_icon_draws_at_every_scale() {
    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightIconSheetTest"));
    const CELL: f32 = 32.0;
    const COLS: usize = 16;
    let (bg, ink) = (Color::rgb(16, 16, 19), Color::rgb(245, 245, 247));
    for dpi in [1.0f32, 1.25, 1.5, 2.0] {
        let size = (CELL * COLS as f32 * dpi) as u32;
        r.resize(size, size, dpi);
        r.begin_draw(bg);
        let mut boxes = Vec::new();
        for (row, side) in [16.0f32, 20.0, 24.0].into_iter().enumerate() {
            for (i, icon) in ALL_ICONS.into_iter().enumerate() {
                let x = (i % COLS) as f32 * CELL + (CELL - side) * 0.5;
                let y = (row * 4 + i / COLS) as f32 * CELL + (CELL - side) * 0.5;
                let rect = RectF::new(x, y, side, side);
                r.draw_icon(icon, rect, ink);
                boxes.push((icon, side, rect));
            }
        }
        let (stride, px) = finish(&mut r, &format!("icons-{dpi}.png"));
        for (icon, side, rect) in boxes {
            let span = |from: f32| (from * dpi).ceil() as usize..((from + side) * dpi) as usize;
            let inside = span(rect.y)
                .flat_map(|y| span(rect.x).map(move |x| (x, y)))
                .filter(|&(x, y)| px[(y * stride + x) * 4] > 60)
                .count();
            assert!(inside >= 6, "{icon:?} at {side} DIP and {dpi}x is blank");
        }
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}

#[test]
fn borders_and_separators_are_one_sharp_pixel() {
    let (hwnd, com_init, mut r) =
        create_offscreen_test_renderer(windows::core::w!("AMLightHairlineTest"));
    let white = Color::rgb(255, 255, 255);
    for dpi in [1.0f32, 1.25, 1.5] {
        r.resize((200.0 * dpi) as u32, (120.0 * dpi) as u32, dpi);
        r.begin_draw(Color::rgb(0, 0, 0));
        r.stroke_rounded_rect(RectF::new(20.0, 20.0, 80.0, 40.0), 8.0, white, 1.0);
        r.draw_line(20.0, 80.0, 100.0, 80.0, white, 1.0);
        let (stride, px) = finish(&mut r, &format!("hairline-{dpi}.png"));
        let at = |x: f32, y: usize| px[(y * stride + (x * dpi) as usize) * 4];
        for (what, x, top) in [("border", 60.0, 20.0), ("separator", 60.0, 80.0)] {
            let first = (top * dpi) as usize;
            let column: Vec<u8> = (first - 2..first + 3).map(|y| at(x, y)).collect();
            // Antialiasing may leave a trace on the next pixel, too faint to blur the line.
            let sharp = column.iter().zip([0u8, 0, 255, 0, 0]).all(|(a, b)| a.abs_diff(b) <= 16);
            assert!(sharp, "{what} at {dpi}x: {column:?}");
        }
    }
    drop(r);
    destroy_offscreen_test_window(hwnd, com_init);
}
