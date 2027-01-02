//! The "Up Next" popover of the player bar: past songs, the current one and what follows, with
//! drag to reorder.
use super::*;

const LIST_TOP: f32 = 48.0;
const ROW_STRIDE: f32 = 50.0;
const ROW_H: f32 = 48.0;
/// Line above the upcoming songs.
const NEXT_LABEL_H: f32 = 34.0;
/// Rows fade out over this distance where the list goes on.
const EDGE_FADE: f32 = 12.0;
/// Rows near the edge of the list scroll it while a song is dragged there.
const EDGE_ZONE: f32 = 36.0;
const EDGE_SPEED_DIP_S: f32 = 620.0;
/// No list is taller than this many rows.
const MAX_SHOWN_ROWS: usize = 14;

/// Rows on their way to their places.
#[derive(Default)]
pub(in crate::app_ui) struct QueueFx {
    /// How far a row is drawn below its place, and its speed.
    shifts: HashMap<usize, (f32, f32)>,
    /// Row that is being dragged or was dropped last; it is drawn above the others.
    top_row: Option<usize>,
    lift: f32,
    lift_vel: f32,
    /// Current row as drawn last; the list follows it unless the user scrolled away.
    current: Option<usize>,
    pub moving: bool,
}

impl QueueFx {
    /// Brings the row closer to `target` and returns where it is now.
    fn ease(&mut self, row: usize, target: f32, dt: f32, snap: bool) -> f32 {
        let (mut at, mut speed) = self.shifts.get(&row).copied().unwrap_or_default();
        if snap {
            (at, speed) = (target, 0.0);
        }
        self.moving |= pace::glide(&mut at, &mut speed, target, dt, pace::CONTROL, 0.3);
        if (at, speed) == (0.0, 0.0) {
            self.shifts.remove(&row);
        } else {
            self.shifts.insert(row, (at, speed));
        }
        at
    }

    /// The list now has row `from` at `to`; every row stays where it is on screen.
    pub fn row_moved(&mut self, from: usize, to: usize) {
        let place = |i: usize| {
            if i == from {
                to
            } else if from < i && i <= to {
                i - 1
            } else if to <= i && i < from {
                i + 1
            } else {
                i
            }
        };
        self.shifts = std::mem::take(&mut self.shifts)
            .into_iter()
            .map(|(i, (at, v))| (place(i), (at + (i as f32 - place(i) as f32) * ROW_STRIDE, v)))
            .collect();
        self.top_row = Some(to);
    }

    /// Row `row` is gone and the list scrolled up by `scrolled`; the rest closes the gap.
    pub fn row_removed(&mut self, row: usize, scrolled: f32) {
        let old = std::mem::take(&mut self.shifts);
        let from = row.saturating_sub(MAX_SHOWN_ROWS);
        for i in from..row + MAX_SHOWN_ROWS {
            let (was, gap) = if i < row { (i, 0.0) } else { (i + 1, ROW_STRIDE) };
            let (at, speed) = old.get(&was).copied().unwrap_or_default();
            let shift = at + gap - scrolled;
            if shift != 0.0 {
                self.shifts.insert(i, (shift, speed));
            }
        }
        self.top_row = None;
    }
}

impl AppUi {
    pub(in crate::app_ui) fn player_ui_moves(&self) -> bool {
        self.player_fx.is_animating() || self.queue_fx.moving
    }

    /// Height of the line between the current and the upcoming songs.
    fn queue_label_h(&self) -> f32 {
        let next = self.cached_queue_upcoming_at;
        if next > 0 && next < self.cached_queue_tracks.len() {
            NEXT_LABEL_H
        } else {
            0.0
        }
    }

    /// Top of a row inside the scrolled list.
    fn queue_row_top(&self, row: usize) -> f32 {
        let label = if row >= self.cached_queue_upcoming_at { self.queue_label_h() } else { 0.0 };
        row as f32 * ROW_STRIDE + label
    }

    /// Top of a row in the window.
    pub(in crate::app_ui) fn queue_row_y(&self, row: usize) -> f32 {
        self.queue_popover_rect.y + LIST_TOP + self.queue_row_top(row) - self.queue_scroll_y
    }

    /// Row of the queue popover a song dragged to `y` would drop on.
    pub(in crate::app_ui) fn queue_drop_row(&self, y: f32) -> usize {
        let first = self.cached_queue_upcoming_at;
        let end = if self.base_queue_editable() {
            self.cached_queue_tracks.len()
        } else {
            first + self.play_next_queue.len()
        };
        let row = ((y - self.queue_row_y(first)) / ROW_STRIDE).floor().max(0.0) as usize;
        (first + row).clamp(first, end.saturating_sub(1).max(first))
    }

    fn queue_list_h(&self) -> f32 {
        self.queue_popover_rect.h - LIST_TOP - 8.0
    }

    fn queue_scroll_end(&self) -> f32 {
        let content = self.cached_queue_tracks.len() as f32 * ROW_STRIDE + self.queue_label_h();
        (content - self.queue_list_h()).max(0.0)
    }

    /// Scroll position with the current song on top; the past ones wait above it.
    fn queue_home_scroll(&self, current: usize) -> f32 {
        // A sliver of the song before shows that there is more above.
        (self.queue_row_top(current) - EDGE_FADE).clamp(0.0, self.queue_scroll_end())
    }

    /// Call after row `row` left the list.
    pub(in crate::app_ui) fn queue_row_was_removed(&mut self, row: usize) {
        let len = self.cached_queue_tracks.len();
        if self.active_queue_tracks_cached().len() >= len {
            return;
        }
        let before = self.queue_scroll_y;
        let end = self.queue_scroll_end();
        self.queue_scroll_y = before.min(end);
        self.queue_scroll_target_y = self.queue_scroll_target_y.min(end);
        self.queue_fx.row_removed(row, before - self.queue_scroll_y);
    }

    pub(in crate::app_ui) fn draw_queue_popover(&mut self, r: &mut D2DRenderer, area: RectF) {
        self.queue_fx.moving = false;
        let is_closing = !self.show_queue_popover;
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.queue_popover_anim_t
        };
        if open_t <= 0.012
            && (self.glass_off() || (is_closing && !self.blossom_menus.queue.is_active()))
        {
            return;
        }
        let q = self.active_queue_tracks_cached();
        let pop_w = 344.0f32.min(area.w - 24.0);
        let pop_h = (area.h - 148.0).clamp(220.0, 460.0).min((area.h - 100.0).max(160.0));
        let pop_x = (area.center_x() + Theme::MINI_PLAYER_MAX_WIDTH * 0.5 - pop_w)
            .min(area.right() - pop_w - 18.0);
        let computed_pop = popover_above_bar(area, pop_x, pop_w, pop_h);
        let pop = if is_closing && self.queue_popover_rect.w > 10.0 && self.queue_popover_rect.h > 10.0
        {
            self.queue_popover_rect
        } else {
            self.queue_popover_rect = computed_pop;
            computed_pop
        };
        let hit_mark = self.hit_regions.len();
        if !is_closing {
            // Swallow background clicks on popover glass so they never click underlying rows!
            self.hit_regions.push(HitRegion {
                rect: pop,
                action: UiAction::SwallowClick,
            });
        }
        let anchor = if self.queue_popover_anchor.w > 4.0 && self.queue_popover_anchor.h > 4.0 {
            self.queue_popover_anchor
        } else {
            RectF::new(pop.right() - 28.0, pop.bottom() + 18.0, 32.0, 32.0)
        };
        let Some((morph_guard, settled_open)) = self.begin_unified_menu_popover(
            r,
            BlossomMenuId::Queue,
            !is_closing,
            pop,
            anchor,
            r.menu_radius(26.0),
            open_t,
            is_closing,
            self.menu_turns.queue,
            None,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
            }
            return;
        };
        if !morph_guard.skip_items() {
            self.draw_queue_header(r, pop, &q);
            if q.is_empty() {
                self.queue_max_scroll_y = 0.0;
                self.queue_scroll_y = 0.0;
                self.queue_scroll_target_y = 0.0;
                self.queue_scroll_vel_y = 0.0;
                let cy = pop.center_y();
                r.draw_icon(
                    SfIcon::QueueList,
                    RectF::new(pop.center_x() - 16.0, cy - 42.0, 32.0, 32.0),
                    Theme::text_muted(),
                );
                for (text, y, size, weight, color) in [
                    ("待播清单为空", cy, 14.0, 600, Theme::text_primary()),
                    ("播放的歌曲会显示在这里", cy + 22.0, 12.0, 400, Theme::text_secondary()),
                ] {
                    r.draw_text(
                        text,
                        RectF::new(pop.x + 20.0, y, pop.w - 40.0, 20.0),
                        size,
                        weight,
                        color,
                        TextAlign::Center,
                        true,
                        false,
                    );
                }
            } else {
                self.draw_queue_rows(r, pop, &q);
            }
        }
        Self::end_popover_morph_content(r, morph_guard);
        if !is_closing && !settled_open {
            self.hit_regions.push(HitRegion {
                rect: normalize_anchor_32(anchor, pop),
                action: UiAction::ToggleQueuePopover,
            });
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        }
    }

    fn draw_queue_header(&mut self, r: &mut D2DRenderer, pop: RectF, q: &[AgentTrackInput]) {
        let mut right = pop.right() - 16.0;
        if self.base_queue_editable() && q.len() > self.cached_queue_upcoming_at {
            let w = r
                .measure_single_line_text_width(&i18n::translate_ui_text("清除"), 12.6, 500)
                .ceil()
                .max(24.0);
            let btn = RectF::new(right - w - 8.0, pop.y + 10.0, w + 16.0, 30.0);
            let hov = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            let hov_t = self.eval_hover_alpha(fnv1a_hover_key("queue_pop", "clear"), hov);
            r.draw_text(
                "清除",
                RectF::new(right - w - 1.0, btn.y, w + 2.0, btn.h),
                12.6,
                500,
                Theme::accent().with_alpha(1.0 - 0.3 * hov_t),
                TextAlign::Right,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: btn,
                action: UiAction::ClearUpcomingQueue,
            });
            right = btn.x - 4.0;
        }
        for repeat in [true, false] {
            let rect = RectF::new(right - 30.0, pop.y + 10.0, 30.0, 30.0);
            self.draw_play_mode_button(r, rect, repeat, true);
            right = rect.x - 2.0;
        }
        r.draw_text(
            "待播清单",
            RectF::new(pop.x + 18.0, pop.y + 10.0, right - pop.x - 22.0, 30.0),
            15.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
    }

    /// Scrolls while a song is held near the upper or lower edge of the list.
    fn scroll_queue_at_edge(&mut self, list: RectF, my: f32) {
        let depth = if my < list.y + EDGE_ZONE {
            (my - list.y - EDGE_ZONE).max(-EDGE_ZONE)
        } else {
            (my - list.bottom() + EDGE_ZONE).clamp(0.0, EDGE_ZONE)
        };
        let step = depth / EDGE_ZONE * EDGE_SPEED_DIP_S * self.frame_dt;
        let to = (self.queue_scroll_y + step).clamp(0.0, self.queue_max_scroll_y);
        if to != self.queue_scroll_y {
            self.queue_scroll_y = to;
            self.queue_fx.moving = true;
        }
        self.queue_scroll_target_y = self.queue_scroll_y;
    }

    fn draw_queue_rows(&mut self, r: &mut D2DRenderer, pop: RectF, q: &[AgentTrackInput]) {
        let list = RectF::new(pop.x + 8.0, pop.y + LIST_TOP, pop.w - 16.0, self.queue_list_h());
        let next = self.cached_queue_upcoming_at;
        self.queue_max_scroll_y = self.queue_scroll_end();
        let current = next.saturating_sub(1);
        if self.queue_fx.current != Some(current) {
            let home = self.queue_home_scroll(current);
            match self.queue_fx.current {
                None => {
                    self.queue_scroll_y = home;
                    self.queue_scroll_target_y = home;
                    self.queue_scroll_vel_y = 0.0;
                }
                Some(was)
                    if self.active_drag.is_none()
                        && (self.queue_scroll_target_y - self.queue_home_scroll(was)).abs()
                            < ROW_STRIDE * 1.5 =>
                {
                    self.queue_scroll_target_y = home;
                }
                Some(_) => {}
            }
            self.queue_fx.current = Some(current);
        }
        self.queue_scroll_target_y = self.queue_scroll_target_y.clamp(0.0, self.queue_max_scroll_y);
        self.queue_scroll_y = self.queue_scroll_y.clamp(0.0, self.queue_max_scroll_y);

        let my = self.mouse_pos.1;
        // Row being dragged and the row it would drop on; the rows in between make room.
        let drag = match self.active_drag {
            Some(ActiveDrag::QueueRow(d)) if d.moved && d.from < q.len() => {
                self.scroll_queue_at_edge(list, my);
                Some((d.from, self.queue_drop_row(my)))
            }
            _ => None,
        };
        let snap = self.settings.reduce_motion;
        let dt = self.frame_dt;
        let lift_to = if drag.is_some() { 1.0 } else { 0.0 };
        let fx = &mut self.queue_fx;
        if snap {
            (fx.lift, fx.lift_vel) = (lift_to, 0.0);
        }
        fx.moving |=
            pace::glide(&mut fx.lift, &mut fx.lift_vel, lift_to, dt, pace::CONTROL, 0.01);
        if let Some((from, _)) = drag {
            self.queue_fx.top_row = Some(from);
        } else if self.queue_fx.lift == 0.0 {
            self.queue_fx.top_row = None;
        }

        let faded = r.push_scroll_box_fade_layer(
            list,
            self.queue_scroll_y.min(EDGE_FADE),
            (self.queue_max_scroll_y - self.queue_scroll_y).min(EDGE_FADE),
        );
        r.push_clip(list);
        if next > 0 && next < q.len() {
            let y = self.queue_row_y(next) - NEXT_LABEL_H;
            if y < list.bottom() && y + NEXT_LABEL_H > list.y {
                self.draw_queue_next_label(r, pop, y, &q[next..]);
            }
        }
        // Rows that are still moving may come from outside, so a few more are drawn.
        let first = ((self.queue_scroll_y - self.queue_label_h()) / ROW_STRIDE).floor() as isize - 2;
        let shown = (list.h / ROW_STRIDE).ceil() as isize + 4;
        let start = first.clamp(0, q.len() as isize) as usize;
        let end = (first + shown).clamp(start as isize, q.len() as isize) as usize;
        let top_row = self.queue_fx.top_row.filter(|&i| i < q.len());
        let rows = (start..end).filter(|i| Some(*i) != top_row).chain(top_row);
        for idx in rows {
            let place = self.queue_row_y(idx);
            let held = drag.is_some_and(|(from, _)| from == idx);
            let y = if held {
                let y = (my - ROW_H * 0.5).clamp(list.y, (list.bottom() - ROW_H).max(list.y));
                self.queue_fx.shifts.insert(idx, (y - place, 0.0));
                y
            } else {
                let make_room = match drag {
                    Some((from, to)) if from < idx && idx <= to => -ROW_STRIDE,
                    Some((from, to)) if to <= idx && idx < from => ROW_STRIDE,
                    _ => 0.0,
                };
                place + self.queue_fx.ease(idx, make_room, dt, snap)
            };
            if y + ROW_H > list.y && y < list.bottom() {
                let row = RectF::new(list.x, y, list.w - 4.0, ROW_H);
                self.draw_queue_row(r, list, row, idx, &q[idx], drag.is_some());
            }
        }
        r.pop_clip();
        if faded {
            r.pop_layer();
        }

        if self.queue_max_scroll_y > 1.0 {
            let (straight_top, straight_bottom) = popover_straight_span(pop, r.menu_radius(26.0));
            let rail_top = (list.y + 6.0).max(straight_top);
            let rail_bottom = (list.bottom() - 6.0).min(straight_bottom);
            let track_h = (rail_bottom - rail_top).max(16.0);
            let share = list.h / (list.h + self.queue_max_scroll_y);
            let thumb_h = (share * track_h).clamp(24.0, track_h);
            let frac = (self.queue_scroll_y / self.queue_max_scroll_y).clamp(0.0, 1.0);
            r.fill_rounded_rect(
                RectF::new(
                    pop.right() - 7.5,
                    rail_top + frac * (track_h - thumb_h),
                    3.5,
                    thumb_h,
                ),
                1.75,
                Theme::ink(0.30),
            );
        }
    }

    /// "Next: 12 songs · 48 min" between the current song and the rest.
    fn draw_queue_next_label(
        &mut self,
        r: &mut D2DRenderer,
        pop: RectF,
        y: f32,
        upcoming: &[AgentTrackInput],
    ) {
        let secs: f64 = upcoming.iter().map(|t| t.duration_sec.max(0.0)).sum();
        let minutes = (secs / 60.0).round() as u64;
        // Some sources report no lengths; a sum that leaves songs out would mislead.
        let known = upcoming.len() > 1 && upcoming.iter().all(|t| t.duration_sec > 0.5);
        let text = if known && minutes > 0 {
            format!("接下来 {} 首 · {} 分钟", upcoming.len(), minutes)
        } else {
            format!("接下来 {} 首", upcoming.len())
        };
        r.draw_text(
            &text,
            RectF::new(pop.x + 18.0, y + 6.0, pop.w - 36.0, NEXT_LABEL_H - 8.0),
            12.0,
            600,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
    }

    fn draw_queue_row(
        &mut self,
        r: &mut D2DRenderer,
        list: RectF,
        row: RectF,
        idx: usize,
        tr: &AgentTrackInput,
        dragging: bool,
    ) {
        let next = self.cached_queue_upcoming_at;
        // By position: the same song may be in the list more than once.
        let is_cur = match next.checked_sub(1) {
            Some(cur) => idx == cur,
            None => self
                .smtc
                .adam_id
                .as_deref()
                .is_some_and(|a| a == tr.effective_adam_id_str()),
        };
        let past = !is_cur && idx < next;
        let y0 = row.y.max(list.y);
        let hit = RectF::new(row.x, y0, row.w, (row.bottom().min(list.bottom()) - y0).max(0.0));
        let hovered =
            !dragging && hit.h > 1.0 && hit.contains(self.mouse_pos.0, self.mouse_pos.1);
        let lift = if self.queue_fx.top_row == Some(idx) { self.queue_fx.lift } else { 0.0 };
        if lift > 0.0 {
            // Opaque: it covers the rows it passes over.
            let base = if Theme::is_light() {
                r.draw_light_ambient_shadow(row, 10.0, 1.0, 0.0, lift);
                Theme::bg_elevated()
            } else {
                r.draw_ambient_shadow(row, 10.0, Color::rgb(0, 0, 0), 0.22 * lift, 3.0, 10.0);
                Theme::bg_tertiary().lerp(Theme::text_primary(), 0.08)
            };
            r.fill_rounded_rect(row, 10.0, base.with_alpha(lift));
            r.stroke_rounded_rect_inset(row, 10.0, Theme::ink(0.08 * lift), 1.0);
        } else if is_cur {
            r.fill_rounded_rect(row, 10.0, Theme::row_active());
        } else if hovered {
            r.fill_rounded_rect(row, 10.0, Theme::row_hover());
        }

        let dim = if past && !hovered { 0.55 } else { 1.0 };
        let thumb = RectF::new(row.x + 6.0, row.y + 5.0, 38.0, 38.0);
        let art = tr.artwork_url.as_deref().filter(|u| !u.is_empty());
        if let Some(u) = art {
            self.request_artwork_sized(r, u, false, 160);
        }
        if !art.is_some_and(|u| r.draw_rounded_artwork(u, false, thumb, 6.0, dim)) {
            r.fill_rounded_rect(thumb, 6.0, Theme::control_fill());
            r.draw_icon(SfIcon::MusicNote, thumb.inset(10.5, 10.5), Theme::text_muted());
        }
        if is_cur {
            r.fill_rounded_rect(thumb, 6.0, Color::rgba(0, 0, 0, 0.46));
            if self.smtc.status == "Playing" {
                let bars = self.eq_bars_smooth;
                r.draw_live_equalizer_bars(
                    thumb.inset(8.0, 9.0),
                    Color::rgb(255, 255, 255),
                    &bars,
                    true,
                );
            } else {
                r.draw_icon(SfIcon::Play, thumb.inset(10.5, 10.5), Color::rgb(255, 255, 255));
            }
        }

        let editable = self.queue_row_editable(idx, next);
        let removable = hovered && editable;
        let tail = if editable { 30.0 } else { 10.0 } + if removable { 28.0 } else { 0.0 };
        let text_x = thumb.right() + 10.0;
        let text_w = (row.right() - tail - text_x).max(40.0);
        let ink = |c: Color| c.with_alpha(c.a * dim);
        r.draw_text_raw(
            &tr.name,
            RectF::new(text_x, row.y + 6.0, text_w, 19.0),
            13.2,
            if is_cur { 600 } else { 500 },
            if is_cur { Theme::accent() } else { ink(Theme::text_primary()) },
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text_raw(
            &tr.artist_name,
            RectF::new(text_x, row.y + 25.0, text_w, 16.0),
            11.6,
            400,
            ink(Theme::text_secondary()),
            TextAlign::Left,
            true,
            false,
        );
        if hit.h > 2.0 {
            self.hit_regions.push(HitRegion {
                rect: hit,
                action: UiAction::JumpQueueIndex(idx),
            });
        }
        if editable {
            // Handle: the row can be dragged.
            let (gx, gy) = (row.right() - 17.0, row.center_y());
            let ink = Theme::ink(if hovered || lift > 0.0 { 0.55 } else { 0.26 });
            for dy in [-3.5, 0.0, 3.5] {
                r.draw_line(gx - 6.0, gy + dy, gx + 6.0, gy + dy, ink, 1.4);
            }
        }
        if removable {
            let btn = RectF::new(row.right() - 58.0, row.y + 8.0, 32.0, 32.0);
            let over = btn.contains(self.mouse_pos.0, self.mouse_pos.1);
            r.draw_icon(
                SfIcon::WinClose,
                btn.inset(10.5, 10.5),
                if over { Theme::text_primary() } else { Theme::text_secondary() },
            );
            let y0 = btn.y.max(list.y);
            let y1 = btn.bottom().min(list.bottom());
            if y1 - y0 > 2.0 {
                self.hit_regions.push(HitRegion {
                    rect: RectF::new(btn.x, y0, btn.w, y1 - y0),
                    action: UiAction::RemoveQueueIndex(idx),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stay_where_they_are_on_screen_when_the_list_changes() {
        // Row 2 held one and a half rows further down; rows 3 and 4 made room.
        let mut fx = QueueFx::default();
        fx.shifts.extend([(2, (75.0, 0.0)), (3, (-ROW_STRIDE, 0.0)), (4, (-30.0, 0.0))]);
        let on_screen = |fx: &QueueFx, i: usize| {
            i as f32 * ROW_STRIDE + fx.shifts.get(&i).map_or(0.0, |s| s.0)
        };
        let before = [on_screen(&fx, 2), on_screen(&fx, 3), on_screen(&fx, 4)];
        fx.row_moved(2, 4);
        assert_eq!([on_screen(&fx, 4), on_screen(&fx, 2), on_screen(&fx, 3)], before);
        assert_eq!(fx.top_row, Some(4));

        fx.shifts.clear();
        fx.row_removed(3, 20.0);
        // On screen a row moves with the scroll position too.
        assert_eq!(on_screen(&fx, 2) + 20.0, 2.0 * ROW_STRIDE);
        assert_eq!(on_screen(&fx, 3) + 20.0, 4.0 * ROW_STRIDE);
    }

    #[test]
    fn a_shifted_row_settles_and_then_asks_for_no_frames() {
        let mut fx = QueueFx::default();
        fx.shifts.insert(1, (50.0, 0.0));
        let mut frames = 0;
        loop {
            fx.moving = false;
            let at = fx.ease(1, 0.0, 1.0 / 60.0, false);
            if !fx.moving {
                assert_eq!(at, 0.0);
                break;
            }
            frames += 1;
            assert!(frames < 60);
        }
        assert!(fx.shifts.is_empty());
    }
}
