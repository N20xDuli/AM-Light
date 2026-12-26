//! The settings from the keyboard: Tab and Shift+Tab move a ring from control to control, the
//! arrows change what it is on or scroll the page, Space and Enter press it.

use super::*;
use crate::app_ui::settings_widgets::{segment_rect, DrawnControl};

const TAB: u16 = 0x09;
const PAGE_UP: u16 = 0x21;
const PAGE_DOWN: u16 = 0x22;
const END: u16 = 0x23;
const HOME: u16 = 0x24;
const LEFT: u16 = 0x25;
const UP: u16 = 0x26;
const RIGHT: u16 = 0x27;
const DOWN: u16 = 0x28;

/// Space for a row and its neighbour between the focused control and the edge of the page.
const FOCUS_MARGIN: f32 = 40.0;

/// What the keyboard is on. Rows are drawn anew every frame, so a control on the page is known by
/// its centre, measured from the top of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum KeyFocus {
    Search,
    Sidebar,
    Back,
    Page(f32, f32),
}

/// One place on the page where Tab stops.
#[derive(Clone, Copy)]
struct Stop {
    rect: RectF,
    /// A segmented control or a slider, which take the arrow keys.
    control: Option<DrawnControl>,
    /// The hit region Space presses.
    hit: usize,
}

/// The stops of the page as drawn, in reading order.
fn stops(ui: &AppUi) -> Vec<Stop> {
    let mut stops: Vec<Stop> = Vec::new();
    for (hit, region) in ui.hit_regions.iter().enumerate() {
        if matches!(
            region.action,
            UiAction::SwallowClick | UiAction::ScrubPageScrollbar { .. }
        ) {
            continue;
        }
        let at = region.rect;
        let control = ui.settings_controls.drawn.iter().copied().find(|c| match c {
            DrawnControl::Segments { rect, .. } => rect.contains(at.center_x(), at.center_y()),
            DrawnControl::Slider { hit, .. } => *hit == at,
            DrawnControl::Switch { .. } => false,
        });
        let rect = match control {
            Some(DrawnControl::Segments { rect, .. }) => rect,
            _ => at,
        };
        if !stops.iter().any(|s| s.rect == rect) {
            stops.push(Stop { rect, control, hit });
        }
    }
    stops.sort_by(|a, b| a.rect.center_y().total_cmp(&b.rect.center_y()));
    let mut line = 0usize;
    let mut line_y = f32::MIN;
    let mut lines: Vec<(usize, Stop)> = Vec::with_capacity(stops.len());
    for stop in stops {
        if stop.rect.center_y() - line_y > 12.0 {
            line += 1;
            line_y = stop.rect.center_y();
        }
        lines.push((line, stop));
    }
    lines.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.rect.x.total_cmp(&b.1.rect.x)));
    lines.into_iter().map(|(_, stop)| stop).collect()
}

fn nearest(stops: &[Stop], x: f32, y: f32) -> Option<usize> {
    let distance = |s: &Stop| (s.rect.center_x() - x).abs() * 0.5 + (s.rect.center_y() - y).abs();
    (0..stops.len()).min_by(|&a, &b| distance(&stops[a]).total_cmp(&distance(&stops[b])))
}

fn is_text_field(action: &UiAction) -> bool {
    matches!(
        action,
        UiAction::FocusNetworkProxyUrl(_)
            | UiAction::FocusNasField(_)
            | UiAction::FocusCustomSourceUrlInput
            | UiAction::FocusLyricsLanguageSearch
            | UiAction::PluginFocusInput(_)
    )
}

impl SettingsSurface {
    /// Keys that move around the settings. Text fields come first, except for Tab.
    pub(super) fn navigation_key(
        &mut self,
        ui: &mut AppUi,
        vk: u16,
        ctrl: bool,
        shift: bool,
    ) -> bool {
        if ctrl || self.prompt_open || ui.show_output_device_popover || ui.settings_overlay_has_child_modal() {
            return false;
        }
        if vk == TAB {
            if self.text_field_focused() || ui.settings_nav.lyrics_font_language_search_focused {
                self.commit_proxy(ui);
                if self.focused {
                    self.key_focus = Some(KeyFocus::Search);
                } else if let (None, Some((_, x, y))) = (self.key_focus, self.last_click) {
                    // The field was entered with the pointer: go on from there.
                    self.key_focus = Some(KeyFocus::Page(x, y + self.scroll));
                }
                Self::reset_focus(ui);
                self.clear_editor(ui);
                self.focused = false;
            }
            self.tab_steps += if shift { -1 } else { 1 };
            return true;
        }
        if self.focused && matches!(vk, UP | DOWN) && !self.query.trim().is_empty() {
            let found = index::results(&self.query);
            let at = self.chosen_result(ui, &found);
            self.result = Some(if vk == UP { at.saturating_sub(1) } else { at + 1 });
            self.result = Some(self.chosen_result(ui, &found));
            self.reveal_result = true;
            return true;
        }
        if self.text_field_focused() || ui.settings_nav.lyrics_font_language_search_focused {
            return false;
        }
        if self.key_focus == Some(KeyFocus::Sidebar) && matches!(vk, UP | DOWN | HOME | END) {
            let section = ui.settings_nav.active_subpage.unwrap_or(Section::General).index();
            let last = Section::COUNT - 1;
            let next = match vk {
                UP => section.saturating_sub(1),
                DOWN => (section + 1).min(last),
                HOME => 0,
                _ => last,
            };
            if next != section || ui.settings_nav.active_detail.is_some() {
                self.select(ui, Section::ALL[next], None, None);
            }
            return true;
        }
        if self.adjust_focused(ui, vk) {
            return true;
        }
        let page = (self.body_h - 60.0).max(80.0);
        let to = match vk {
            UP => self.scroll_target - 60.0,
            DOWN => self.scroll_target + 60.0,
            PAGE_UP => self.scroll_target - page,
            PAGE_DOWN => self.scroll_target + page,
            HOME => 0.0,
            END => self.max_scroll,
            _ => return false,
        };
        self.scroll_target = to.clamp(0.0, self.max_scroll);
        true
    }

    fn focused_stop(&self, ui: &AppUi) -> Option<Stop> {
        let Some(KeyFocus::Page(x, y)) = self.key_focus else {
            return None;
        };
        let stops = stops(ui);
        let stop = stops[nearest(&stops, x, y - ui.scroll_y)?];
        let away = (stop.rect.center_y() - (y - ui.scroll_y)).abs();
        (away < 30.0).then_some(stop)
    }

    /// Arrow keys on a segmented control or a slider.
    fn adjust_focused(&mut self, ui: &mut AppUi, vk: u16) -> bool {
        if !matches!(vk, LEFT | RIGHT | HOME | END) {
            return false;
        }
        self.scoped(ui, |s, ui| match s.focused_stop(ui).and_then(|stop| stop.control) {
            Some(DrawnControl::Segments { rect, selected, count }) => {
                let last = count - 1;
                let next = match (vk, selected) {
                    (LEFT, Some(i)) => i.saturating_sub(1),
                    (RIGHT, Some(i)) => (i + 1).min(last),
                    (HOME | RIGHT, _) => 0,
                    _ => last,
                };
                let at = segment_rect(rect, count, next);
                let action = ui
                    .hit_regions
                    .iter()
                    .rev()
                    .find(|h| h.rect.contains(at.center_x(), at.center_y()))
                    .map(|h| h.action.clone());
                if let Some(action) = action.filter(|_| selected != Some(next)) {
                    ui.execute_action(action);
                }
                true
            }
            Some(DrawnControl::Slider { bar, norm, .. }) => {
                let to = match vk {
                    LEFT => norm - 0.05,
                    RIGHT => norm + 0.05,
                    HOME => 0.0,
                    _ => 1.0,
                };
                let x = bar.x + bar.w * to.clamp(0.0, 1.0);
                let pointer = ui.mouse_pos;
                ui.on_mouse_down(x, bar.center_y());
                if ui.active_drag.is_some() {
                    ui.apply_drag_at_xy(x, bar.center_y(), true);
                }
                ui.active_drag = None;
                ui.plugins_ui.active_slider_drag = None;
                ui.mouse_down = false;
                ui.mouse_pos = pointer;
                true
            }
            _ => false,
        })
    }

    /// Space and Enter on the control with the ring. Returns whether the key was for it.
    pub(super) fn press_focused(&mut self, ui: &mut AppUi) -> bool {
        // A held key repeats, which would switch a setting on and off.
        let repeated = self
            .last_press
            .replace(Instant::now())
            .is_some_and(|t| t.elapsed().as_millis() < 120);
        match self.key_focus {
            None | Some(KeyFocus::Search) => return false,
            Some(_) if repeated => {}
            Some(KeyFocus::Sidebar) => self.tab_steps += 1,
            Some(KeyFocus::Back) => self.navigate(ui, UiAction::CloseSettingsDetail),
            Some(KeyFocus::Page(..)) => {
                let action = self.scoped(ui, |s, ui| {
                    let stop = s.focused_stop(ui).filter(|stop| stop.control.is_none())?;
                    ui.hit_regions.get(stop.hit).map(|h| h.action.clone())
                });
                if let Some(action) = action {
                    self.run_action(ui, action);
                }
            }
        }
        true
    }

    /// Moves the ring by the Tab presses since the last frame. Every row of the page was drawn for
    /// this, also those out of view. Returns the scroll position that shows the new control.
    pub(super) fn step_focus(&mut self, ui: &AppUi, has_back: bool, body: RectF) -> Option<f32> {
        let steps = std::mem::take(&mut self.tab_steps);
        if steps == 0 {
            return None;
        }
        let stops = stops(ui);
        let before = 2 + usize::from(has_back);
        let current = match self.key_focus {
            Some(KeyFocus::Search) => 0,
            Some(KeyFocus::Back) if has_back => 2,
            Some(KeyFocus::Page(x, y)) => {
                nearest(&stops, x, y - ui.scroll_y).map_or(1, |i| before + i)
            }
            _ => 1,
        };
        let count = (before + stops.len()) as i32;
        let next = (current as i32 + steps).rem_euclid(count) as usize;
        if next < before {
            self.key_focus = Some(match next {
                0 => KeyFocus::Search,
                1 => KeyFocus::Sidebar,
                _ => KeyFocus::Back,
            });
            if next == 0 {
                self.focused = true;
                self.query_edit.select_all(TextFieldId::SettingsSearch, &self.query);
            }
            return None;
        }
        let Stop { rect, hit, .. } = stops[next - before];
        self.key_focus = Some(KeyFocus::Page(rect.center_x(), rect.center_y() + ui.scroll_y));
        self.enter_field =
            Some(&ui.hit_regions[hit].action).filter(|action| is_text_field(action)).cloned();
        if rect.y < body.y + 8.0 {
            Some(ui.scroll_y + rect.y - body.y - FOCUS_MARGIN)
        } else if rect.bottom() > body.bottom() - 8.0 {
            Some(ui.scroll_y + rect.bottom() - body.bottom() + FOCUS_MARGIN)
        } else {
            None
        }
    }

    /// Opens the text field Tab arrived at; the draw that finds it cannot run actions itself.
    pub(super) fn enter_focused_field(&mut self, ui: &mut AppUi) {
        if let Some(action) = self.enter_field.take() {
            self.scoped(ui, |_, ui| ui.execute_action(action));
            self.animating = true;
        }
    }

    pub(super) fn draw_page_focus(&self, ui: &AppUi, r: &mut D2DRenderer) {
        if ui.text_input_active() {
            return;
        }
        let Some(stop) = self.focused_stop(ui) else {
            return;
        };
        let (rect, radius) = match stop.control {
            Some(DrawnControl::Slider { bar, .. }) => (bar.inset(-13.0, -11.0), 13.0),
            Some(_) => (stop.rect, stop.rect.h * 0.5),
            None if stop.rect.w > 240.0 && stop.rect.h > 36.0 => (stop.rect.inset(4.0, 4.0), 12.0),
            None => (stop.rect, (stop.rect.h * 0.5).min(17.0)),
        };
        draw_focus_ring(r, rect, radius);
    }
}

pub(super) fn draw_focus_ring(r: &mut D2DRenderer, rect: RectF, radius: f32) {
    r.stroke_rounded_rect(
        rect.inset(-1.5, -1.5),
        radius + 1.5,
        Theme::accent().with_alpha(0.78),
        2.4,
    );
}
