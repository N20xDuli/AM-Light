use super::shelf::{ShelfCard, ShelfGrid, ShelfItems, FEATURE_TEXT_H};
use super::*;

/// Songs a chart shows before it is expanded.
const RANKED_PREVIEW: usize = 10;
/// Free space below a shelf.
const SHELF_GAP: f32 = 30.0;
const COVER_RADIUS: f32 = 12.0;
/// Text over the lower part of a cover.
const ON_COVER: Color = Color::rgb(255, 255, 255);

/// What all shelves of one page share.
struct ShelfPage {
    x0: f32,
    w: f32,
    area: RectF,
    win_h: f32,
    dpi_scale: f32,
    /// The pointer may highlight cards (it is not on the top bar).
    hover: bool,
    motion: bool,
    /// The New page: one kind of large card, and large covers only for the cards in view.
    discover: bool,
}

impl ShelfPage {
    fn shows(&self, y: f32, h: f32) -> bool {
        y + h > 0.0 && y < self.win_h
    }
}

struct ShelfRow<'a> {
    /// Tells the shelf apart from the others while it scrolls or is expanded.
    id: &'a str,
    index: usize,
    layout: HomeSectionLayout,
    items: ShelfItems<'a>,
    /// Songs play the whole section from (`from_browse`, section index).
    section: Option<(bool, usize)>,
}

/// Pointer state of the card being drawn.
#[derive(Clone, Copy)]
struct CardHover {
    t: f32,
    press: f32,
}

/// Animated covers seen while drawing Home, nearest to the middle of the window first.
#[derive(Default)]
struct MotionScan {
    visible: Vec<(String, u32, f32)>,
    ahead: Vec<(String, u32, f32)>,
}

/// Button of a shelf heading.
struct ShelfMore {
    action: UiAction,
    label: String,
}

fn push_hit(hits: &mut Vec<HitRegion>, clip: RectF, rect: RectF, action: UiAction) {
    if let Some(rect) = intersect_rect(clip, rect) {
        hits.push(HitRegion { rect, action });
    }
}

/// `rect` shrunk a little around its centre while the mouse button is down on it.
fn pressed_rect(rect: RectF, press: f32) -> RectF {
    let k = 0.0125 * press;
    rect.inset(rect.w * k, rect.h * k)
}

/// Whether two song IDs come from the same catalog, so that different ones mean different songs.
/// The Apple Music library has IDs of its own for songs of the catalog.
fn comparable_ids(a: &str, b: &str) -> bool {
    let digits = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    let service = |id: &str| id.split_once(':').map(|(service, _)| service.to_string());
    (digits(a) && digits(b)) || service(a).is_some_and(|s| service(b) == Some(s))
}

impl AppUi {
    /// Renders a circular Liquid Glass card hover action button (`Play` or `•••`) driven
    /// continuously by `hov_t` (`opacity = hov_t`, `scale = 0.88 + 0.12 * ease_out(hov_t)`).
    /// Renders whenever `hov_t > 0.005` (never boolean-gated on `is_hovered`) so the instant
    /// the pointer leaves a card, opacity and scale begin gliding smoothly to `0.0`.
    pub(in crate::app_ui) fn draw_card_hover_action_circle(
        &self,
        r: &mut D2DRenderer,
        base_rect: RectF,
        icon: SfIcon,
        icon_inset: f32,
        hov_t: f32,
    ) {
        let alpha = hov_t.clamp(0.0, 1.0);
        if alpha <= 0.005 {
            return;
        }
        let ease_out = 1.0 - (1.0 - alpha).powi(3);
        let scale = if self.settings.reduce_motion {
            1.0
        } else {
            0.88 + 0.12 * ease_out
        };
        let w = base_rect.w * scale;
        let h = base_rect.h * scale;
        let rect = RectF::new(
            base_rect.center_x() - w * 0.5,
            base_rect.center_y() - h * 0.5,
            w,
            h,
        );
        let pc_hov = alpha > 0.35 && base_rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button_alpha(
            rect,
            w.min(h) * 0.5,
            GlassBtnVariant::Regular,
            pc_hov,
            self.mouse_down && pc_hov,
            self.mouse_pos,
            self.glass_off(),
            alpha,
        );
        let scaled_inset = icon_inset * scale;
        r.draw_icon(
            icon,
            rect.inset(scaled_inset, scaled_inset),
            Theme::text_primary().with_alpha(alpha),
        );
    }

    /// Large title of Home, New and Radio. Returns where the content starts.
    fn draw_shelf_page_heading(r: &mut D2DRenderer, x0: f32, y: f32, w: f32, heading: &str) -> f32 {
        r.draw_text(
            heading,
            RectF::new(x0, y, w, 40.0),
            30.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        y + 52.0
    }

    /// Fades the content in where the loading placeholders were. Pop the layer after `true`.
    pub(in crate::app_ui) fn begin_page_reveal(&self, r: &D2DRenderer, top: f32) -> bool {
        if !self.shelves.is_revealing() {
            return false;
        }
        let a = self.shelves.area;
        let top = top.max(a.y);
        r.push_opacity_layer(
            RectF::new(a.x, top, a.w, a.bottom() - top),
            self.shelves.reveal_alpha(),
        )
    }

    /// Spotify pages also work without an account: a slim banner offers the sign-in.
    fn draw_spotify_guest_banner(&mut self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        if self.settings.playback_backend != PlaybackBackend::Spotify
            || !matches!(self.route, PageRoute::Home | PageRoute::Browse)
            || self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
            || self.spotify_status.logged_in
            || !self.settings.spotify_token.trim().is_empty()
            || spotify_api::has_saved_session()
        {
            return y;
        }
        let accent = PlaybackBackend::Spotify.accent_color();
        let buttons = [
            ("登录 Spotify", Some(accent), UiAction::StartSpotifyLogin),
            ("粘贴 sp_dc 或令牌", None, UiAction::PasteSpotifyToken),
        ];
        let widths = [0, 1].map(|i: usize| {
            let label = i18n::ui_label(buttons[i].0);
            r.measure_single_line_text_width(&label, 12.0, 600).ceil() + 30.0
        });
        let text = "登录后可同步歌单和推荐，并播放完整歌曲";
        let text_w =
            r.measure_single_line_text_width(&i18n::translate_ui_text(text), 12.6, 500).ceil() + 2.0;
        let buttons_w = widths[0] + widths[1] + 8.0;
        // Too narrow for one line: the buttons go below the text.
        let stacked = w < text_w + buttons_w + 44.0;
        let h = if stacked { 92.0 } else { 52.0 };
        let banner = RectF::new(x0, y, w, h);
        if banner.bottom() > 0.0 && banner.y < r.logical_height() {
            r.fill_rounded_rect(banner, 12.0, Theme::bg_elevated());
            r.stroke_rounded_rect(banner, 12.0, accent.with_alpha(0.32), 1.0);
            r.draw_text(
                text,
                RectF::new(
                    x0 + 16.0,
                    if stacked { y + 10.0 } else { y },
                    if stacked { w - 32.0 } else { w - buttons_w - 40.0 },
                    if stacked { 28.0 } else { h },
                ),
                12.6,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            let by = if stacked { banner.bottom() - 44.0 } else { y + 10.0 };
            let mut bx = if stacked { x0 + 16.0 } else { banner.right() - 12.0 - buttons_w };
            for ((label, tint, action), bw) in buttons.into_iter().zip(widths) {
                let bw = bw.min(banner.right() - 12.0 - bx);
                self.draw_ipad_pill_btn(r, RectF::new(bx, by, bw, 32.0), label, tint, false, Some(action));
                bx += bw + 8.0;
            }
        }
        y + h + 18.0
    }

    /// Shelf title. With `more` it is a button: its chevron moves on when hovered, and the same
    /// button stands on the right margin.
    fn draw_shelf_heading(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        y: f32,
        title: &str,
        more: Option<ShelfMore>,
    ) {
        let rect = RectF::new(page.x0, y, page.w, 28.0);
        let Some(ShelfMore { action, label }) = more else {
            r.draw_text(title, rect, 20.0, 700, Theme::text_primary(), TextAlign::Left, true, false);
            return;
        };
        let accent = Theme::accent();
        let label_w = r
            .measure_single_line_text_width(&i18n::translate_ui_text(&label), 12.4, 500)
            .ceil()
            + 4.0;
        let title_w = (r
            .measure_single_line_text_width(&i18n::translate_ui_text(title), 20.0, 700)
            .ceil()
            + 2.0)
            .min((page.w - label_w - 44.0).max(80.0));
        let link = RectF::new(page.x0, y - 2.0, title_w + 26.0, 32.0);
        let see_all = RectF::new(page.x0 + page.w - label_w, y - 1.0, label_w, 30.0);
        let (mx, my) = self.mouse_pos;
        let link_t = self.eval_hover_alpha(
            fnv1a_hover_key("shelf_link", title),
            page.hover && link.contains(mx, my),
        );
        let all_t = self.eval_hover_alpha(
            fnv1a_hover_key("shelf_all", title),
            page.hover && see_all.contains(mx, my),
        );
        r.draw_text(
            title,
            RectF::new(page.x0, y, title_w, 28.0),
            20.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let nudge = if self.settings.reduce_motion { 0.0 } else { 3.0 * link_t };
        r.draw_icon(
            SfIcon::ChevronRight,
            RectF::new(page.x0 + title_w + 3.0 + nudge, y + 7.0, 15.0, 15.0),
            Theme::text_secondary().lerp(Theme::text_primary(), link_t),
        );
        r.draw_text(
            &label,
            see_all,
            12.4,
            500,
            accent.lerp(Theme::text_primary(), all_t),
            TextAlign::Right,
            true,
            false,
        );
        push_hit(&mut self.hit_regions, page.area, link, action.clone());
        push_hit(&mut self.hit_regions, page.area, see_all, action);
    }

    fn begin_home_motion(&mut self, allow: bool) {
        if allow {
            self.visible_home_motion_urls.clear();
            self.visible_home_motion_targets.clear();
            self.prefetch_home_motion_targets.clear();
            self.rendered_home_motion_urls.clear();
            self.rendered_home_motion_cards.clear();
            self.drawn_home_motion_seqs.clear();
            self.visited_motion_fade_urls.clear();
        }
    }

    /// Covers nearest to the middle of the window play, up to the slot limit. The rest are
    /// fetched ahead.
    fn finish_home_motion(&mut self, allow: bool, mut scan: MotionScan) {
        if !allow {
            return;
        }
        let slot_cap = self.effective_home_motion_slot_cap();
        scan.visible.sort_by(|a, b| a.2.total_cmp(&b.2));
        for (url, px, dist) in scan.visible {
            if let Some(slot) = self.visible_home_motion_targets.iter_mut().find(|(u, _)| *u == url) {
                slot.1 = slot.1.max(px);
            } else if self.visible_home_motion_targets.len() < slot_cap {
                self.visible_home_motion_urls.push(url.clone());
                self.visible_home_motion_targets.push((url, px));
            } else {
                scan.ahead.push((url, px, dist));
            }
        }
        scan.ahead.sort_by(|a, b| a.2.total_cmp(&b.2));
        for (url, px, _) in scan.ahead {
            if self.visible_home_motion_urls.contains(&url) {
                continue;
            }
            if let Some(slot) = self.prefetch_home_motion_targets.iter_mut().find(|(u, _)| *u == url) {
                slot.1 = slot.1.max(px);
            } else if self.prefetch_home_motion_targets.len() < 32 {
                self.prefetch_home_motion_targets.push((url, px));
            } else {
                break;
            }
        }
        let visited = &self.visited_motion_fade_urls;
        self.motion_fade_alphas.retain(|k, _| visited.contains(k));
    }

    /// Notes the animated cover of a card: playing when most of it is in view, else fetched ahead.
    fn scan_card_motion(
        &mut self,
        page: &ShelfPage,
        scan: &mut MotionScan,
        url: Option<&str>,
        cover: RectF,
        columns_away: usize,
    ) {
        let Some(url) = url.filter(|_| page.motion) else {
            return;
        };
        let px = (cover.w.max(cover.h) * page.dpi_scale).round().clamp(128.0, 1024.0) as u32;
        let dist = (cover.center_y() - page.win_h * 0.5).abs();
        let seen = intersect_rect(cover, page.area).is_some_and(|v| v.w >= cover.w * 0.5);
        if seen && cover.bottom() > 0.0 && cover.y < page.win_h {
            scan.visible.push((url.to_string(), px, dist));
            if !self.rendered_home_motion_urls.iter().any(|x| x == url) {
                self.rendered_home_motion_urls.push(url.to_string());
            }
            if let Some(shown) = intersect_rect(cover, page.area) {
                self.rendered_home_motion_cards.push((url.to_string(), shown));
            }
        } else if columns_away <= 6
            && cover.bottom() >= -0.75 * page.win_h
            && cover.y <= 2.5 * page.win_h
        {
            scan.ahead
                .push((url.to_string(), px, dist + columns_away as f32 * 140.0));
        }
    }

    /// Cover of a card: the picture, its animated version once that plays, or a placeholder.
    fn draw_shelf_cover(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        radius: f32,
        hero: bool,
        motion: Option<&str>,
    ) {
        let slot = self.track_cover_return_card_slot(card.id, rect, radius);
        if slot {
            r.fill_rounded_rect(rect, radius, Theme::bg_elevated().with_alpha(0.28));
            return;
        }
        let frame = motion
            .filter(|_| page.motion && !card.artist)
            .and_then(|u| self.motion_art.latest_frame_for_url(u).map(|f| (u, f)));
        let fade = match &frame {
            Some((u, f)) => {
                self.drawn_home_motion_seqs.insert(u.to_string(), f.frame_seq);
                self.advance_motion_crossfade(u)
            }
            None => 0.0,
        };
        let still = |r: &mut D2DRenderer| {
            !card.art.is_empty()
                && (r.draw_rounded_artwork(card.art, hero, rect, radius, 1.0)
                    || (hero && r.draw_rounded_artwork(card.art, false, rect, radius, 1.0)))
        };
        let mut drew = fade < 0.995 && still(r);
        if let Some((_, f)) = &frame {
            if fade > 0.005 {
                if r.draw_motion_artwork(f, rect, radius, fade) {
                    drew = true;
                } else if !drew {
                    drew = still(r);
                }
            }
        }
        if !drew {
            r.fill_rounded_rect(rect, radius, Theme::bg_elevated());
            let icon = if card.artist {
                SfIcon::Mic
            } else if card.station {
                SfIcon::Radio
            } else if card.track.is_some() || card.is_direct() {
                SfIcon::MusicNote
            } else {
                SfIcon::Albums
            };
            let s = rect.w.min(rect.h) * 0.32;
            r.draw_icon(
                icon,
                RectF::new(rect.center_x() - s * 0.5, rect.center_y() - s * 0.5, s, s),
                Theme::text_muted(),
            );
        }
    }

    /// `Some(playing)` when the card stands for what the player has loaded.
    fn shelf_card_current(&self, card: &ShelfCard) -> Option<bool> {
        if let Some(tr) = card.track {
            return self.current_track_state(tr);
        }
        let now = &self.smtc;
        if now.title.is_empty() || card.title.is_empty() {
            return None;
        }
        let same_artist = card.subtitle.is_empty()
            || now.artist.is_empty()
            || card.subtitle.contains(now.artist.as_str())
            || now.artist.contains(card.subtitle);
        let same = if card.kind.contains("album") {
            now.album == card.title && same_artist
        } else if is_direct_song_kind(card.kind) {
            match now.adam_id.as_deref().filter(|a| comparable_ids(a, card.id)) {
                Some(playing) => playing == card.id,
                None => now.title == card.title && same_artist,
            }
        } else {
            false
        };
        same.then(|| now.status == "Playing")
    }

    /// `Some(playing)` when `tr` is the song in the player.
    pub(in crate::app_ui) fn current_track_state(&self, tr: &AgentTrackInput) -> Option<bool> {
        let now = &self.smtc;
        let same = match now.adam_id.as_deref().filter(|a| !a.is_empty()) {
            Some(a) if a == tr.id || a == tr.effective_adam_id_str() => true,
            // Another version of the song, which a click has to play.
            Some(a) if comparable_ids(a, tr.effective_adam_id_str()) => false,
            _ => {
                !now.title.is_empty()
                    && now.title == tr.name
                    && (now.artist.is_empty() || tr.artist_name.is_empty() || now.artist == tr.artist_name)
            }
        };
        same.then(|| now.status == "Playing")
    }

    /// Moving spectrum bars. Remembers where they are for the frames that repaint nothing else.
    fn draw_playing_bars(&mut self, r: &mut D2DRenderer, rect: RectF, color: Color) {
        let levels = self.eq_bars_smooth;
        r.draw_live_equalizer_bars(rect, color, &levels, true);
        self.last_visible_playing_row_rect = Some(rect);
        self.shelves.bars.push(rect.inset(-2.0, -2.0));
    }

    /// Play button of a card. The current item shows its spectrum there until it is hovered, then
    /// pause or resume.
    fn draw_card_play_button(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        current: Option<bool>,
        hov_t: f32,
    ) {
        let rest = 1.0 - hov_t;
        if current == Some(true) && rest > 0.01 {
            r.fill_rounded_rect(rect, rect.h * 0.5, Color::rgba(0, 0, 0, 0.5 * rest));
            self.draw_playing_bars(r, rect.inset(8.0, 8.0), ON_COVER.with_alpha(rest));
        }
        let icon = if current == Some(true) { SfIcon::Pause } else { SfIcon::Play };
        self.draw_card_hover_action_circle(r, rect, icon, rect.w * 0.26, hov_t);
    }

    /// Clicks on a card: the whole card, then its play and menu buttons on top.
    #[allow(clippy::too_many_arguments)]
    fn push_card_hits(
        &mut self,
        page: &ShelfPage,
        card: &ShelfCard,
        whole: RectF,
        open: UiAction,
        play: Option<RectF>,
        menu: Option<RectF>,
        current: Option<bool>,
        hov_t: f32,
    ) {
        if card.id.is_empty() {
            return;
        }
        let hits = &mut self.hit_regions;
        // The song that is loaded pauses and resumes instead of starting over.
        let song_loaded = current.is_some() && matches!(open, UiAction::PlaySingleTrack(_) | UiAction::PlayContainer { .. });
        push_hit(hits, page.area, whole, open);
        if song_loaded {
            push_hit(hits, page.area, whole, UiAction::TogglePlayPause);
        }
        if let Some(rect) = play {
            if current.is_some() {
                push_hit(hits, page.area, rect, UiAction::TogglePlayPause);
            } else if !card.is_direct() {
                push_hit(hits, page.area, rect, card.play_action());
            }
        }
        if let Some(rect) = menu.filter(|_| hov_t > 0.08) {
            if let Some(action) = card.menu_action(rect) {
                push_hit(hits, page.area, rect, action);
            }
        }
    }

    /// Square cover with two lines below it. Artists are round and centred.
    fn draw_square_card(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        hov: CardHover,
    ) {
        let cover = RectF::new(rect.x, rect.y, rect.w, rect.w);
        let art = pressed_rect(cover, hov.press);
        let radius = if card.artist { art.w * 0.5 } else { COVER_RADIUS };
        self.draw_shelf_cover(r, page, card, art, radius, false, card.motion);
        if hov.t > 0.005 {
            r.fill_rounded_rect(art, radius, Color::rgba(0, 0, 0, 0.18 * hov.t + 0.10 * hov.press));
        }
        r.stroke_rounded_rect_inset(art, radius, Theme::ink(0.08 + 0.08 * hov.t), 1.0);
        if card.badge == "LIVE" {
            let badge = RectF::new(cover.x + 8.0, cover.y + 8.0, 44.0, 19.0);
            r.fill_rounded_rect(badge, 9.5, Theme::accent());
            r.draw_text(
                "LIVE",
                badge,
                10.5,
                700,
                Theme::on_accent(Theme::accent()),
                TextAlign::Center,
                true,
                false,
            );
        }
        let (play, menu) = (
            RectF::new(cover.x + 8.0, cover.bottom() - 40.0, 32.0, 32.0),
            RectF::new(cover.right() - 40.0, cover.bottom() - 40.0, 32.0, 32.0),
        );
        let current = self.shelf_card_current(card);
        let menu = (!card.artist && card.has_menu()).then_some(menu);
        if !card.artist {
            self.draw_card_play_button(r, play, current, hov.t);
            if let Some(menu) = menu {
                self.maybe_record_live_playlist_ctx_anchor(card.id, menu);
                self.draw_card_hover_action_circle(r, menu, SfIcon::MoreDots, 8.0, hov.t);
            }
        }
        let align = if card.artist { TextAlign::Center } else { TextAlign::Left };
        self.draw_card_text(
            r,
            card,
            RectF::new(cover.x, cover.bottom() + 8.0, cover.w, 19.0),
            13.5,
            500,
            Theme::text_primary(),
            align,
        );
        r.draw_text(
            card.subtitle,
            RectF::new(cover.x, cover.bottom() + 27.0, cover.w, 17.0),
            12.0,
            400,
            Theme::text_secondary(),
            align,
            true,
            false,
        );
        let open = card.open_action(cover, radius, card.motion.filter(|_| !card.artist));
        self.push_card_hits(
            page,
            card,
            rect,
            open,
            (!card.artist).then_some(play),
            menu,
            current,
            hov.t,
        );
    }

    /// Song names are never translated, other card titles may be ours.
    #[allow(clippy::too_many_arguments)]
    fn draw_card_text(
        &self,
        r: &mut D2DRenderer,
        card: &ShelfCard,
        rect: RectF,
        size: f32,
        weight: u16,
        color: Color,
        align: TextAlign,
    ) {
        if card.track.is_some() || is_direct_song_kind(card.kind) {
            r.draw_text_raw(card.title, rect, size, weight, color, align, true, false);
        } else {
            r.draw_text(card.title, rect, size, weight, color, align, true, false);
        }
    }

    /// Cover that carries its own text: tall "top picks" and wide feature cards.
    fn draw_poster_card(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        tall: bool,
        hov: CardHover,
    ) {
        let radius = if tall { 16.0 } else { 14.0 };
        let motion = if tall { card.motion_tall.or(card.motion) } else { card.motion };
        let art = pressed_rect(rect, hov.press);
        self.draw_shelf_cover(r, page, card, art, radius, true, motion);
        // Dark enough for the text on any cover.
        let scrim_top = art.y + art.h * if tall { 0.48 } else { 0.44 };
        r.fill_linear_gradient_rect(
            RectF::new(art.x, scrim_top, art.w, art.bottom() - scrim_top),
            radius,
            art.x,
            scrim_top,
            art.x,
            art.bottom(),
            Color::rgba(8, 8, 12, 0.0),
            Color::rgba(6, 6, 10, 0.86),
        );
        if hov.t > 0.005 {
            r.fill_rounded_rect(art, radius, Color::rgba(0, 0, 0, 0.10 * hov.t + 0.10 * hov.press));
        }
        let play = if tall {
            RectF::new(rect.right() - 48.0, rect.y + 14.0, 34.0, 34.0)
        } else {
            RectF::new(rect.right() - 48.0, rect.bottom() - 48.0, 34.0, 34.0)
        };
        let text_w = (rect.w - if tall { 32.0 } else { 72.0 }).max(60.0);
        let x = rect.x + 16.0;
        let mut ty = rect.bottom() - 26.0;
        if !card.subtitle.is_empty() {
            r.draw_text(
                card.subtitle,
                RectF::new(x, ty, text_w, 18.0),
                12.6,
                400,
                ON_COVER.with_alpha(0.80),
                TextAlign::Left,
                true,
                false,
            );
            ty -= 24.0;
        }
        self.draw_card_text(
            r,
            card,
            RectF::new(x, ty, text_w, 24.0),
            16.6,
            700,
            ON_COVER,
            TextAlign::Left,
        );
        if !card.badge.is_empty() {
            r.draw_text(
                &i18n::ui_label(card.badge),
                RectF::new(x, ty - 18.0, rect.w - 32.0, 16.0),
                11.0,
                600,
                ON_COVER.with_alpha(0.78),
                TextAlign::Left,
                true,
                false,
            );
        }
        r.stroke_rounded_rect_inset(art, radius, Theme::ink(0.10 + 0.10 * hov.t), 1.0);
        let current = self.shelf_card_current(card);
        self.draw_card_play_button(r, play, current, hov.t);
        let open = if card.track.is_some() {
            card.play_action()
        } else {
            card.open_action(rect, radius, card.motion.or(card.motion_tall))
        };
        self.push_card_hits(page, card, rect, open, Some(play), None, current, hov.t);
    }

    /// "New" page feature: three lines of text above a wide cover.
    fn draw_feature_card(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        hov: CardHover,
    ) {
        let cover = RectF::new(rect.x, rect.y + FEATURE_TEXT_H, rect.w, rect.h - FEATURE_TEXT_H);
        let eyebrow = if !card.badge.is_empty() {
            card.badge
        } else if card.kind.contains("playlist") {
            "更新歌单"
        } else {
            "新发行"
        };
        r.draw_text(
            &i18n::ui_label(eyebrow),
            RectF::new(rect.x, rect.y, rect.w, 15.0),
            11.0,
            600,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        self.draw_card_text(
            r,
            card,
            RectF::new(rect.x, rect.y + 15.0, rect.w, 23.0),
            17.0,
            600,
            Theme::text_primary(),
            TextAlign::Left,
        );
        r.draw_text(
            card.subtitle,
            RectF::new(rect.x, rect.y + 37.0, rect.w, 19.0),
            14.0,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let art = pressed_rect(cover, hov.press);
        self.draw_shelf_cover(r, page, card, art, COVER_RADIUS, true, None);
        if hov.t > 0.005 {
            r.fill_rounded_rect(
                art,
                COVER_RADIUS,
                Color::rgba(0, 0, 0, 0.16 * hov.t + 0.10 * hov.press),
            );
        }
        r.stroke_rounded_rect_inset(art, COVER_RADIUS, Theme::ink(0.09 + 0.08 * hov.t), 1.0);
        let play = RectF::new(cover.x + 12.0, cover.bottom() - 46.0, 34.0, 34.0);
        let menu = card
            .has_menu()
            .then(|| RectF::new(cover.right() - 46.0, cover.bottom() - 46.0, 34.0, 34.0));
        let current = self.shelf_card_current(card);
        self.draw_card_play_button(r, play, current, hov.t);
        if let Some(menu) = menu {
            self.maybe_record_live_playlist_ctx_anchor(card.id, menu);
            self.draw_card_hover_action_circle(r, menu, SfIcon::MoreDots, 9.0, hov.t);
        }
        let open = if card.track.is_some() {
            card.play_action()
        } else {
            card.open_action(cover, COVER_RADIUS, card.motion)
        };
        self.push_card_hits(page, card, rect, open, Some(play), menu, current, hov.t);
    }

    /// Small wide tile: daily mix, personal radio, watch later.
    fn draw_quick_card(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        hov: CardHover,
    ) {
        let accent = Theme::accent();
        let tile = pressed_rect(rect, hov.press);
        r.fill_rounded_rect(
            tile,
            12.0,
            Theme::control_fill().lerp(Theme::control_fill_hover(), hov.t),
        );
        r.stroke_rounded_rect_inset(tile, 12.0, Theme::ink(0.08 + 0.10 * hov.t), 1.0);
        let art = RectF::new(rect.x + 9.0, rect.y + 9.0, 48.0, 48.0);
        if card.art.is_empty() {
            r.fill_rounded_rect(art, 8.0, accent.with_alpha(0.22));
            r.draw_icon(SfIcon::Sparkles, art.inset(12.0, 12.0), accent);
        } else {
            self.draw_shelf_cover(r, page, card, art, 8.0, false, None);
        }
        let tx = art.right() + 12.0;
        let tw = (rect.right() - tx - 12.0).max(50.0);
        let one_line = card.subtitle.is_empty();
        self.draw_card_text(
            r,
            card,
            RectF::new(tx, if one_line { rect.y } else { rect.y + 13.0 }, tw, if one_line { rect.h } else { 20.0 }),
            14.0,
            600,
            Theme::text_primary(),
            TextAlign::Left,
        );
        r.draw_text(
            card.subtitle,
            RectF::new(tx, rect.y + 35.0, tw, 17.0),
            12.0,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let open = if card.track.is_some() {
            card.play_action()
        } else {
            card.open_action(art, 8.0, card.motion)
        };
        self.push_card_hits(page, card, rect, open, None, None, None, hov.t);
    }

    /// Row of a song grid. `play` starts the song within its shelf, `line` separates it from the
    /// next row.
    #[allow(clippy::too_many_arguments)]
    fn draw_track_card(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        card: &ShelfCard,
        rect: RectF,
        play: UiAction,
        line: bool,
        hov: CardHover,
    ) {
        if hov.t > 0.008 {
            r.fill_rounded_rect(
                rect,
                9.0,
                Theme::row_hover().with_alpha(Theme::row_hover().a * (hov.t + 0.6 * hov.press)),
            );
        }
        let (title, subtitle) = match card.track {
            Some(tr) => (tr.name.as_str(), tr.artist_name.as_str()),
            None => (card.title, card.subtitle),
        };
        let art = RectF::new(rect.x + 6.0, rect.y + 5.0, 48.0, 48.0);
        let current = self.shelf_card_current(card);
        self.draw_row_cover(r, card.art, art, current, hov.t);
        let tx = art.right() + 12.0;
        // The menu button keeps its place, so names do not reflow under the pointer.
        let tw = (rect.right() - tx - 40.0).max(40.0);
        let accent = Theme::accent();
        r.draw_text_raw(
            title,
            RectF::new(tx, rect.y + 9.0, tw, 20.0),
            13.8,
            500,
            if current.is_some() { accent } else { Theme::text_primary() },
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text_raw(
            subtitle,
            RectF::new(tx, rect.y + 31.0, tw, 17.0),
            12.0,
            400,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        if line {
            let ly = rect.bottom() + 1.5;
            r.draw_line(tx, ly, rect.right() - 8.0, ly, Theme::separator(), 1.0);
        }
        if card.id.is_empty() {
            return;
        }
        push_hit(&mut self.hit_regions, page.area, rect, play);
        if current.is_some() {
            push_hit(&mut self.hit_regions, page.area, rect, UiAction::TogglePlayPause);
        }
        self.draw_row_menu_button(r, page.area, rect, hov.t, accent, || {
            card.as_track().map(|tr| (card.id, tr))
        });
    }

    /// "•••" at the right end of a song row while the pointer is on it.
    fn draw_row_menu_button<'t>(
        &mut self,
        r: &mut D2DRenderer,
        clip: RectF,
        row: RectF,
        hov_t: f32,
        accent: Color,
        song: impl FnOnce() -> Option<(&'t str, AgentTrackInput)>,
    ) {
        if hov_t <= 0.005 {
            return;
        }
        let Some((id, track)) = song() else {
            return;
        };
        let rect = RectF::new(row.right() - 36.0, row.center_y() - 16.0, 32.0, 32.0);
        let over = hov_t > 0.05 && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
        let t = self.eval_hover_alpha(fnv1a_hover_key("row_dots", id), over);
        r.fill_rounded_rect(rect, 16.0, Theme::ink(0.10 * t));
        r.draw_icon(
            SfIcon::MoreDots,
            rect.inset(8.0, 8.0),
            Theme::text_secondary().lerp(accent, t).with_alpha(hov_t),
        );
        if hov_t > 0.08 {
            let action = UiAction::OpenTrackContextMenu { track, anchor: rect };
            push_hit(&mut self.hit_regions, clip, rect, action);
        }
    }

    /// Small cover of a song row with its play, pause or spectrum overlay.
    fn draw_row_cover(
        &mut self,
        r: &mut D2DRenderer,
        url: &str,
        rect: RectF,
        current: Option<bool>,
        hov_t: f32,
    ) {
        if url.is_empty() || !r.draw_rounded_artwork(url, false, rect, 6.0, 1.0) {
            r.fill_rounded_rect(rect, 6.0, Theme::bg_elevated());
            r.draw_icon(
                SfIcon::MusicNote,
                rect.inset(rect.w * 0.29, rect.h * 0.29),
                Theme::text_muted(),
            );
        }
        r.stroke_rounded_rect_inset(rect, 6.0, Theme::ink(0.08), 1.0);
        let shade = if current.is_some() { 1.0 } else { hov_t };
        if shade <= 0.005 {
            return;
        }
        r.fill_rounded_rect(rect, 6.0, Color::rgba(0, 0, 0, 0.44 * shade));
        let glyph = rect.inset(rect.w * 0.27, rect.h * 0.27);
        if current == Some(true) {
            if hov_t < 0.99 {
                self.draw_playing_bars(r, rect.inset(11.0, 11.0), ON_COVER.with_alpha(1.0 - hov_t));
            }
            r.draw_icon(SfIcon::Pause, glyph, ON_COVER.with_alpha(hov_t));
        } else {
            r.draw_icon(SfIcon::Play, glyph, ON_COVER.with_alpha(shade));
        }
    }

    /// Draws the cards of a shelf and returns the space they take. Only the cards in view are
    /// painted. Covers of the next page are fetched once the pointer is on the shelf.
    fn draw_shelf_cards(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        scan: &mut MotionScan,
        y: f32,
        shelf: &ShelfRow,
        grid: &ShelfGrid,
    ) -> f32 {
        let height = grid.height();
        let band = RectF::new(page.area.x, y, page.area.w, height);
        let key = self.shelves.key(shelf.id, shelf.index);
        let offset = self.shelves.place(key, band, grid);
        if band.bottom() < -0.75 * page.win_h || band.y > 2.5 * page.win_h {
            return height;
        }
        let covers_near = band.bottom() >= -420.0 && band.y <= page.win_h + 720.0;
        if !covers_near && !page.motion {
            return height;
        }
        let (mx, my) = self.mouse_pos;
        let in_band = page.hover && band.contains(mx, my);

        let middle = y + match shelf.layout {
            HomeSectionLayout::NewFeatureHero => FEATURE_TEXT_H + (grid.card_h - FEATURE_TEXT_H) * 0.5,
            HomeSectionLayout::SquareShelf
            | HomeSectionLayout::RadioStationRow
            | HomeSectionLayout::CircularArtists
                if grid.rows == 1 =>
            {
                grid.card_w * 0.5
            }
            _ => height * 0.5,
        };
        let (back, forward) = self.shelves.can_page(key);
        let arrow = |x: f32| RectF::new(x - 17.0, middle - 17.0, 34.0, 34.0);
        let arrows = [
            (arrow(page.x0), back, false, SfIcon::ChevronLeft),
            (arrow(page.x0 + page.w), forward, true, SfIcon::ChevronRight),
        ];
        let on_arrow = in_band && arrows.iter().any(|(rect, on, ..)| *on && rect.contains(mx, my));
        // Cards gliding past the pointer do not light up one after the other.
        let hover_cards = in_band && !on_arrow && self.shelves.speed(key) < 90.0;

        let look_ahead = grid.pitch() * if in_band || offset > 0.0 { grid.cols as f32 } else { 1.0 };
        // Square covers stay in the thumbnail cache: the few hero slots belong to the large cards
        // and the player.
        let hero = matches!(
            shelf.layout,
            HomeSectionLayout::HomeTopPicks
                | HomeSectionLayout::NewFeatureHero
                | HomeSectionLayout::HeroFlowcase
        );
        let mut song_index = 0usize;
        for i in 0..shelf.items.len() {
            let card = shelf.items.get(i);
            let song = card.track.is_some() || is_direct_song_kind(card.kind);
            let song_at = song_index;
            song_index += usize::from(song);
            let at = grid.rect(i);
            let rect = RectF::new(page.x0 + at.x - offset, y + at.y, at.w, at.h);
            let in_x = rect.right() > page.area.x && rect.x < page.area.right();
            let in_view = in_x && rect.bottom() > 0.0 && rect.y < page.win_h;
            if in_view && !card.art.is_empty() {
                self.request_artwork_with_priority(r, card.art, hero, true);
            }
            let motion = match shelf.layout {
                HomeSectionLayout::HomeTopPicks => card.motion_tall.or(card.motion),
                HomeSectionLayout::HeroFlowcase
                | HomeSectionLayout::SquareShelf
                | HomeSectionLayout::RadioStationRow => card.motion.filter(|_| !card.artist),
                _ => None,
            };
            if motion.is_some() {
                let cover = if matches!(
                    shelf.layout,
                    HomeSectionLayout::HomeTopPicks | HomeSectionLayout::HeroFlowcase
                ) {
                    rect
                } else {
                    RectF::new(rect.x, rect.y, rect.w, rect.w)
                };
                let away = ((rect.x - page.x0 - page.w) / grid.pitch()).ceil().max(0.0) as usize;
                self.scan_card_motion(page, scan, motion, cover, away);
            }
            if !in_view {
                continue;
            }
            let id = fnv1a_hover_key("shelf_card", card.id) ^ key.rotate_left(7) ^ ((i as u64) << 32);
            let over = hover_cards && rect.contains(mx, my);
            let hov = self.card_hover(id, over);
            match shelf.layout {
                HomeSectionLayout::HomeTopPicks => self.draw_poster_card(r, page, &card, rect, true, hov),
                HomeSectionLayout::HeroFlowcase => self.draw_poster_card(r, page, &card, rect, false, hov),
                HomeSectionLayout::NewFeatureHero => self.draw_feature_card(r, page, &card, rect, hov),
                HomeSectionLayout::QuickActionGrid => self.draw_quick_card(r, page, &card, rect, hov),
                HomeSectionLayout::TrackGrid | HomeSectionLayout::RankedTracks => {
                    let play = match shelf.section {
                        Some((from_browse, section_index)) if song => UiAction::PlayShelfTrack {
                            from_browse,
                            section_index,
                            track_index: song_at,
                        },
                        _ => card.play_action(),
                    };
                    let line = grid.cell(i).1 + 1 < grid.rows && i + 1 < shelf.items.len();
                    self.draw_track_card(r, page, &card, rect, play, line, hov);
                }
                HomeSectionLayout::CircularArtists => {
                    let card = ShelfCard { artist: true, ..card };
                    self.draw_square_card(r, page, &card, rect, hov);
                }
                HomeSectionLayout::SquareShelf | HomeSectionLayout::RadioStationRow => {
                    self.draw_square_card(r, page, &card, rect, hov)
                }
            }
        }
        // Covers out of view are requested after all those in view.
        if covers_near {
            for i in 0..shelf.items.len() {
                let card = shelf.items.get(i);
                let at = grid.rect(i);
                let (left, top) = (page.x0 + at.x - offset, y + at.y);
                let (right, bottom) = (left + at.w, top + at.h);
                let in_view = right > page.area.x
                    && left < page.area.right()
                    && bottom > 0.0
                    && top < page.win_h;
                let near = right > page.area.x - grid.pitch() && left < page.area.right() + look_ahead;
                if near && !in_view && !card.art.is_empty() {
                    self.request_artwork_with_priority(r, card.art, hero && !page.discover, false);
                }
            }
        }
        if grid.scrolls() && band.bottom() > 0.0 && band.y < page.win_h {
            for (rect, on, forward, icon) in arrows {
                let t = self.eval_hover_alpha(key ^ 0x4152_524f_57 ^ u64::from(forward), in_band && on);
                self.draw_card_hover_action_circle(r, rect, icon, 10.0, t);
                if in_band && on {
                    push_hit(
                        &mut self.hit_regions,
                        page.area,
                        rect,
                        UiAction::PageShelf { key, forward },
                    );
                }
            }
        }
        height
    }

    /// Clips a shelf that is opening or closing to its height of the moment. Pop the clip after
    /// `Some`.
    fn begin_shelf_fold(
        &self,
        r: &D2DRenderer,
        page: &ShelfPage,
        id: &str,
        y: f32,
        closed_h: f32,
        open_h: f32,
    ) -> Option<f32> {
        let h = closed_h + (open_h - closed_h) * self.shelves.open_part(id)?;
        r.push_clip(RectF::new(page.area.x, y - 4.0, page.area.w, h + 8.0));
        Some(h)
    }

    /// How many rows a shelf shows before it scrolls sideways.
    pub(in crate::app_ui) fn shelf_rows(layout: HomeSectionLayout, shelves_on_page: usize) -> usize {
        match layout {
            HomeSectionLayout::TrackGrid => 4,
            // One row; cards past the visible columns stay collapsed to the right and page via arrows.
            HomeSectionLayout::QuickActionGrid => 1,
            // A page with little on it can afford taller shelves.
            HomeSectionLayout::SquareShelf | HomeSectionLayout::RadioStationRow
                if shelves_on_page < 4 =>
            {
                2
            }
            _ => 1,
        }
    }

    /// Button of a shelf heading: opens `more`, or shows all cards when some are out of view.
    fn shelf_more(&self, id: &str, total: usize, hidden: bool, more: &ShelfMoreTarget) -> Option<ShelfMore> {
        let expanded = self.expanded_shelf_ids.contains(id);
        match more {
            ShelfMoreTarget::None | ShelfMoreTarget::ExpandInline => {
                let closing = self.shelves.open_part(id).is_some();
                (hidden || expanded || closing).then(|| ShelfMore {
                    action: UiAction::ToggleHomeShelfExpand(id.to_string()),
                    label: if expanded {
                        "收起 ▴".to_string()
                    } else {
                        format!("查看全部 ({total}) ›")
                    },
                })
            }
            other => Some(ShelfMore {
                action: UiAction::OpenShelfMore(other.clone()),
                label: "查看全部 ›".to_string(),
            }),
        }
    }

    fn shelf_page(&self, r: &D2DRenderer, x0: f32, w: f32, allow_motion: bool, discover: bool) -> ShelfPage {
        ShelfPage {
            x0,
            w,
            area: self.shelves.area,
            win_h: r.logical_height(),
            dpi_scale: r.dpi_scale.max(1.0),
            hover: self.mouse_pos.1 >= TOP_BAR_GUARD_H,
            motion: allow_motion && self.effective_home_motion_enabled(),
            discover,
        }
    }

    pub(in crate::app_ui) fn draw_home_sections_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        heading: &str,
        sections: &[HomeSection],
        allow_motion: bool,
        from_browse: bool,
    ) -> f32 {
        self.draw_home_sections_page_filtered(
            r,
            x0,
            y,
            w,
            heading,
            sections,
            allow_motion,
            from_browse,
            |_| true,
        )
    }

    /// Renders matching sections while preserving each section's original index in `sections`
    /// so `UiAction::PlayShelfTrack { section_index, .. }` always resolves to the right shelf.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_home_sections_page_filtered(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        heading: &str,
        sections: &[HomeSection],
        allow_motion: bool,
        from_browse: bool,
        include: impl Fn(&HomeSection) -> bool,
    ) -> f32 {
        self.begin_home_motion(allow_motion);
        let mut scan = MotionScan::default();
        let mut y = if heading.is_empty() {
            y
        } else {
            Self::draw_shelf_page_heading(r, x0, y, w, heading)
        };
        let revealing = !heading.is_empty() && self.begin_page_reveal(r, y);
        y = if heading.is_empty() {
            y
        } else {
            self.draw_spotify_guest_banner(r, x0, y, w)
        };
        let page = self.shelf_page(r, x0, w, allow_motion, false);
        let subtitles = !self.settings.playback_backend.is_apple_music();

        for (index, sec) in sections.iter().enumerate() {
            if !include(sec) || (sec.items.is_empty() && sec.tracks.is_empty()) {
                continue;
            }
            let id = if sec.id.is_empty() { sec.title.as_str() } else { sec.id.as_str() };
            // While it closes, the shelf still shows all its rows.
            let expanded = self.expanded_shelf_ids.contains(id)
                || (!self.is_bili_video_mode() && self.shelves.open_part(id).is_some());
            let songs = matches!(
                sec.layout,
                HomeSectionLayout::TrackGrid | HomeSectionLayout::RankedTracks
            );
            let items = if songs && !sec.tracks.is_empty() {
                ShelfItems::Tracks(&sec.tracks)
            } else {
                ShelfItems::Cards(&sec.items)
            };
            let total = items.len();
            let rows = Self::shelf_rows(sec.layout, sections.len());
            let grid = ShelfGrid::new(sec.layout, w, total, rows, expanded);
            let hidden = if self.is_bili_video_mode() {
                total.max(sec.tracks.len()) > 12
            } else if sec.layout == HomeSectionLayout::RankedTracks {
                total > RANKED_PREVIEW
            } else {
                grid.scrolls()
            };
            if !sec.title.is_empty() {
                if page.shows(y, 28.0) {
                    let more = self.shelf_more(id, total, hidden, &sec.more);
                    self.draw_shelf_heading(r, &page, y, &sec.title, more);
                }
                y += 28.0;
                if subtitles && !sec.subtitle.is_empty() {
                    if page.shows(y, 18.0) {
                        r.draw_text(
                            &sec.subtitle,
                            RectF::new(x0, y, w, 18.0),
                            12.2,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    y += 26.0;
                } else {
                    y += 8.0;
                }
            }

            if self.is_bili_video_mode() {
                let limit = |n: usize| if expanded { n } else { n.min(12) };
                if !sec.tracks.is_empty() {
                    let tracks = &sec.tracks[..limit(sec.tracks.len())];
                    y = self.draw_bili_video_track_grid(r, x0, y, w, tracks, "bsec") + 12.0;
                } else {
                    let shown = &sec.items[..limit(sec.items.len())];
                    let songs = shown.iter().all(|it| it.track_input.is_some());
                    let grid_h = page_bili_home::bili_video_grid_height(
                        w,
                        shown.len(),
                        if songs { 68.0 } else { 54.0 },
                    );
                    y = if y + grid_h < -80.0 || y > page.win_h + 120.0 {
                        y + grid_h
                    } else if songs {
                        let tracks: Vec<AgentTrackInput> =
                            shown.iter().filter_map(|it| it.track_input.clone()).collect();
                        self.draw_bili_video_track_grid(r, x0, y, w, &tracks, "bsec")
                    } else {
                        let cards: Vec<MediaCardItem> =
                            shown.iter().cloned().map(platform_card_to_media_card).collect();
                        self.draw_bili_media_card_grid_16x9(r, x0, y, w, &cards)
                    } + 12.0;
                }
                continue;
            }
            let ranked = sec.layout == HomeSectionLayout::RankedTracks;
            let closed_h = if ranked {
                total.min(RANKED_PREVIEW) as f32 * grid.card_h
            } else {
                ShelfGrid::new(sec.layout, w, total, rows, false).height()
            };
            let clip_h = self.begin_shelf_fold(r, &page, id, y, closed_h, grid.height());
            let height = if ranked {
                self.draw_ranked_tracks(r, &page, y, sec, index, from_browse, expanded)
            } else {
                let row = ShelfRow {
                    id,
                    index,
                    layout: sec.layout,
                    items,
                    section: Some((from_browse, index)),
                };
                self.draw_shelf_cards(r, &page, &mut scan, y, &row, &grid)
            };
            if clip_h.is_some() {
                r.pop_clip();
            }
            y += clip_h.unwrap_or(height) + SHELF_GAP;
        }
        if revealing {
            r.pop_layer();
        }
        self.finish_home_motion(allow_motion, scan);
        y
    }

    /// Numbered chart: rank, cover, song, and its play count or length.
    #[allow(clippy::too_many_arguments)]
    fn draw_ranked_tracks(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        y: f32,
        sec: &HomeSection,
        section_index: usize,
        from_browse: bool,
        expanded: bool,
    ) -> f32 {
        const ROW_H: f32 = 54.0;
        let accent = Theme::accent();
        let (x0, w) = (page.x0, page.w);
        let from_tracks = !sec.tracks.is_empty();
        let count = if from_tracks {
            sec.tracks.len()
        } else {
            let song = |c: &&PlatformCard| c.track_input.is_some() || is_direct_song_kind(&c.kind);
            sec.items.iter().filter(song).count()
        };
        let shown = if expanded { count } else { count.min(RANKED_PREVIEW) };
        let height = shown as f32 * ROW_H;
        if y + height < -280.0 || y > page.win_h + 420.0 {
            return height;
        }
        let songs: Vec<(ShelfCard, &str)> = if from_tracks {
            let all = ShelfItems::Tracks(&sec.tracks);
            (0..all.len())
                .map(|i| {
                    let badge = sec.items.get(i).and_then(|c| c.badge.as_deref()).unwrap_or("");
                    (all.get(i), badge)
                })
                .collect()
        } else {
            let all = ShelfItems::Cards(&sec.items);
            (0..all.len())
                .map(|i| all.get(i))
                .filter(|c| c.track.is_some() || is_direct_song_kind(c.kind))
                .map(|c| (c, c.badge))
                .collect()
        };
        for (i, (card, badge)) in songs.iter().take(shown).enumerate() {
            let ry = y + i as f32 * ROW_H;
            let in_view = ry + ROW_H >= 0.0 && ry <= page.win_h;
            if ry + ROW_H >= -280.0 && ry <= page.win_h + 420.0 && !card.art.is_empty() {
                self.request_artwork_with_priority(r, card.art, false, in_view);
            }
            if !in_view {
                continue;
            }
            let row = RectF::new(x0, ry, w, ROW_H);
            let over = page.hover && row.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("hs_rk", card.id) ^ ((section_index as u64) << 16) ^ ((i as u64) << 32),
                over,
            );
            if hov_t > 0.008 {
                r.fill_rounded_rect(
                    row,
                    9.0,
                    Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t),
                );
            }
            let current = self.shelf_card_current(card);
            r.draw_text(
                &(i + 1).to_string(),
                RectF::new(x0 + 4.0, ry, 28.0, ROW_H),
                14.0,
                if i < 3 { 700 } else { 500 },
                if i < 3 { accent } else { Theme::text_muted() },
                TextAlign::Center,
                true,
                false,
            );
            let art = RectF::new(x0 + 38.0, ry + 6.0, 42.0, 42.0);
            self.draw_row_cover(r, card.art, art, current, hov_t);
            let right_w = if badge.is_empty() { 48.0 } else { 120.0 };
            let right = RectF::new(row.right() - 36.0 - right_w, ry, right_w, ROW_H);
            let tx = art.right() + 12.0;
            let tw = (right.x - tx - 8.0).max(80.0);
            let (title, artist, album, seconds) = match card.track {
                Some(tr) => (
                    tr.name.as_str(),
                    tr.artist_name.as_str(),
                    tr.album_name.as_str(),
                    tr.duration_sec,
                ),
                None => (card.title, card.subtitle, "", 0.0),
            };
            r.draw_text_raw(
                title,
                RectF::new(tx, ry + 7.0, tw, 20.0),
                13.8,
                500,
                if current.is_some() { accent } else { Theme::text_primary() },
                TextAlign::Left,
                true,
                false,
            );
            let joined;
            let second_line = if album.is_empty() {
                artist
            } else {
                joined = format!("{artist} · {album}");
                &joined
            };
            r.draw_text_raw(
                second_line,
                RectF::new(tx, ry + 29.0, tw, 17.0),
                12.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            if !badge.is_empty() {
                r.draw_text(
                    &i18n::ui_label(badge),
                    right,
                    12.0,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Right,
                    true,
                    false,
                );
            } else if seconds > 0.5 {
                r.draw_text(
                    &format_dur(seconds.round()),
                    right,
                    12.0,
                    400,
                    Theme::text_muted(),
                    TextAlign::Right,
                    true,
                    false,
                );
            }
            r.draw_line(tx, row.bottom(), row.right() - 8.0, row.bottom(), Theme::separator(), 1.0);
            let play = UiAction::PlayShelfTrack {
                from_browse,
                section_index,
                track_index: i,
            };
            push_hit(&mut self.hit_regions, page.area, row, play);
            if current.is_some() {
                push_hit(&mut self.hit_regions, page.area, row, UiAction::TogglePlayPause);
            }
            self.draw_row_menu_button(r, page.area, row, hov_t, accent, || {
                card.as_track().map(|tr| (card.id, tr))
            });
        }
        height
    }

    pub(in crate::app_ui) fn draw_recent_history_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let be = self.settings.playback_backend;
        let caps = be.capabilities();
        let accent = Theme::accent();
        let heading = if be.is_apple_music() {
            "最近添加与播放"
        } else if be == PlaybackBackend::Bilibili {
            "历史记录"
        } else {
            "听歌记录"
        };
        let has_local = !self.play_history_store.entries_for(be).is_empty();
        let head_w = if has_local {
            (w - 134.0).max(140.0)
        } else {
            w
        };
        r.draw_text(
            heading,
            RectF::new(x0, y, head_w, 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if has_local {
            let clr_r = RectF::new(x0 + w - 122.0, y + 4.0, 122.0, 30.0);
            self.draw_ipad_pill_btn(
                r,
                clr_r,
                "清空记录",
                None,
                true,
                Some(UiAction::ClearLocalPlayHistory),
            );
        }
        y += 46.0;

        let has_containers = !self.recent_history_bundle.recent_containers.is_empty()
            || self
                .lib_cards
                .get("recent")
                .is_some_and(|v| !v.is_empty())
            || be.is_apple_music();
        let show_rank_tabs = caps.has_top_rank
            || !self.recent_history_bundle.top_week.is_empty()
            || !self.recent_history_bundle.top_all_time.is_empty();

        let mut tabs: Vec<(PlayHistoryTab, &str)> = Vec::with_capacity(4);
        if be.is_apple_music() && has_containers {
            tabs.push((PlayHistoryTab::RecentContainers, "最近添加"));
            tabs.push((PlayHistoryTab::RecentTracks, "最近播放"));
        } else {
            tabs.push((PlayHistoryTab::RecentTracks, "最近播放"));
            if show_rank_tabs {
                tabs.push((PlayHistoryTab::TopWeek, "听歌排行 · 周榜"));
                tabs.push((PlayHistoryTab::TopAllTime, "听歌排行 · 总榜"));
            }
            if has_containers {
                tabs.push((PlayHistoryTab::RecentContainers, "最近歌单与专辑"));
            }
        }
        if !tabs.iter().any(|(t, _)| *t == self.active_history_tab) {
            self.active_history_tab = tabs[0].0;
        }

        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let mut tx = x0;
        for (tab, lbl) in &tabs {
            let sel = self.active_history_tab == *tab;
            let tr_lbl = i18n::translate_ui_text(lbl);
            let mw = r.measure_single_line_text_width(tr_lbl.as_ref(), 12.8, if sel { 600 } else { 500 });
            let pw = if mw > 1.0 {
                (mw + 28.0).clamp(80.0, 200.0)
            } else {
                (tr_lbl.chars().count() as f32 * 9.5 + 30.0).clamp(80.0, 200.0)
            };
            if tx + pw > x0 + w && tx > x0 {
                tx = x0;
                y += 38.0;
            }
            let pill = RectF::new(tx, y, pw, 30.0);
            let hov = allow_hov && pill.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("hist_tab", lbl),
                hov,
            );
            r.fill_rounded_rect(
                pill,
                15.0,
                if sel {
                    accent
                } else {
                    Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t)
                },
            );
            if !sel && !Theme::is_light() {
                r.stroke_rounded_rect_inset(
                    pill,
                    15.0,
                    Theme::ink(0.08 + 0.08 * hov_t),
                    0.9,
                );
            }
            r.draw_text(
                lbl,
                pill,
                12.8,
                if sel { 600 } else { 500 },
                if sel {
                    Theme::on_accent(accent)
                } else {
                    Theme::text_primary()
                },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: pill,
                action: UiAction::SetPlayHistoryTab(*tab),
            });
            tx += pw + 8.0;
        }
        y += 42.0;

        if let Some(ref note) = self.recent_history_bundle.note {
            if !note.trim().is_empty() {
                r.draw_text(
                    note,
                    RectF::new(x0, y, w, 20.0),
                    12.2,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                y += 26.0;
            }
        }

        let revealing = self.begin_page_reveal(r, y);
        let end = self.draw_recent_history_tab(r, x0, y, w);
        if revealing {
            r.pop_layer();
        }
        end
    }

    fn draw_recent_history_tab(&mut self, r: &mut D2DRenderer, x0: f32, y: f32, w: f32) -> f32 {
        let be = self.settings.playback_backend;
        let accent = Theme::accent();
        let allow_hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H;
        let active_tab = self.active_history_tab;
        if active_tab == PlayHistoryTab::RecentContainers {
            let cache_key = Some((self.recent_history_rev, be));
            let use_bundle = !self.recent_history_bundle.recent_containers.is_empty();
            if use_bundle {
                if self.cached_recent_containers_key != cache_key {
                    self.cached_recent_containers = self
                        .recent_history_bundle
                        .recent_containers
                        .iter()
                        .cloned()
                        .map(platform_card_to_media_card)
                        .collect();
                    self.cached_recent_containers_key = cache_key;
                }
                let cards = std::mem::take(&mut self.cached_recent_containers);
                let out = self.draw_media_card_grid(r, x0, y, w, &cards);
                self.cached_recent_containers = cards;
                return out;
            }
            let has_lib_recent = self.lib_cards.get("recent").is_some_and(|v| !v.is_empty());
            if has_lib_recent {
                let cards = self.lib_cards.remove("recent").unwrap_or_default();
                let out = self.draw_media_card_grid(r, x0, y, w, &cards);
                self.lib_cards.insert("recent".to_string(), cards);
                return out;
            }
            if be.is_apple_music() && !self.has_am_user_token() {
                return self.draw_connect_account_prompt(r, x0, y, w);
            }
            if self.is_showing_loading_skeleton() {
                return self.draw_skeleton_card_grid(r, x0, y, w, 2);
            }
            return self.draw_shelf_notice(r, x0, y, w, SfIcon::Clock, "暂无记录", "", None);
        }

        let cache_key = Some((self.recent_history_rev, be));
        if active_tab == PlayHistoryTab::RecentTracks && self.cached_merged_recent_key != cache_key {
            self.cached_merged_recent_tracks = self.merged_recent_history_tracks();
            self.cached_merged_recent_key = cache_key;
        }
        let entries: Vec<PlayHistoryEntry> = match active_tab {
            PlayHistoryTab::RecentTracks => std::mem::take(&mut self.cached_merged_recent_tracks),
            PlayHistoryTab::TopWeek => std::mem::take(&mut self.recent_history_bundle.top_week),
            PlayHistoryTab::TopAllTime => {
                std::mem::take(&mut self.recent_history_bundle.top_all_time)
            }
            PlayHistoryTab::RecentContainers => Vec::new(),
        };

        if entries.is_empty() {
            if self.is_showing_loading_skeleton() {
                return self.draw_skeleton_track_rows(r, x0, y, w, 8);
            }
            let empty_msg = match active_tab {
                PlayHistoryTab::TopWeek | PlayHistoryTab::TopAllTime => {
                    "暂无听歌排行"
                }
                _ => "暂无听歌记录",
            };
            return self.draw_shelf_notice(
                r,
                x0,
                y,
                w,
                SfIcon::Clock,
                empty_msg,
                "播放过的歌曲会显示在这里。",
                None,
            );
        }

        let win_h = r.logical_height();
        let row_h = 56.0f32;
        let is_rank_tab = matches!(
            active_tab,
            PlayHistoryTab::TopWeek | PlayHistoryTab::TopAllTime
        );
        let now_unix = current_unix_sec();

        if self.is_bili_video_mode() {
            thread_local! {
                static HIST_QUEUE_CACHE: std::cell::RefCell<Option<(u64, usize, std::sync::Arc<Vec<AgentTrackInput>>)>> =
                    const { std::cell::RefCell::new(None) };
            }
            let mut sig: u64 = 0xcbf2_9ce4_8422_2325 ^ (entries.len() as u64);
            for e in &entries {
                for &b in e.track.id.as_bytes() {
                    sig ^= b as u64;
                    sig = sig.wrapping_mul(0x0100_0000_01b3);
                }
                sig ^= e.played_at_unix.unwrap_or(0);
                sig = sig.wrapping_mul(0x0100_0000_01b3);
            }
            let queue = HIST_QUEUE_CACHE.with(|cell| {
                let mut slot = cell.borrow_mut();
                if let Some((csig, clen, ref arc)) = *slot {
                    if csig == sig
                        && clen == entries.len()
                        && arc.iter().zip(entries.iter()).all(|(a, b)| a.id == b.track.id)
                    {
                        return std::sync::Arc::clone(arc);
                    }
                }
                let built = std::sync::Arc::new(
                    entries.iter().map(|e| e.track.clone()).collect::<Vec<_>>(),
                );
                *slot = Some((sig, entries.len(), std::sync::Arc::clone(&built)));
                built
            });
            let out_y = self.draw_bili_video_track_grid_arc(r, x0, y + 4.0, w, &queue, "bhist");
            match active_tab {
                PlayHistoryTab::RecentTracks => self.cached_merged_recent_tracks = entries,
                PlayHistoryTab::TopWeek => self.recent_history_bundle.top_week = entries,
                PlayHistoryTab::TopAllTime => self.recent_history_bundle.top_all_time = entries,
                PlayHistoryTab::RecentContainers => {}
            }
            return out_y + 20.0;
        }

        let total = entries.len();
        let first_vis = (((-y - 120.0) / row_h).floor().max(0.0) as usize).min(total);
        let last_vis =
            ((((win_h - y + 120.0) / row_h).ceil().max(0.0) as usize) + 1).min(total);

        for idx in first_vis..last_vis {
            let entry = &entries[idx];
            let tr = &entry.track;
            let ry = y + (idx as f32) * row_h;
            let row_r = RectF::new(x0, ry, w, row_h);
            let art_u = tr.artwork_url.as_deref().unwrap_or("");
            if !art_u.is_empty() {
                self.request_artwork(r, art_u, false);
            }
            let current = self.current_track_state(tr);
            let is_playing_row = current.is_some();
            let is_hov = allow_hov && row_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(
                fnv1a_hover_key("hist_row", &tr.id) ^ ((idx as u64) << 24),
                is_hov,
            );

            if is_rank_tab {
                if let Some(sc) = entry.score {
                    let ratio = (sc / 100.0).clamp(0.0, 1.0);
                    if ratio > 0.01 {
                        r.fill_rounded_rect(
                            RectF::new(x0, ry + 3.0, w * ratio, row_h - 6.0),
                            8.0,
                            accent.with_alpha(0.065),
                        );
                    }
                }
            }
            if is_playing_row || hov_t > 0.008 {
                let bg = if is_playing_row {
                    accent.with_alpha(0.11 + 0.05 * hov_t)
                } else {
                    Theme::row_hover().with_alpha(Theme::row_hover().a * hov_t)
                };
                r.fill_rounded_rect(row_r, 9.0, bg);
            }

            let rank_col = if is_playing_row || (is_rank_tab && idx < 3) {
                accent
            } else {
                Theme::text_muted()
            };
            r.draw_text(
                &format!("{}", idx + 1),
                RectF::new(x0 + 4.0, ry, 30.0, row_h),
                13.5,
                if is_rank_tab && idx < 3 { 700 } else { 500 },
                rank_col,
                TextAlign::Center,
                true,
                false,
            );

            let art_r = RectF::new(x0 + 38.0, ry + 6.0, 44.0, 44.0);
            self.draw_row_cover(r, art_u, art_r, current, hov_t);

            let badge_s = if let Some(ref b) = entry.subtitle_badge {
                b.clone()
            } else if is_rank_tab {
                if let Some(cnt) = entry.play_count {
                    format!("播放 {cnt} 次")
                } else if let Some(sc) = entry.score {
                    format!("{:.0}%", sc.clamp(0.0, 100.0))
                } else {
                    String::new()
                }
            } else if let Some(prog) = entry.progress_sec.filter(|&p| p >= 5.0) {
                Self::format_history_progress_mmss(prog)
            } else if let Some(cnt) = entry.play_count.filter(|&c| c > 1) {
                let ts = entry.effective_played_at_ms() / 1000;
                if ts > 0 {
                    format!(
                        "{} · {} 次",
                        Self::format_history_relative_time(now_unix, ts as u64),
                        cnt
                    )
                } else {
                    format!("播放 {cnt} 次")
                }
            } else {
                let ts = entry.effective_played_at_ms() / 1000;
                if ts > 0 {
                    Self::format_history_relative_time(now_unix, ts as u64)
                } else {
                    String::new()
                }
            };

            // The menu button has the last 36 DIP of the row.
            let right_edge = x0 + w - 36.0;
            let right_w = if !badge_s.is_empty() { 146.0 } else { 48.0 };
            let mid_x = art_r.right() + 12.0;
            let mid_w = (right_edge - right_w - mid_x - 8.0).max(90.0);

            r.draw_text_raw(
                &tr.name,
                RectF::new(mid_x, ry + 8.0, mid_w, 20.0),
                14.0,
                if is_playing_row { 600 } else { 500 },
                if is_playing_row {
                    accent
                } else {
                    Theme::text_primary()
                },
                TextAlign::Left,
                true,
                false,
            );
            let mut sub_parts: Vec<&str> = Vec::with_capacity(3);
            if !tr.artist_name.is_empty() {
                sub_parts.push(tr.artist_name.as_str());
            }
            if !tr.album_name.is_empty() {
                sub_parts.push(tr.album_name.as_str());
            }
            if let Some(ref rsn) = entry.reason {
                if !rsn.trim().is_empty() {
                    sub_parts.push(rsn.trim());
                }
            }
            let sub_line = sub_parts.join(" · ");
            r.draw_text(
                &sub_line,
                RectF::new(mid_x, ry + 30.0, mid_w, 17.0),
                12.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );

            if !badge_s.is_empty() {
                r.draw_text(
                    &crate::i18n::ui_label(&badge_s),
                    RectF::new(right_edge - right_w, ry, right_w, row_h),
                    12.0,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Right,
                    true,
                    false,
                );
            } else if tr.duration_sec > 0.5 {
                r.draw_text(
                    &format_dur(tr.duration_sec.round()),
                    RectF::new(right_edge - right_w, ry, right_w, row_h),
                    12.0,
                    400,
                    Theme::text_muted(),
                    TextAlign::Right,
                    true,
                    false,
                );
            }

            r.draw_line(
                mid_x,
                row_r.bottom(),
                row_r.right() - 8.0,
                row_r.bottom(),
                Theme::separator(),
                1.0,
            );
            self.hit_regions.push(HitRegion {
                rect: row_r,
                action: UiAction::PlayHistoryTrackList {
                    tab: active_tab,
                    index: idx,
                },
            });
            if current.is_some() {
                self.hit_regions.push(HitRegion {
                    rect: row_r,
                    action: UiAction::TogglePlayPause,
                });
            }
            self.draw_row_menu_button(r, row_r, row_r, hov_t, accent, || {
                Some((tr.id.as_str(), tr.clone()))
            });
        }

        match active_tab {
            PlayHistoryTab::RecentTracks => self.cached_merged_recent_tracks = entries,
            PlayHistoryTab::TopWeek => self.recent_history_bundle.top_week = entries,
            PlayHistoryTab::TopAllTime => self.recent_history_bundle.top_all_time = entries,
            PlayHistoryTab::RecentContainers => {}
        }

        y + (total as f32) * row_h + 20.0
    }

    pub(in crate::app_ui) fn draw_editorial_shelves_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        heading: &str,
        shelves: &[EditorialShelf],
        allow_motion: bool,
    ) -> f32 {
        self.begin_home_motion(allow_motion);
        let mut scan = MotionScan::default();
        let mut y = if heading.is_empty() {
            y
        } else {
            Self::draw_shelf_page_heading(r, x0, y, w, heading)
        };
        let revealing = !heading.is_empty() && self.begin_page_reveal(r, y);
        y = if heading.is_empty() {
            y
        } else {
            self.draw_spotify_guest_banner(r, x0, y, w)
        };
        let page = self.shelf_page(r, x0, w, allow_motion, false);
        for (index, shelf) in shelves.iter().enumerate() {
            y = self.draw_editorial_shelf(r, &page, &mut scan, y, shelf, index, shelves.len());
        }
        if revealing {
            r.pop_layer();
        }
        self.finish_home_motion(allow_motion, scan);
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_editorial_shelf(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        scan: &mut MotionScan,
        mut y: f32,
        shelf: &EditorialShelf,
        index: usize,
        shelves_on_page: usize,
    ) -> f32 {
        if shelf.items.is_empty() {
            return y;
        }
        let layout = match HomeSectionLayout::from(shelf.kind) {
            HomeSectionLayout::HeroFlowcase if page.discover => HomeSectionLayout::NewFeatureHero,
            other => other,
        };
        let (n, rows) = (shelf.items.len(), Self::shelf_rows(layout, shelves_on_page));
        let expanded = self.expanded_shelf_ids.contains(&shelf.title)
            || self.shelves.open_part(&shelf.title).is_some();
        let grid = ShelfGrid::new(layout, page.w, n, rows, expanded);
        if !shelf.title.is_empty() {
            if page.shows(y, 28.0) {
                let more = self.shelf_more(&shelf.title, n, grid.scrolls(), &ShelfMoreTarget::None);
                self.draw_shelf_heading(r, page, y, &shelf.title, more);
            }
            y += 36.0;
        }
        if self.is_bili_video_mode() {
            let lim = n.min(12);
            let grid_h = page_bili_home::bili_video_grid_height(page.w, lim, 54.0);
            if y + grid_h < -80.0 || y > page.win_h + 120.0 {
                return y + grid_h + 12.0;
            }
            let cards: Vec<MediaCardItem> = shelf
                .items
                .iter()
                .take(lim)
                .map(|it| MediaCardItem {
                    id: it.id.clone(),
                    kind: it.kind.clone(),
                    title: it.title.clone(),
                    subtitle: it.subtitle.clone(),
                    artwork_url: non_empty_opt(&it.artwork_url),
                    badge: non_empty_opt(&it.badge),
                    ..Default::default()
                })
                .collect();
            return self.draw_bili_media_card_grid_16x9(r, page.x0, y, page.w, &cards) + 12.0;
        }
        let row = ShelfRow {
            id: &shelf.title,
            index,
            layout,
            items: ShelfItems::Editorial(&shelf.items),
            section: None,
        };
        let closed_h = ShelfGrid::new(layout, page.w, n, rows, false).height();
        let clip_h = self.begin_shelf_fold(r, page, &shelf.title, y, closed_h, grid.height());
        let height = self.draw_shelf_cards(r, page, scan, y, &row, &grid);
        if clip_h.is_some() {
            r.pop_clip();
        }
        y + clip_h.unwrap_or(height) + SHELF_GAP
    }

    /// Classifies an Apple Music Discover shelf into a category filter slot:
    /// `1` = Year-End / Replay (`2026 年终`),
    /// `2` = Christmas / Holiday / New Year (`圣诞特辑`),
    /// `3` = Charts / Top 100 (`热门榜单`),
    /// `4` = New Releases / Editorial / Radio (`最新发行`).
    pub(in crate::app_ui) fn classify_am_discover_shelf(shelf: &EditorialShelf) -> u8 {
        let t = shelf.title.as_str();
        let low = t.to_ascii_lowercase();
        if t.contains("圣诞")
            || t.contains("节日")
            || t.contains("新年")
            || t.contains("假日")
            || low.contains("christmas")
            || low.contains("holiday")
            || low.contains("nye")
        {
            return 2;
        }
        if t.contains("2026")
            || t.contains("年度")
            || t.contains("Replay")
            || t.contains("回忆")
            || low.contains("replay")
            || low.contains("best of")
            || low.contains("top songs of")
        {
            return 1;
        }
        if t.contains("热门 100")
            || t.contains("排行榜")
            || t.contains("城市排行")
            || t.contains("正在流行")
            || low.contains("top 100")
            || low.contains("chart")
        {
            return 3;
        }
        4
    }

    pub(in crate::app_ui) fn draw_am_discover_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        shelves: &[EditorialShelf],
    ) -> f32 {
        let mut page = self.shelf_page(r, x0, w, false, true);
        // Determine which seasonal categories actually have items so we never show dead tabs.
        let has = |slot: u8| {
            shelves
                .iter()
                .any(|s| !s.items.is_empty() && Self::classify_am_discover_shelf(s) == slot)
        };
        let (has_year_end, has_holiday, has_charts) = (has(1), has(2), has(3));
        let filter = match self.browse_category_filter.min(4) {
            1 if !has_year_end => 0,
            2 if !has_holiday => 0,
            3 if !has_charts => 0,
            other => other,
        };

        // 1. Header + seasonal eyebrow badge
        let heading_w = r.measure_single_line_text_width(&i18n::translate_ui_text(heading), 30.0, 700);
        let content_y = Self::draw_shelf_page_heading(r, x0, y, w, heading);
        if has_year_end || has_holiday {
            let badge_txt = "2026 年终企划";
            let bw = r.measure_single_line_text_width(&i18n::translate_ui_text(badge_txt), 11.2, 600) + 18.0;
            let badge = RectF::new(x0 + heading_w + 14.0, y + 9.0, bw, 22.0);
            if badge.right() <= x0 + w {
                let accent = Theme::accent();
                let fill = if Theme::is_light() { 0.12 } else { 0.20 };
                r.fill_rounded_rect(badge, 11.0, accent.with_alpha(fill));
                r.stroke_rounded_rect_inset(badge, 11.0, accent.with_alpha(0.32), 0.8);
                r.draw_text(badge_txt, badge, 11.2, 600, accent, TextAlign::Center, true, false);
            }
        }
        y = content_y - 4.0;

        // 2. Category filter pills
        let tabs = [
            (0u8, "全部精选", true),
            (1, "2026 年终", has_year_end),
            (2, "圣诞特辑", has_holiday),
            (3, "热门榜单", has_charts),
            (4, "最新发行", true),
        ];
        const PILL_H: f32 = 30.0;
        let mut px = x0;
        for (slot, label, _) in tabs.into_iter().filter(|t| t.2) {
            let label = i18n::translate_ui_text(label);
            let pw = (r.measure_single_line_text_width(&label, 12.6, 600) + 28.0).max(68.0);
            if px + pw > x0 + w && px > x0 {
                px = x0;
                y += PILL_H + 8.0;
            }
            let pill = RectF::new(px, y, pw, PILL_H);
            let active = filter == slot;
            let over = page.hover && !active && pill.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("disc_tab", &label), over);
            if pill.bottom() > 0.0 && pill.y < page.win_h {
                let (bg, fg) = if active {
                    (Theme::accent(), Theme::on_accent(Theme::accent()))
                } else {
                    (
                        Theme::control_fill().lerp(Theme::control_fill_hover(), hov_t),
                        Theme::text_primary().with_alpha(0.84 + 0.12 * hov_t),
                    )
                };
                r.fill_rounded_rect(pill, PILL_H * 0.5, bg);
                if !active {
                    r.stroke_rounded_rect_inset(pill, PILL_H * 0.5, Theme::ink(0.08 + 0.07 * hov_t), 0.75);
                }
                r.draw_text(
                    &label,
                    pill,
                    12.6,
                    if active { 600 } else { 500 },
                    fg,
                    TextAlign::Center,
                    true,
                    false,
                );
                push_hit(
                    &mut self.hit_regions,
                    page.area,
                    pill,
                    UiAction::SetBrowseCategoryFilter(slot),
                );
            }
            px += pw + 8.0;
        }
        y += PILL_H + 22.0;
        let revealing = self.begin_page_reveal(r, y);

        y = self.draw_discover_spotlights(r, &page, y, shelves, filter);

        // 4. Shelves of the chosen category
        page.motion = false;
        let mut scan = MotionScan::default();
        let on_page = if filter == 0 { shelves.len() } else { 1 };
        for (index, shelf) in shelves.iter().enumerate() {
            if filter == 0 || Self::classify_am_discover_shelf(shelf) == filter {
                y = self.draw_editorial_shelf(r, &page, &mut scan, y, shelf, index, on_page);
            }
        }
        if revealing {
            r.pop_layer();
        }
        y
    }

    /// Seasonal cards at the top of the page: Replay, best of the year, Christmas.
    fn draw_discover_spotlights(
        &mut self,
        r: &mut D2DRenderer,
        page: &ShelfPage,
        y: f32,
        shelves: &[EditorialShelf],
        filter: u8,
    ) -> f32 {
        struct Spotlight<'a> {
            eyebrow: &'static str,
            title: &'static str,
            subtitle: &'a str,
            item: Option<&'a am_api::EditorialItem>,
            tint: Color,
            /// Opens the category instead of the item.
            jump: Option<u8>,
        }
        let first_of = |pick: &dyn Fn(&EditorialShelf) -> bool| {
            shelves.iter().find(|s| pick(s)).and_then(|s| s.items.first())
        };
        let is_replay = |s: &EditorialShelf| s.title.contains("Replay") || s.title.contains("年度音乐回忆");
        let replay = first_of(&is_replay);
        let year_end =
            first_of(&|s| Self::classify_am_discover_shelf(s) == 1 && !s.title.contains("Replay"));
        let holiday = first_of(&|s| Self::classify_am_discover_shelf(s) == 2);
        let or = |title: &'_ str, fallback: &'static str| -> String {
            if title.is_empty() { fallback } else { title }.to_string()
        };

        let mut cards: Vec<Spotlight> = Vec::with_capacity(3);
        let year_title = year_end.map(|i| or(&i.title, "浏览 2026 年度榜单")).unwrap_or_default();
        let holiday_title = holiday.map(|i| or(&i.title, "圣诞必备与新年混音")).unwrap_or_default();
        if matches!(filter, 0 | 1) {
            cards.push(Spotlight {
                eyebrow: "REPLAY 2026",
                title: "年度音乐回忆",
                subtitle: if replay.is_some() {
                    "打开 Replay 2026 歌单"
                } else {
                    "前往官网查看听歌报告"
                },
                item: replay,
                tint: Color::rgb(214, 42, 68),
                jump: None,
            });
            if year_end.is_some() {
                cards.push(Spotlight {
                    eyebrow: "2026 年度精选",
                    title: "年度最热与推荐",
                    subtitle: &year_title,
                    item: year_end,
                    tint: Color::rgb(132, 60, 212),
                    jump: (filter == 0).then_some(1),
                });
            }
        }
        if matches!(filter, 0 | 2) && holiday.is_some() {
            cards.push(Spotlight {
                eyebrow: "圣诞与新年特辑",
                title: "圣诞与新年精选",
                subtitle: &holiday_title,
                item: holiday,
                tint: Color::rgb(26, 128, 92),
                jump: (filter == 0).then_some(2),
            });
        }
        if cards.is_empty() {
            return y;
        }

        const GAP: f32 = 16.0;
        const RADIUS: f32 = 16.0;
        let n = cards.len();
        let cols = match n {
            1 => 1,
            _ if page.w >= 920.0 => n.min(3),
            _ if page.w >= 560.0 => 2,
            _ => 1,
        };
        let card_w = (page.w - GAP * (cols - 1) as f32) / cols as f32;
        let card_h = if cols == 1 { 154.0 } else { 148.0 };
        for (i, sp) in cards.iter().enumerate() {
            let rect = RectF::new(
                page.x0 + (i % cols) as f32 * (card_w + GAP),
                y + (i / cols) as f32 * (card_h + 14.0),
                card_w,
                card_h,
            );
            let in_view = rect.bottom() >= 0.0 && rect.y <= page.win_h;
            let art_url = sp
                .item
                .or(year_end)
                .map(|it| it.artwork_url.as_str())
                .filter(|u| !u.is_empty());
            if let Some(url) = art_url {
                if rect.bottom() >= -280.0 && rect.y <= page.win_h + 420.0 {
                    self.request_artwork_sized_ex(r, url, true, 720, in_view);
                }
            }
            if !in_view {
                continue;
            }
            let over = page.hover && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
            let seed = fnv1a_hover_key("disc_spot", sp.eyebrow);
            let hov_t = self.eval_hover_alpha(seed, over);
            let press = if hov_t > 0.0 && !self.settings.reduce_motion {
                self.eval_hover_alpha(seed ^ 1, over && self.mouse_down)
            } else {
                0.0
            };
            let tile = pressed_rect(rect, press);
            r.fill_linear_gradient_rect(
                tile,
                RADIUS,
                tile.x,
                tile.y,
                tile.right(),
                tile.bottom(),
                sp.tint.lerp(Color::rgb(18, 18, 24), 0.35 - 0.10 * hov_t),
                sp.tint.lerp(Color::rgb(10, 10, 16), 0.62 - 0.10 * hov_t),
            );
            let art_dim = (card_h * if cols >= 3 { 0.76 } else { 0.86 }).clamp(80.0, 132.0);
            if let Some(url) = art_url {
                let art = RectF::new(
                    rect.right() - art_dim - 14.0,
                    rect.center_y() - art_dim * 0.5,
                    art_dim,
                    art_dim,
                );
                if !r.draw_rounded_artwork(url, true, art, COVER_RADIUS, 1.0)
                    && !r.draw_rounded_artwork(url, false, art, COVER_RADIUS, 1.0)
                {
                    r.fill_rounded_rect(art, COVER_RADIUS, ON_COVER.with_alpha(0.14));
                }
                r.stroke_rounded_rect_inset(art, COVER_RADIUS, ON_COVER.with_alpha(0.24), 0.8);
            }
            let tx = rect.x + 18.0;
            let text_w = (card_w - 36.0 - art_url.map_or(0.0, |_| art_dim + 8.0)).max(96.0);
            for (text, top, h, size, weight, alpha) in [
                (sp.eyebrow, 26.0, 16.0, 11.0, 700, 0.82),
                (sp.title, 48.0, 28.0, if cols >= 3 { 17.5 } else { 20.0 }, 700, 1.0),
                (sp.subtitle, 82.0, 20.0, 12.4, 400, 0.82),
            ] {
                r.draw_text(
                    text,
                    RectF::new(tx, rect.y + top, text_w, h),
                    size,
                    weight,
                    ON_COVER.with_alpha(alpha),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            r.stroke_rounded_rect_inset(tile, RADIUS, ON_COVER.with_alpha(0.16 + 0.18 * hov_t), 1.0);
            let action = match (sp.jump, sp.item) {
                (Some(slot), _) => UiAction::SetBrowseCategoryFilter(slot),
                (None, Some(it)) => UiAction::OpenContainerFromCard {
                    kind: it.play_kind.clone(),
                    id: it.id.clone(),
                    title_hint: it.title.clone(),
                    artwork_url: non_empty_opt(&it.artwork_url),
                    motion_video_url: None,
                    card_rect: rect,
                    card_radius: RADIUS,
                },
                (None, None) => {
                    let sf = self.settings.storefront.trim().to_ascii_lowercase();
                    let sf = if sf.is_empty() { "cn" } else { &sf };
                    UiAction::OpenUrl(format!("https://replay.music.apple.com/{sf}"))
                }
            };
            push_hit(&mut self.hit_regions, page.area, rect, action);
        }
        y + n.div_ceil(cols) as f32 * (card_h + 14.0) + 14.0
    }

    pub(in crate::app_ui) fn draw_playlists_refresh_header_pill(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        btn_w: f32,
    ) {
        let btn = RectF::new(x0 + w - btn_w, y, btn_w, 34.0);
        let hov = self.mouse_pos.1 >= TOP_BAR_GUARD_H
            && btn.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.draw_liquid_glass_button(
            btn,
            17.0,
            GlassBtnVariant::Regular,
            hov,
            self.mouse_down,
            self.mouse_pos,
            self.glass_off(),
        );
        self.draw_refresh_icon_animated(
            r,
            &self.sidebar_refresh_anim,
            RectF::new(btn.x + 12.5, btn.y + 9.5, 15.0, 15.0),
            Theme::text_primary(),
            self.sidebar_playlists_refreshing,
        );
        r.draw_text(
            "刷新歌单",
            RectF::new(btn.x + 32.0, btn.y, btn.w - 42.0, btn.h),
            13.0,
            if hov { 600 } else { 500 },
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: btn,
            action: UiAction::RefreshPlaylistsManual,
        });
    }

    pub(in crate::app_ui) fn draw_home_or_browse(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        heading: &str,
    ) -> f32 {
        let mut y = Self::draw_shelf_page_heading(r, x0, y, w, heading);

        if self.home_albums.is_empty() && self.home_playlists.is_empty() {
            if self.is_showing_loading_skeleton() || self.local_scanning {
                return self.draw_shelves_skeleton(r, x0, y, w);
            }
            if self.settings.playback_backend == PlaybackBackend::Local {
                return self.draw_local_nas_empty_prompt(r, x0, y, w);
            }
            if self.settings.playback_backend == PlaybackBackend::Spotify {
                return self.draw_spotify_empty_prompt(r, x0, y, w);
            }
            return self.draw_load_failed_notice(r, x0, y, w, UiAction::RefreshCurrentView);
        }

        let revealing = self.begin_page_reveal(r, y);
        let section_title = |r: &mut D2DRenderer, y: f32, title: &str| {
            r.draw_text(
                title,
                RectF::new(x0, y, w, 28.0),
                20.0,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            y + 36.0
        };
        if !self.home_playlists.is_empty() {
            y = section_title(r, y, "精选歌单");
            let pls = std::mem::take(&mut self.home_playlists);
            y = self.draw_media_card_grid(r, x0, y, w, &pls[..pls.len().min(10)]);
            self.home_playlists = pls;
            y += 22.0;
        }

        if !self.home_albums.is_empty() {
            y = section_title(r, y, "热门专辑");
            let albs = std::mem::take(&mut self.home_albums);
            y = self.draw_media_card_grid(r, x0, y, w, &albs[..albs.len().min(10)]);
            self.home_albums = albs;
            y += 22.0;
        }

        if !self.home_songs.is_empty() {
            y = section_title(r, y, "热门单曲");
            let songs = std::mem::take(&mut self.home_songs);
            y = if self.is_bili_video_mode() {
                self.draw_bili_video_track_grid(r, x0, y, w, &songs, "bhome")
            } else {
                self.draw_tracklist_rows(r, x0, y, w, &songs, TrackListSource::HomeSongs)
            };
            self.home_songs = songs;
        }
        if revealing {
            r.pop_layer();
        }

        y
    }

    /// Centred message for a page without content, with an optional button.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_shelf_notice(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        icon: SfIcon,
        title: &str,
        detail: &str,
        button: Option<(&str, UiAction)>,
    ) -> f32 {
        const ICON: f32 = 46.0;
        let text_w = w.min(440.0);
        let line_h = |r: &mut D2DRenderer, text: &str, size: f32, weight: u16| {
            r.measure_wrapped_text_height(text, text_w, size, weight).ceil()
        };
        let title_h = line_h(r, title, 20.0, 700);
        let detail_h = if detail.is_empty() { 0.0 } else { line_h(r, detail, 13.5, 400) + 6.0 };
        let button_h = if button.is_some() { 54.0 } else { 0.0 };
        let h = ICON + 14.0 + title_h + detail_h + button_h;
        // A little above the middle of what the player bar leaves free.
        let floor = r.logical_height()
            - Theme::MINI_PLAYER_HEIGHT
            - Theme::MINI_PLAYER_BOTTOM_MARGIN
            - 12.0
            - self.scroll_y;
        let cx = x0 + w * 0.5;
        let mut cy = y + ((floor - y - h) * 0.42).max(24.0);
        r.draw_icon(icon, RectF::new(cx - ICON * 0.5, cy, ICON, ICON), Theme::text_muted());
        cy += ICON + 14.0;
        let mut line = |r: &mut D2DRenderer, text: &str, h: f32, size: f32, weight: u16, color: Color| {
            let rect = RectF::new(cx - text_w * 0.5, cy, text_w, h);
            r.draw_text(text, rect, size, weight, color, TextAlign::Center, false, true);
            cy += h;
        };
        line(r, title, title_h, 20.0, 700, Theme::text_primary());
        if !detail.is_empty() {
            line(r, "", 6.0, 13.5, 400, Theme::text_secondary());
            line(r, detail, detail_h - 6.0, 13.5, 400, Theme::text_secondary());
        }
        if let Some((label, action)) = button {
            let bw = r.measure_single_line_text_width(&i18n::ui_label(label), 12.0, 600) + 44.0;
            let bw = bw.ceil().max(112.0);
            let accent = Theme::accent();
            let rect = RectF::new(cx - bw * 0.5, cy + 20.0, bw, 34.0);
            self.draw_ipad_pill_btn(r, rect, label, Some(accent), false, Some(action));
            cy += button_h;
        }
        // The page adds room for the player bar below this. A message that fits must not scroll.
        if cy <= floor { cy.min(floor - 80.0) } else { cy }
    }

    /// An online page that stays empty after loading: most often there is no connection.
    pub(in crate::app_ui) fn draw_load_failed_notice(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        again: UiAction,
    ) -> f32 {
        self.draw_shelf_notice(
            r,
            x0,
            y,
            w,
            SfIcon::Refresh,
            "无法载入内容",
            "请检查网络连接，然后重试。",
            Some(("重试", again)),
        )
    }

    pub(in crate::app_ui) fn draw_media_card_grid(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        items: &[MediaCardItem],
    ) -> f32 {
        if self.is_bili_video_mode() {
            return self.draw_bili_media_card_grid_16x9(r, x0, y, w, items);
        }
        let gap = 18.0;
        let cols = ((w + gap) / 184.0).floor().clamp(2.0, 7.0) as usize;
        let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
        let card_h = card_w + 48.0;
        let win_h = r.logical_height();
        let pre_top = if self.scroll_vel_y < -40.0 {
            -(560.0 + self.scroll_vel_y.abs() * 0.65).min(2200.0)
        } else {
            -360.0
        };
        let pre_bot = if self.scroll_vel_y > 40.0 {
            win_h + (560.0 + self.scroll_vel_y * 0.65).min(2200.0)
        } else {
            win_h + 560.0
        };

        let row_pitch = card_h + 14.0;
        let total_rows = items.len().div_ceil(cols);
        let row_at = |edge: f32| ((edge - y) / row_pitch).clamp(0.0, total_rows as f32);
        let start_i = (row_at(pre_top).floor() as usize * cols).min(items.len());
        let end_i = (row_at(pre_bot).ceil() as usize * cols).clamp(start_i, items.len());
        let page = self.shelf_page(r, x0, w, false, false);

        // Pass 1 (Visible-First Scheduling): enqueue and render ALL visible viewport cards FIRST
        // so offscreen lookahead cards NEVER starve visible covers in WIC decode or GPU upload queues!
        for (i, item) in items.iter().enumerate().take(end_i).skip(start_i) {
            let rect = RectF::new(
                x0 + (i % cols) as f32 * (card_w + gap),
                y + (i / cols) as f32 * row_pitch,
                card_w,
                card_h,
            );
            if rect.bottom() < 0.0 || rect.y > win_h {
                continue;
            }
            if let Some(ref u) = item.artwork_url {
                self.request_artwork_with_priority(r, u, false, true);
            } else {
                self.enqueue_viewport_coverless_local_card(item);
            }
            let card = ShelfCard::from_media(item);
            let over = page.hover && rect.contains(self.mouse_pos.0, self.mouse_pos.1);
            if over {
                self.hover_card_seen_this_frame = true;
                if self.settings.page_cache_enabled
                    && !card.artist
                    && !matches!(item.kind.as_str(), "stations" | "station" | "songs" | "ne-station" | "kg-fm" | "am-virtual-playlist")
                    && !am_import::is_virtual_playlist_id(&item.id)
                {
                    let same = self
                        .hover_prefetch_candidate
                        .as_ref()
                        .is_some_and(|(ck, cid, _, _)| ck == &item.kind && cid == &item.id);
                    if !same {
                        self.hover_prefetch_candidate = Some((
                            item.kind.clone(),
                            item.id.clone(),
                            item.title.clone(),
                            Instant::now(),
                        ));
                    }
                }
            }
            let hov = self.card_hover(fnv1a_hover_key("card", &item.id) ^ ((i as u64) << 32), over);
            self.draw_square_card(r, &page, &card, rect, hov);
        }

        // Pass 2 (Directional Offscreen Lookahead): schedule offscreen cards AFTER all visible
        // viewport cards have been enqueued, with lower (`visible_priority = false`) upload priority.
        for (i, item) in items.iter().enumerate().take(end_i).skip(start_i) {
            let cy = y + (i / cols) as f32 * row_pitch;
            if cy + card_h >= 0.0 && cy <= win_h {
                continue;
            }
            if let Some(ref u) = item.artwork_url {
                self.request_artwork_with_priority(r, u, false, false);
            }
        }

        y + total_rows as f32 * row_pitch
    }

    /// Eased pointer state of a card.
    fn card_hover(&mut self, key: u64, over: bool) -> CardHover {
        let t = self.eval_hover_alpha(key, over);
        let press = if self.settings.reduce_motion || t <= 0.0 {
            0.0
        } else {
            self.eval_hover_alpha(key ^ 0x5052_4553_5321, over && self.mouse_down)
        };
        CardHover { t, press }
    }

    pub(in crate::app_ui) fn skeleton_pulse_alpha(&self, phase_offset: f32) -> f32 {
        if self.settings.reduce_motion {
            return 0.068;
        }
        let wave = ((self.spinner_phase * 2.15 - phase_offset).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
        0.044 + 0.048 * wave
    }

    /// Placeholders for the first shelves of Home, New or Radio, laid out like the shelves
    /// themselves so nothing moves when the content arrives.
    fn draw_shelves_skeleton(&self, r: &mut D2DRenderer, x0: f32, mut y: f32, w: f32) -> f32 {
        let first = match self.route {
            PageRoute::Browse => HomeSectionLayout::NewFeatureHero,
            PageRoute::Radio => HomeSectionLayout::SquareShelf,
            _ => HomeSectionLayout::HomeTopPicks,
        };
        for (s, layout) in [first, HomeSectionLayout::SquareShelf, HomeSectionLayout::SquareShelf]
            .into_iter()
            .enumerate()
        {
            let phase = s as f32 * 0.6;
            let a = self.skeleton_pulse_alpha(phase);
            r.fill_rounded_rect(RectF::new(x0, y + 6.0, 148.0, 17.0), 6.0, Theme::ink(a * 1.35));
            y += 36.0;
            let grid = ShelfGrid::new(layout, w, 1, 1, false);
            for col in 0..grid.cols {
                let rect = RectF::new(x0 + col as f32 * grid.pitch(), y, grid.card_w, grid.card_h);
                let a = self.skeleton_pulse_alpha(phase + 0.24 * (col as f32 + 1.0));
                match layout {
                    HomeSectionLayout::HomeTopPicks => {
                        r.fill_rounded_rect(rect, 16.0, Theme::ink(a));
                        r.stroke_rounded_rect_inset(rect, 16.0, Theme::ink(0.05 + a * 0.6), 1.0);
                    }
                    HomeSectionLayout::NewFeatureHero => {
                        for (dy, h, part) in [(2.0, 10.0, 0.22), (20.0, 14.0, 0.56), (41.0, 12.0, 0.38)] {
                            r.fill_rounded_rect(
                                RectF::new(rect.x, rect.y + dy, rect.w * part, h),
                                h * 0.45,
                                Theme::ink(a * 1.2),
                            );
                        }
                        let cover = RectF::new(
                            rect.x,
                            rect.y + FEATURE_TEXT_H,
                            rect.w,
                            rect.h - FEATURE_TEXT_H,
                        );
                        r.fill_rounded_rect(cover, COVER_RADIUS, Theme::ink(a));
                    }
                    _ => Self::draw_skeleton_card(r, rect, a, s * 5 + col * 3),
                }
            }
            y += grid.card_h + SHELF_GAP;
        }
        y
    }

    /// Placeholder of a card (`circular = true` for artists). `seed` varies text bar lengths.
    fn draw_skeleton_card_ex(
        r: &mut D2DRenderer,
        rect: RectF,
        a: f32,
        seed: usize,
        circular: bool,
    ) {
        let cover = RectF::new(rect.x, rect.y, rect.w, rect.w);
        let rad = if circular { cover.w * 0.5 } else { COVER_RADIUS };
        r.fill_rounded_rect(cover, rad, Theme::ink(a));
        r.stroke_rounded_rect_inset(cover, rad, Theme::ink(0.05 + a * 0.65), 1.0);
        let title_w = (rect.w * (0.64 + (seed % 4) as f32 * 0.06)).min(rect.w - 6.0);
        let sub_w = (rect.w * (0.38 + (seed % 3) as f32 * 0.07)).min(rect.w - 16.0);
        let title_x = if circular {
            rect.x + (rect.w - title_w) * 0.5
        } else {
            rect.x
        };
        let sub_x = if circular {
            rect.x + (rect.w - sub_w) * 0.5
        } else {
            rect.x
        };
        r.fill_rounded_rect(
            RectF::new(title_x, cover.bottom() + 11.0, title_w, 12.0),
            5.5,
            Theme::ink(a * 1.25),
        );
        r.fill_rounded_rect(
            RectF::new(sub_x, cover.bottom() + 30.0, sub_w, 10.0),
            4.5,
            Theme::ink(a * 0.85),
        );
    }

    /// Placeholder of a square card. `seed` varies the length of its text lines.
    fn draw_skeleton_card(r: &mut D2DRenderer, rect: RectF, a: f32, seed: usize) {
        Self::draw_skeleton_card_ex(r, rect, a, seed, false);
    }

    pub(in crate::app_ui) fn draw_skeleton_card_grid_ex(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        rows_n: usize,
        circular: bool,
    ) -> f32 {
        let gap = 18.0;
        let cols = ((w + gap) / 184.0).floor().clamp(2.0, 7.0) as usize;
        let card_w = (w - gap * ((cols - 1) as f32)) / (cols as f32);
        let card_h = card_w + 48.0;
        let win_h = r.logical_height();
        for row in 0..rows_n {
            let cy = y + (row as f32) * (card_h + 14.0);
            if cy + card_h < 0.0 || cy > win_h {
                continue;
            }
            for col in 0..cols {
                let a = self.skeleton_pulse_alpha((row as f32) * 0.48 + (col as f32) * 0.24);
                let rect = RectF::new(x0 + (col as f32) * (card_w + gap), cy, card_w, card_h);
                Self::draw_skeleton_card_ex(r, rect, a, row * 5 + col * 3, circular);
            }
        }
        y + (rows_n as f32) * (card_h + 14.0)
    }

    pub(in crate::app_ui) fn draw_skeleton_card_grid(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
        rows_n: usize,
    ) -> f32 {
        self.draw_skeleton_card_grid_ex(r, x0, y, w, rows_n, false)
    }

    pub(in crate::app_ui) fn draw_skeleton_track_rows(
        &self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        count: usize,
    ) -> f32 {
        let row_h = Theme::TRACK_ROW_HEIGHT;
        let win_h = r.logical_height();
        for i in 0..count {
            if y + row_h >= 0.0 && y <= win_h {
                let a = self.skeleton_pulse_alpha((i as f32) * 0.30);
                let rr = RectF::new(x0 - 8.0, y, w + 16.0, row_h);
                r.fill_rounded_rect(rr, 9.0, Theme::ink(a * 0.42));
                // Track index dot + 40x40 rounded cover placeholder
                r.fill_rounded_rect(
                    RectF::new(x0 + 6.0, y + row_h * 0.5 - 5.0, 14.0, 10.0),
                    4.0,
                    Theme::ink(a * 0.85),
                );
                let thumb = RectF::new(x0 + 34.0, y + (row_h - 40.0) * 0.5, 40.0, 40.0);
                r.fill_rounded_rect(thumb, 7.0, Theme::ink(a * 1.25));
                r.stroke_rounded_rect(
                    thumb,
                    7.0,
                    Theme::ink(0.05 + a * 0.5),
                    0.9,
                );
                let tx = thumb.right() + 14.0;
                let max_tw = (w - (tx - x0) - 86.0).max(90.0);
                let tw = (max_tw * (0.34 + ((i * 7) % 5) as f32 * 0.075)).min(max_tw);
                let sw = (max_tw * (0.20 + ((i * 5) % 4) as f32 * 0.05)).min(max_tw * 0.65);
                r.fill_rounded_rect(
                    RectF::new(tx, y + row_h * 0.5 - 14.0, tw, 12.0),
                    5.5,
                    Theme::ink(a * 1.35),
                );
                r.fill_rounded_rect(
                    RectF::new(tx, y + row_h * 0.5 + 4.0, sw, 10.0),
                    4.5,
                    Theme::ink(a * 0.85),
                );
                // Duration placeholder on right
                r.fill_rounded_rect(
                    RectF::new(x0 + w - 48.0, y + row_h * 0.5 - 5.5, 36.0, 11.0),
                    5.0,
                    Theme::ink(a * 0.95),
                );
                r.draw_line(
                    tx,
                    y + row_h - 0.5,
                    x0 + w - 8.0,
                    y + row_h - 0.5,
                    Theme::separator(),
                    1.0,
                );
            }
            y += row_h;
        }
        y + 12.0
    }

    pub(in crate::app_ui) fn draw_cards_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
        heading: &str,
        cards: &[MediaCardItem],
        requires_token: bool,
    ) -> f32 {
        let show_pl_refresh = self.route == PageRoute::LibPlaylists
            && self.has_sidebar_playlist_credentials(self.settings.playback_backend);
        let pl_refresh_w = if show_pl_refresh {
            let tr = i18n::translate_ui_text("刷新歌单");
            let tw = r.measure_single_line_text_width(&tr, 13.0, 600).ceil();
            (tw + 48.0).clamp(108.0, (w * 0.42).max(116.0))
        } else {
            0.0
        };
        let head_w = if show_pl_refresh {
            (w - pl_refresh_w - 16.0).max(120.0)
        } else {
            w
        };
        r.draw_text(
            heading,
            RectF::new(x0, y, head_w, 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        if show_pl_refresh {
            self.draw_playlists_refresh_header_pill(r, x0, y + 2.0, w, pl_refresh_w);
        }
        y += 48.0;

        if requires_token
            && self.settings.playback_backend.is_apple_music()
            && !self.has_am_user_token()
        {
            return self.draw_connect_account_prompt(r, x0, y, w);
        }

        if cards.is_empty() {
            if self.is_showing_loading_skeleton() || self.local_scanning {
                return self.draw_skeleton_card_grid(r, x0, y, w, 2);
            }
            if self.settings.playback_backend == PlaybackBackend::Local
                && self.settings.local_sources.is_empty()
            {
                return self.draw_local_nas_empty_prompt(r, x0, y, w);
            }
            if self.settings.playback_backend == PlaybackBackend::Spotify
                && self.settings.spotify_token.trim().is_empty()
                && !spotify_api::has_saved_session()
            {
                return self.draw_spotify_empty_prompt(r, x0, y, w);
            }
            if requires_token
                && matches!(
                    self.settings.playback_backend,
                    PlaybackBackend::NetEase
                        | PlaybackBackend::QQMusic
                        | PlaybackBackend::KuGou
                        | PlaybackBackend::Bilibili
                )
            {
                let logged_in = match self.settings.playback_backend {
                    PlaybackBackend::NetEase => self.netease_account.logged_in,
                    PlaybackBackend::QQMusic => self.qq_account.logged_in,
                    PlaybackBackend::KuGou => self.kugou_account.logged_in,
                    PlaybackBackend::Bilibili => self.bili_account.logged_in,
                    _ => true,
                };
                if !logged_in {
                    return self.draw_backend_login_empty_prompt(r, x0, y, w);
                }
            }
            if self.route == PageRoute::Radio {
                return self.draw_load_failed_notice(r, x0, y, w, UiAction::RefreshCurrentView);
            }
            return self.draw_shelf_notice(r, x0, y, w, SfIcon::Albums, "暂无内容", "", None);
        }

        let revealing = self.begin_page_reveal(r, y);
        y = self.draw_media_card_grid(r, x0, y, w, cards);
        if revealing {
            r.pop_layer();
        }
        y
    }
}
