//! One row of a song list: which columns fit, and how the row is painted.
use super::*;

const DUR_W: f32 = 58.0;
const EXPLICIT_BADGE: f32 = 14.0;

/// What a list has in common for all its rows.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app_ui) struct TrackRowStyle<'a> {
    /// Album rows start with the track number; every other list shows the cover.
    pub numbered: bool,
    pub fallback_art: Option<&'a str>,
    /// Rows by this artist don't repeat the name.
    pub album_artist: &'a str,
    /// Some rows name an album, so the list gets an album column when there is room.
    pub has_albums: bool,
    /// Artist pages: the artist is known, so the album goes under the title.
    pub album_sub: bool,
    /// The page already says that everything is Hi-Res.
    pub hide_hires: bool,
}

/// Column positions relative to the left edge of the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app_ui) struct TrackRowColumns {
    pub row_h: f32,
    pub lead_w: f32,
    pub title_x: f32,
    pub title_right: f32,
    /// `(x, width)`; `None` puts the artist under the title.
    pub artist: Option<(f32, f32)>,
    pub album: Option<(f32, f32)>,
    pub dur_x: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum TrackLink {
    Artist,
    Album,
}

/// State of a single row at the moment it is painted.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app_ui) struct TrackRowPaint<'a> {
    pub style: TrackRowStyle<'a>,
    pub is_cur: bool,
    pub is_loading: bool,
    pub is_playing: bool,
    pub hov_t: f32,
    pub bars: [f32; 5],
    pub show_source_badge: bool,
    /// Keeps room for a second button on every row, so durations line up.
    pub reserve_button: bool,
    pub show_download: bool,
    pub button_hov_t: f32,
    pub dots_hov_t: f32,
    pub link: Option<TrackLink>,
    pub mouse_down: bool,
    pub mouse_pos: (f32, f32),
    pub glass_off: bool,
}

impl<'a> TrackRowStyle<'a> {
    pub fn row_height(&self) -> f32 {
        if self.numbered {
            48.0
        } else {
            Theme::TRACK_ROW_HEIGHT
        }
    }

    /// The album column goes first when the list gets narrow, then the artist moves under the title.
    pub fn columns(&self, w: f32, reserve_button: bool) -> TrackRowColumns {
        let (lead_w, title_x) = if self.numbered { (30.0, 42.0) } else { (42.0, 56.0) };
        let dur_x = w - if reserve_button { 68.0 } else { 36.0 } - DUR_W;
        let single = self.numbered || self.album_sub || w < 560.0;
        let (artist, album) = if single {
            (None, None)
        } else if self.has_albums && w >= 840.0 {
            let (ax, bx) = ((w * 0.45).round(), (w * 0.67).round());
            (Some((ax, bx - ax - 16.0)), Some((bx, dur_x - bx - 12.0)))
        } else {
            let ax = (w * 0.56).round();
            (Some((ax, dur_x - ax - 12.0)), None)
        };
        TrackRowColumns {
            row_h: self.row_height(),
            lead_w,
            title_x,
            title_right: artist.map_or(dur_x - 12.0, |(ax, _)| ax - 16.0),
            artist,
            album,
            dur_x,
        }
    }

    /// Second line under the title, when the row needs one.
    pub fn sub_line<'t>(
        &self,
        cols: &TrackRowColumns,
        tr: &'t AgentTrackInput,
    ) -> Option<(TrackLink, &'t str)> {
        let (link, text) = if cols.artist.is_some() {
            return None;
        } else if self.album_sub {
            (TrackLink::Album, tr.album_name.trim())
        } else {
            (TrackLink::Artist, tr.artist_name.trim())
        };
        let known = link == TrackLink::Artist && text.eq_ignore_ascii_case(self.album_artist.trim());
        (!text.is_empty() && !known).then_some((link, text))
    }
}

/// `3:07`, `1:02:45`; empty while the length is unknown.
pub(in crate::app_ui) fn format_row_duration(sec: f64) -> String {
    if !sec.is_finite() || sec < 0.5 {
        return String::new();
    }
    let s = sec.floor() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format_dur(sec)
    }
}

/// Song, artist and album names stay as they are; only our own "未知…" fillers are translated.
pub(in crate::app_ui) fn track_text(name: &str) -> std::borrow::Cow<'_, str> {
    if name.starts_with("未知") {
        i18n::translate_ui_text(name)
    } else {
        std::borrow::Cow::Borrowed(name)
    }
}

/// Marks that the page adds to `audio_traits` while it reads an album.
pub(in crate::app_ui) const TRAIT_EXPLICIT: &str = "explicit";
const TRAIT_DISC: &str = "disc:";
const TRAIT_NUMBER: &str = "track-no:";

pub(in crate::app_ui) fn album_position_traits(disc: Option<u64>, number: Option<u64>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(d) = disc.filter(|&d| d > 0) {
        out.push(format!("{TRAIT_DISC}{d}"));
    }
    if let Some(n) = number.filter(|&n| n > 0) {
        out.push(format!("{TRAIT_NUMBER}{n}"));
    }
    out
}

fn trait_number(tr: &AgentTrackInput, prefix: &str) -> Option<usize> {
    tr.audio_traits.iter().find_map(|t| t.strip_prefix(prefix)?.parse().ok())
}

pub(in crate::app_ui) fn track_disc(tr: &AgentTrackInput) -> Option<usize> {
    trait_number(tr, TRAIT_DISC)
}

/// The number printed on the album, or the position in the list when it isn't known.
pub(in crate::app_ui) fn track_number(tr: &AgentTrackInput, position: usize) -> usize {
    trait_number(tr, TRAIT_NUMBER).unwrap_or(position + 1)
}

/// Badge on the right of the title; moves the title's right edge in.
struct RowBadge<'t> {
    label: &'t str,
    bg: Color,
    fg: Color,
    edge: f32,
    w: f32,
}

fn netease_badge_colors(ne: &netease_api::NetEaseTrackAccess) -> (Color, Color) {
    let unavailable = ne.play == netease_api::NePlayAccess::Unavailable;
    if Theme::is_light() {
        if !unavailable && ne.requires_vip {
            (Color::rgba(198, 128, 0, 0.14), Color::rgb(154, 96, 0))
        } else if unavailable {
            (Color::rgba(0, 0, 0, 0.06), Color::rgb(98, 98, 106))
        } else {
            (Color::rgba(0, 0, 0, 0.06), Theme::text_secondary())
        }
    } else if unavailable && ne.no_copyright {
        (Color::rgba(150, 152, 165, 0.16), Color::rgba(186, 188, 198, 0.85))
    } else if ne.requires_vip {
        (Color::rgba(245, 195, 66, 0.18), Color::rgba(252, 214, 102, 0.96))
    } else {
        (Color::rgba(255, 255, 255, 0.10), Color::rgba(220, 222, 230, 0.88))
    }
}

fn pending_badge_colors() -> (Color, Color) {
    let accent = Theme::accent();
    if Theme::is_light() {
        (accent.with_alpha(0.12), accent.lerp(Color::rgb(0, 0, 0), 0.2))
    } else {
        (
            accent.with_alpha(0.18),
            accent.lerp(Color::rgb(255, 255, 255), 0.45).with_alpha(0.96),
        )
    }
}

impl AppUi {
    /// Row for lists that have no style of their own (all songs, the playlist change animation).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn render_track_row_visuals(
        r: &mut D2DRenderer,
        x0: f32,
        ry: f32,
        w: f32,
        track_num: usize,
        tr: &AgentTrackInput,
        is_cur: bool,
        is_row_loading: bool,
        is_playing_now: bool,
        hov_t: f32,
        bars5: [f32; 5],
        show_source_badge: bool,
        reserve_upload_col: bool,
        show_quick_download: bool,
        upload_hov_t: f32,
        dots_hov_t: f32,
        mouse_down: bool,
        mouse_pos: (f32, f32),
        glass_off: bool,
    ) {
        let paint = TrackRowPaint {
            style: TrackRowStyle { has_albums: true, ..Default::default() },
            is_cur,
            is_loading: is_row_loading,
            is_playing: is_playing_now,
            hov_t,
            bars: bars5,
            show_source_badge,
            reserve_button: reserve_upload_col,
            show_download: show_quick_download,
            button_hov_t: upload_hov_t,
            dots_hov_t,
            link: None,
            mouse_down,
            mouse_pos,
            glass_off,
        };
        Self::paint_track_row(r, x0, ry, w, track_num, tr, &paint);
    }

    pub(in crate::app_ui) fn paint_track_row(
        r: &mut D2DRenderer,
        x0: f32,
        ry: f32,
        w: f32,
        track_num: usize,
        tr: &AgentTrackInput,
        p: &TrackRowPaint<'_>,
    ) {
        let ne = netease_api::inspect_ne_track_access(tr);
        let is_pending = tr.audio_traits.iter().any(|t| t == "am-pending-sync")
            || tr.id.starts_with(am_import::AM_PENDING_ID_PREFIX);
        let is_ne_inline = p.show_source_badge && ne.is_netease;
        let show_upload = is_ne_inline && !is_pending;
        let cols = p
            .style
            .columns(w, p.reserve_button || show_upload || p.show_download);
        let row_h = cols.row_h;
        let active = p.is_cur || p.is_loading;

        let row = RectF::new(x0 - 8.0, ry, w + 16.0, row_h);
        if active {
            r.fill_rounded_rect(row, 9.0, Theme::row_active());
        } else if p.hov_t > 0.005 {
            let rh = Theme::row_hover();
            r.fill_rounded_rect(row, 9.0, rh.with_alpha(rh.a * p.hov_t));
        }

        if p.style.numbered {
            Self::paint_row_number(r, RectF::new(x0, ry, cols.lead_w, row_h), track_num, p);
        } else {
            Self::paint_row_cover(r, RectF::new(x0, ry + 7.0, 42.0, 42.0), track_num, tr, p);
        }

        let mut title_x = x0 + cols.title_x;
        let mut title_right = x0 + cols.title_right;
        if is_ne_inline {
            let icon_color = if ne.play == netease_api::NePlayAccess::Unavailable {
                Color::rgba(148, 150, 162, 0.72)
            } else if ne.requires_vip {
                Color::rgba(245, 195, 66, 1.0)
            } else {
                Color::rgba(236, 65, 65, 1.0)
            };
            let icon = RectF::new(title_x, ry + (row_h - 16.0) * 0.5, 16.0, 16.0);
            r.draw_icon(SfIcon::NetEaseCloud, icon, icon_color);
            title_x += 22.0;
        } else if p.show_source_badge && is_pending {
            let icon = RectF::new(title_x, ry + (row_h - 15.0) * 0.5, 15.0, 15.0);
            r.draw_icon(SfIcon::UploadCloud, icon, Theme::accent());
            title_x += 21.0;
        }

        let pending_label = tr
            .audio_traits
            .iter()
            .find_map(|t| t.strip_prefix("am-pending-badge:"));
        let is_bili = tr.id.starts_with("bili:")
            || tr.kind.as_deref().is_some_and(|k| k.starts_with("bili-"));
        let mut hires = false;
        let mut badge = None;
        let cjk_badge_w = |s: &str| (s.chars().count() as f32 * 10.8 + 16.0).clamp(48.0, 112.0);
        if is_ne_inline {
            badge = pending_label.or_else(|| ne.row_badge_text()).map(|label| {
                let (bg, fg) = if is_pending {
                    pending_badge_colors()
                } else {
                    netease_badge_colors(&ne)
                };
                RowBadge { label, bg, fg, edge: 0.32, w: cjk_badge_w(label) }
            });
        } else if p.show_source_badge && is_pending {
            let label = pending_label.unwrap_or("待同步");
            let (bg, fg) = pending_badge_colors();
            badge = Some(RowBadge { label, bg, fg, edge: 0.32, w: cjk_badge_w(label) });
        } else if is_bili {
            match bilibili_api::bili_audio_badge_from_traits(&tr.audio_traits) {
                Some("Hi-Res") => hires = true,
                Some(label) => {
                    let (bg, fg) = match (Theme::is_light(), label) {
                        (true, "FLAC") => (Color::rgba(15, 118, 110, 0.13), Color::rgb(13, 110, 102)),
                        (true, _) => (Color::rgba(29, 78, 216, 0.12), Color::rgb(29, 78, 216)),
                        (false, "FLAC") => {
                            (Color::rgba(48, 209, 192, 0.16), Color::rgb(64, 224, 208))
                        }
                        (false, _) => (Color::rgba(148, 178, 255, 0.18), Color::rgb(176, 198, 255)),
                    };
                    let w = (label.chars().count() as f32 * 8.4 + 14.0).clamp(42.0, 74.0);
                    badge = Some(RowBadge { label, bg, fg, edge: 0.36, w });
                }
                None => {}
            }
        } else {
            hires = tr.audio_traits.iter().any(|t| t == "hi-res-lossless");
        }
        if hires && !p.style.hide_hires && title_right - title_x > 112.0 {
            let b = RectF::new(title_right - 58.0, ry + (row_h - 15.0) * 0.5, 58.0, 15.0);
            r.draw_hires_badge(b, false, Theme::text_secondary());
            title_right = b.x - 8.0;
        }
        if let Some(b) = badge.filter(|b| title_right - title_x > b.w + 54.0) {
            let rect = RectF::new(title_right - b.w, ry + (row_h - 19.0) * 0.5, b.w, 19.0);
            r.fill_rounded_rect(rect, 6.0, b.bg);
            r.stroke_rounded_rect(rect, 6.0, b.fg.with_alpha(b.edge), 0.75);
            r.draw_text(b.label, rect, 10.2, 600, b.fg, TextAlign::Center, true, false);
            title_right = rect.x - 8.0;
        }

        let title_color = if active {
            Theme::accent()
        } else if is_ne_inline && ne.play == netease_api::NePlayAccess::Unavailable {
            Theme::text_muted()
        } else {
            Theme::text_primary()
        };
        let weight = if active { 600 } else { 400 };
        let sub = p.style.sub_line(&cols, tr);
        let explicit = tr.audio_traits.iter().any(|t| t == TRAIT_EXPLICIT);
        let title_w = (title_right - title_x - if explicit { EXPLICIT_BADGE + 6.0 } else { 0.0 })
            .max(40.0);
        let (title_y, title_h) = match sub {
            Some(_) => (ry + row_h * 0.5 - 19.0, 20.0),
            None => (ry, row_h),
        };
        let name = track_text(&tr.name);
        r.draw_text_raw(
            &name,
            RectF::new(title_x, title_y, title_w, title_h),
            14.5,
            weight,
            title_color,
            TextAlign::Left,
            true,
            false,
        );
        if explicit {
            let shown = r.measure_single_line_text_width(&name, 14.5, weight).min(title_w);
            let e = RectF::new(
                title_x + shown + 6.0,
                title_y + (title_h - EXPLICIT_BADGE) * 0.5,
                EXPLICIT_BADGE,
                EXPLICIT_BADGE,
            );
            r.fill_rounded_rect(e, 3.2, Theme::text_secondary().with_alpha(0.72));
            r.draw_text_raw(
                "E",
                e,
                9.4,
                700,
                Theme::bg_primary(),
                TextAlign::Center,
                true,
                false,
            );
        }

        let mut link_text = |text: &str, rect: RectF, size: f32, link: TrackLink| {
            let on = p.link == Some(link);
            let color = if on { Theme::text_primary() } else { Theme::text_secondary() };
            let text = track_text(text);
            r.draw_text_raw(&text, rect, size, 400, color, TextAlign::Left, true, false);
            if on {
                let lw = r.measure_single_line_text_width(&text, size, 400).min(rect.w);
                let ly = rect.center_y() + size * 0.56;
                r.draw_line(rect.x, ly, rect.x + lw, ly, color.with_alpha(color.a * 0.7), 1.0);
            }
        };
        if let Some((link, text)) = sub {
            let rect = RectF::new(title_x, ry + row_h * 0.5 + 1.0, title_right - title_x, 17.0);
            link_text(text, rect, 12.2, link);
        }
        if let Some((ax, aw)) = cols.artist {
            link_text(&tr.artist_name, RectF::new(x0 + ax, ry, aw, row_h), 13.8, TrackLink::Artist);
        }
        if let Some((bx, bw)) = cols.album {
            link_text(&tr.album_name, RectF::new(x0 + bx, ry, bw, row_h), 13.8, TrackLink::Album);
        }

        r.draw_mono_text(
            &format_row_duration(tr.duration_sec),
            RectF::new(x0 + cols.dur_x, ry, DUR_W, row_h),
            13.2,
            400,
            Theme::text_secondary(),
            TextAlign::Right,
            true,
        );

        let btn_y = ry + (row_h - 28.0) * 0.5;
        let side_btn = RectF::new(x0 + w - 60.0, btn_y, 28.0, 28.0);
        if show_upload {
            Self::paint_row_button_glass(r, side_btn, p.button_hov_t, p);
            let a = p.button_hov_t.clamp(0.0, 1.0);
            let color = if ne.play == netease_api::NePlayAccess::Unavailable
                || ne.download == netease_api::NeDownloadAccess::Restricted
            {
                Theme::text_muted().with_alpha(0.65).lerp(Theme::signal_amber(), a)
            } else {
                Theme::text_secondary().lerp(Theme::accent(), a)
            };
            r.draw_icon(SfIcon::UploadCloud, side_btn.inset(5.5, 5.5), color);
        } else if p.show_download {
            Self::paint_row_button_glass(r, side_btn, p.button_hov_t, p);
            let color = Theme::text_secondary().lerp(Theme::accent(), p.button_hov_t.clamp(0.0, 1.0));
            r.draw_icon(SfIcon::DownloadCircle, side_btn.inset(5.5, 5.5), color);
        }
        let dots = RectF::new(x0 + w - 28.0, btn_y, 28.0, 28.0);
        Self::paint_row_button_glass(r, dots, p.dots_hov_t, p);
        // Quiet until the pointer is on the row, so a long list doesn't end in a column of dots.
        let dots_t = p.hov_t.max(p.dots_hov_t).clamp(0.0, 1.0);
        r.draw_icon(
            SfIcon::MoreDots,
            dots.inset(6.5, 6.5),
            Theme::text_muted().lerp(Theme::text_primary(), dots_t),
        );

        // The highlight has its own edge; a hairline across its rounded corners looks like a flaw.
        let sep = Theme::separator();
        let sep_a = if active { 0.0 } else { sep.a * (1.0 - p.hov_t.clamp(0.0, 1.0)) };
        r.draw_line(
            x0 + cols.title_x,
            ry + row_h,
            x0 + w,
            ry + row_h,
            sep.with_alpha(sep_a),
            1.0,
        );
    }

    fn paint_row_button_glass(r: &mut D2DRenderer, rect: RectF, hov_t: f32, p: &TrackRowPaint<'_>) {
        let a = hov_t.clamp(0.0, 1.0);
        if a <= 0.005 {
            return;
        }
        let hov = a > 0.35 && rect.contains(p.mouse_pos.0, p.mouse_pos.1);
        r.draw_liquid_glass_button_alpha(
            rect,
            rect.h * 0.5,
            GlassBtnVariant::Regular,
            hov,
            p.mouse_down && hov,
            p.mouse_pos,
            p.glass_off,
            a,
        );
    }

    /// Number → play glyph on hover; bars while it plays, and a pause glyph over them on hover.
    fn paint_row_number(r: &mut D2DRenderer, lead: RectF, number: usize, p: &TrackRowPaint<'_>) {
        let glyph = |s: f32| RectF::new(lead.center_x() - s * 0.5, lead.center_y() - s * 0.5, s, s);
        let hov = p.hov_t.clamp(0.0, 1.0);
        let accent = Theme::accent();
        if p.is_cur && p.is_playing && !p.is_loading {
            if hov < 0.98 {
                r.draw_live_equalizer_bars(glyph(20.0), accent.with_alpha(1.0 - hov), &p.bars, true);
            }
            if hov > 0.02 {
                r.draw_icon(SfIcon::Pause, glyph(15.0), accent.with_alpha(hov));
            }
        } else if p.is_cur && !p.is_loading {
            r.draw_icon(SfIcon::Play, glyph(15.0), accent);
        } else {
            let color = if p.is_loading { accent } else { Theme::text_secondary() };
            let hov = if p.is_loading { 0.0 } else { hov };
            if hov < 0.98 {
                r.draw_mono_text(
                    &number.to_string(),
                    lead,
                    14.0,
                    if p.is_loading { 600 } else { 400 },
                    color.with_alpha(color.a * (1.0 - hov)),
                    TextAlign::Center,
                    true,
                );
            }
            if hov > 0.02 {
                let c = Theme::text_primary();
                r.draw_icon(SfIcon::Play, glyph(15.0), c.with_alpha(c.a * hov));
            }
        }
    }

    fn paint_row_cover(
        r: &mut D2DRenderer,
        thumb: RectF,
        number: usize,
        tr: &AgentTrackInput,
        p: &TrackRowPaint<'_>,
    ) {
        let drew_art = (tr.artwork_url.is_some() || p.style.fallback_art.is_some())
            && r.draw_rounded_artwork_with_underlay(
                tr.artwork_url.as_deref(),
                p.style.fallback_art,
                false,
                thumb,
                6.0,
                1.0,
            );
        if !drew_art {
            r.fill_rounded_rect(thumb, 6.0, Theme::bg_elevated());
            r.draw_mono_text(
                &number.to_string(),
                thumb,
                12.0,
                500,
                Theme::text_muted(),
                TextAlign::Center,
                true,
            );
        }
        // While playback buffers the cover stays clean; the spinner lives on the controls only.
        if p.is_loading {
            return;
        }
        let hov = p.hov_t.clamp(0.0, 1.0);
        let glyph = thumb.inset(11.0, 11.0);
        if p.is_cur && p.is_playing {
            r.fill_rounded_rect(thumb, 6.0, Color::rgba(0, 0, 0, 0.48));
            if hov < 0.98 {
                r.draw_live_equalizer_bars(
                    thumb.inset(9.5, 10.0),
                    Theme::accent().with_alpha(1.0 - hov),
                    &p.bars,
                    true,
                );
            }
            if hov > 0.02 {
                r.draw_icon(SfIcon::Pause, glyph, Color::rgba(255, 255, 255, hov));
            }
        } else if p.is_cur {
            r.fill_rounded_rect(thumb, 6.0, Color::rgba(0, 0, 0, 0.44));
            r.draw_icon(SfIcon::Play, glyph, Theme::accent());
        } else if hov > 0.005 {
            r.fill_rounded_rect(thumb, 6.0, Color::rgba(0, 0, 0, 0.44 * hov));
            r.draw_icon(SfIcon::Play, glyph, Color::rgba(255, 255, 255, hov));
        }
    }

    /// The artist or album name under the pointer, with the rectangle that reacts to a click.
    pub(in crate::app_ui) fn track_link_at(
        &self,
        r: &mut D2DRenderer,
        tr: &AgentTrackInput,
        x0: f32,
        ry: f32,
        cols: &TrackRowColumns,
        style: &TrackRowStyle<'_>,
    ) -> Option<(TrackLink, RectF)> {
        let (mx, my) = self.mouse_pos;
        let mut hit = |link: TrackLink, text: &str, x: f32, w: f32, y: f32, h: f32, size: f32| {
            if text.trim().is_empty() || text.starts_with("未知") {
                return None;
            }
            let area = RectF::new(x0 + x, y, w, h);
            if !area.contains(mx, my) {
                return None;
            }
            let shown = r.measure_single_line_text_width(text, size, 400).min(w);
            let rect = RectF::new(area.x, area.y, shown, area.h);
            rect.contains(mx, my).then_some((link, rect))
        };
        let line_y = ry + (cols.row_h - 28.0) * 0.5;
        if let Some((link, text)) = style.sub_line(cols, tr) {
            let w = cols.title_right - cols.title_x;
            return hit(link, text, cols.title_x, w, ry + cols.row_h * 0.5, 22.0, 12.2);
        }
        if let Some((x, w)) = cols.artist {
            let found = hit(TrackLink::Artist, &tr.artist_name, x, w, line_y, 28.0, 13.8);
            if found.is_some() {
                return found;
            }
        }
        let (x, w) = cols.album?;
        hit(TrackLink::Album, &tr.album_name, x, w, line_y, 28.0, 13.8)
    }
}
