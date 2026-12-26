//! Behaviour of the sidebar's scrolling list: where the selection pill rests, how it follows its
//! row, and the soft edges of the list.
use super::*;
use crate::plugins::ui_layout::{ResolvedSlot, ResolvedUiLayout};

pub(in crate::app_ui) const SIDEBAR_ROW_H: f32 = 36.0;
/// Row height plus the 1 DIP gap.
pub(in crate::app_ui) const SIDEBAR_ROW_STEP: f32 = 37.0;
const SECTION_GAP: f32 = 12.0;
const SECTION_HEADER_H: f32 = 30.0;
/// The line of text shown in place of missing subscriptions.
const EMPTY_SECTION_H: f32 = 32.0;
/// Height of the dissolve where the list runs past its box.
const EDGE_FADE: f32 = 22.0;

/// The row of the page on screen, measured from the top of the unscrolled list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app_ui) struct SidebarSelRow {
    pub key: u64,
    pub y: f32,
    /// Visible part of the row's section while it opens or closes.
    pub section: Option<(f32, f32)>,
    /// Opacity of the section's rows, `0` once it is closed.
    pub alpha: f32,
}

impl AppUi {
    fn sidebar_key_hidden(&self, key: &str) -> bool {
        self.settings.hidden_sidebar_keys.iter().any(|k| k == key)
    }

    /// Height one row takes, `0` for a hidden one outside edit mode.
    fn sidebar_row_step(&self, hidden: bool, edit_t: f32) -> f32 {
        if !hidden {
            SIDEBAR_ROW_STEP
        } else if edit_t > 0.005 {
            SIDEBAR_ROW_STEP * edit_t
        } else {
            0.0
        }
    }

    /// Finds the row of the current page before anything is drawn, so that the pill below the
    /// rows moves in the same frame as the row itself. Mirrors the layout of `draw_ipad_sidebar`.
    pub(in crate::app_ui) fn sidebar_selected_row(
        &self,
        layout: &ResolvedUiLayout,
        edit_t: f32,
    ) -> Option<SidebarSelRow> {
        let is_bili = self.settings.playback_backend == PlaybackBackend::Bilibili;
        let detail_id = match &self.route {
            PageRoute::ContainerDetail { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let mut y = 0.0f32;
        let mut first = true;
        let place = |key: u64, sec_y: f32, inner: f32, full_h: f32, t: f32| SidebarSelRow {
            key,
            y: sec_y + inner - (1.0 - t) * 8.0,
            section: (t < 0.996).then_some((sec_y, sec_y + full_h * t)),
            alpha: if t > 0.004 { t.powf(0.65) } else { 0.0 },
        };
        for &sec in &layout.sidebar.sections {
            if sec == "bili_seasons" && !is_bili {
                continue;
            }
            if !std::mem::take(&mut first) {
                y += SECTION_GAP;
            }
            if sec == "primary" {
                if !layout.sidebar.hide_search {
                    let hidden = self.sidebar_key_hidden("search");
                    if !hidden && self.route == PageRoute::Search {
                        return Some(SidebarSelRow {
                            key: fnv1a_hover_key("sb_sel", "search"),
                            y,
                            section: None,
                            alpha: 1.0,
                        });
                    }
                    y += self.sidebar_row_step(hidden, edit_t);
                }
                for slot in &layout.sidebar.primary {
                    match slot {
                        ResolvedSlot::Builtin(key) => {
                            let route = match *key {
                                "home" => PageRoute::Home,
                                "browse" => PageRoute::Browse,
                                "radio" => PageRoute::Radio,
                                "viz" => PageRoute::Visualizer,
                                _ => continue,
                            };
                            let hidden = self.sidebar_key_hidden(key);
                            if !hidden && self.route == route {
                                return Some(SidebarSelRow {
                                    key: fnv1a_hover_key("sb_sel", key),
                                    y,
                                    section: None,
                                    alpha: 1.0,
                                });
                            }
                            y += self.sidebar_row_step(hidden, edit_t);
                        }
                        ResolvedSlot::Plugin(btn) => {
                            if self.is_layout_plugin_button_active(&btn.plugin_id) {
                                y += SIDEBAR_ROW_STEP;
                            }
                        }
                    }
                }
                continue;
            }
            y += SECTION_HEADER_H;
            let mut inner = 0.0f32;
            let mut found: Option<(u64, f32)> = None;
            let t = match sec {
                "library" => {
                    let items = self.sidebar_library_items_for();
                    for slot in self.sidebar_library_slots(layout) {
                        match slot {
                            ResolvedSlot::Builtin(key) => {
                                let Some((_, _, _, route)) =
                                    items.iter().find(|(k, _, _, _)| k == key)
                                else {
                                    continue;
                                };
                                let hidden = self.sidebar_key_hidden(key);
                                if !hidden && self.route == *route {
                                    found = Some((fnv1a_hover_key("sb_sel", key), inner));
                                }
                                inner += self.sidebar_row_step(hidden, edit_t);
                            }
                            ResolvedSlot::Plugin(btn) => {
                                if self.is_layout_plugin_button_active(&btn.plugin_id) {
                                    inner += SIDEBAR_ROW_STEP;
                                }
                            }
                        }
                    }
                    self.sec_library_spring.value
                }
                "playlists" => {
                    let hidden_all =
                        self.sidebar_key_hidden("pl_all") || layout.sidebar.is_hidden("pl_all");
                    if !hidden_all && self.route == PageRoute::LibPlaylists {
                        found = Some((fnv1a_hover_key("sb_sel", "pl_all"), inner));
                    }
                    inner += self.sidebar_row_step(hidden_all, edit_t);
                    let extras = self.sidebar_virtual_playlist_extras(&self.sidebar_playlists);
                    for pl in self
                        .sidebar_playlists
                        .iter()
                        .filter(|pl| !is_bili || Self::is_bili_sidebar_favorite_card(pl))
                        .chain(extras.iter())
                    {
                        if found.is_none() && detail_id == Some(pl.id.as_str()) {
                            found = Some((fnv1a_hover_key("sb_sel_pl", &pl.id), inner));
                        }
                        inner += SIDEBAR_ROW_STEP;
                    }
                    self.sec_playlists_spring.value
                }
                "bili_seasons" => {
                    for pl in self
                        .sidebar_playlists
                        .iter()
                        .filter(|pl| Self::is_valid_bili_sidebar_season_card(pl))
                    {
                        if found.is_none() && detail_id == Some(pl.id.as_str()) {
                            found = Some((fnv1a_hover_key("sb_sel_pl", &pl.id), inner));
                        }
                        inner += SIDEBAR_ROW_STEP;
                    }
                    if inner == 0.0 {
                        inner = EMPTY_SECTION_H;
                    }
                    self.sec_bili_seasons_spring.value
                }
                _ => continue,
            }
            .clamp(0.0, 1.0);
            if let Some((key, row_y)) = found {
                return Some(place(key, y, row_y, inner, t));
            }
            if t > 0.004 {
                y += inner * t;
            }
        }
        None
    }

    /// Points the selection pill at `row`. A pill already resting on that row moves with it, so
    /// opening a section above never leaves it behind; only another page makes it glide.
    pub(in crate::app_ui) fn track_sidebar_selection(
        &mut self,
        row: Option<SidebarSelRow>,
        view_h: f32,
    ) {
        let row = row.filter(|_| !self.sidebar_edit_mode);
        let snap = self.settings.reduce_motion;
        let Some(row) = row.filter(|row| row.alpha > 0.0) else {
            self.sidebar_sel_alpha_spring.target = 0.0;
            // Its section has just closed over it: nothing is left to fade.
            if snap || row.is_some_and(|row| row.key == self.sidebar_sel_key) {
                self.sidebar_sel_alpha_spring.snap(0.0);
            }
            return;
        };
        let known = self.sidebar_sel_initialized && self.sidebar_sel_key == row.key;
        if known && !snap {
            self.sidebar_sel_y_spring.value += row.y - self.sidebar_sel_y_spring.target;
            self.sidebar_sel_y_spring.target = row.y;
        } else if !self.sidebar_sel_initialized
            || self.sidebar_sel_alpha_spring.value < 0.08
            || snap
        {
            self.sidebar_sel_y_spring.snap(row.y);
        } else {
            self.sidebar_sel_y_spring.target = row.y;
        }
        if !known {
            self.sidebar_sel_initialized = true;
            self.sidebar_sel_key = row.key;
            self.sidebar_scroll_target_y =
                reveal_scroll_y(self.sidebar_scroll_target_y, row.y, SIDEBAR_ROW_H, view_h);
        }
        self.sidebar_sel_alpha_spring.target = 1.0;
        if snap {
            self.sidebar_sel_alpha_spring.snap(1.0);
        }
    }

    /// Dissolves the list where rows continue above or below its box. Pair with `pop_layer` when
    /// it returns `true`.
    pub(in crate::app_ui) fn push_sidebar_edge_fade(&self, r: &mut D2DRenderer, clip: RectF) -> bool {
        let (top, bottom) = edge_fades(self.sidebar_scroll_y, self.sidebar_max_scroll_y, EDGE_FADE);
        r.push_scroll_box_fade_layer(clip, top, bottom)
    }

    /// Thin position indicator that shows up while the list scrolls and then fades away.
    pub(in crate::app_ui) fn draw_sidebar_scroll_indicator(&self, r: &mut D2DRenderer, clip: RectF) {
        let a = self.sidebar_scrollbar.activity_t.clamp(0.0, 1.0);
        let max = self.sidebar_max_scroll_y;
        if a <= 0.01 || max <= 1.0 {
            return;
        }
        let track = RectF::new(clip.right() - 6.0, clip.y + 4.0, 3.0, (clip.h - 8.0).max(1.0));
        let h = (track.h * clip.h / (clip.h + max)).clamp(28.0f32.min(track.h), track.h);
        let y = track.y + (track.h - h) * (self.sidebar_scroll_y / max).clamp(0.0, 1.0);
        r.fill_rounded_rect(RectF::new(track.x, y, track.w, h), 1.5, Theme::ink(0.34 * a));
    }

    /// Keeps a folded section folded after a restart.
    pub(in crate::app_ui) fn remember_sidebar_section(&mut self, key: &str, open: bool) {
        let closed = &mut self.settings.sidebar_closed_sections;
        closed.retain(|k| k != key);
        if !open {
            closed.push(key.to_string());
        }
        if self.wake_hwnd != 0 {
            self.save_settings();
        }
    }

    /// Library rows of the active layout: Bilibili has its own set.
    pub(in crate::app_ui) fn sidebar_library_slots<'a>(
        &self,
        layout: &'a ResolvedUiLayout,
    ) -> &'a [ResolvedSlot] {
        if self.settings.playback_backend == PlaybackBackend::Bilibili {
            &layout.sidebar.library_bilibili
        } else {
            &layout.sidebar.library_standard
        }
    }
}

/// Scroll offset that shows the whole row. Rows already in view keep the list still, so a click
/// never moves the row from under the pointer.
fn reveal_scroll_y(scroll: f32, row_y: f32, row_h: f32, view_h: f32) -> f32 {
    if view_h < row_h || (row_y >= scroll && row_y + row_h <= scroll + view_h) {
        return scroll;
    }
    let margin = EDGE_FADE.min((view_h - row_h) * 0.5);
    if row_y < scroll {
        (row_y - margin).max(0.0)
    } else {
        row_y + row_h + margin - view_h
    }
}

/// Top and bottom fade heights, growing with the distance scrolled so that nothing pops in.
fn edge_fades(scroll: f32, max_scroll: f32, full: f32) -> (f32, f32) {
    if max_scroll <= 1.0 {
        return (0.0, 0.0);
    }
    // Whole DIPs keep the cached gradient in use while the list rests or moves far from an edge.
    (
        scroll.clamp(0.0, full).round(),
        (max_scroll - scroll).clamp(0.0, full).round(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revealing_a_row_moves_only_as_far_as_needed() {
        // In view: the list must not move under the pointer.
        assert_eq!(reveal_scroll_y(100.0, 100.0, 36.0, 400.0), 100.0);
        assert_eq!(reveal_scroll_y(100.0, 464.0, 36.0, 400.0), 100.0);
        // Above and below the box.
        assert_eq!(reveal_scroll_y(100.0, 60.0, 36.0, 400.0), 60.0 - EDGE_FADE);
        assert_eq!(reveal_scroll_y(100.0, 8.0, 36.0, 400.0), 0.0);
        let down = reveal_scroll_y(0.0, 900.0, 36.0, 400.0);
        assert!(900.0 >= down && 936.0 + EDGE_FADE <= down + 400.01);
        // A box too small for a row leaves the offset alone.
        assert_eq!(reveal_scroll_y(7.0, 900.0, 36.0, 20.0), 7.0);
    }

    #[test]
    fn edge_fades_show_only_where_rows_continue() {
        assert_eq!(edge_fades(0.0, 0.0, 22.0), (0.0, 0.0));
        assert_eq!(edge_fades(0.0, 300.0, 22.0), (0.0, 22.0));
        assert_eq!(edge_fades(150.0, 300.0, 22.0), (22.0, 22.0));
        assert_eq!(edge_fades(300.0, 300.0, 22.0), (22.0, 0.0));
        assert_eq!(edge_fades(5.0, 300.0, 22.0).0, 5.0);
    }

    fn playlist(id: &str) -> MediaCardItem {
        MediaCardItem {
            id: id.into(),
            kind: "library-playlists".into(),
            title: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn selection_stays_on_its_row_while_a_section_above_moves() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("sidebar-selection");
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::NetEase;
        ui.settings.reduce_motion = false;
        ui.sidebar_playlists = (0..30).map(|i| playlist(&format!("pl{i}"))).collect();
        let layout = ResolvedUiLayout::default_builtin();
        let open = |ui: &mut AppUi, id: &str| {
            ui.route = PageRoute::ContainerDetail {
                kind: "library-playlists".into(),
                id: id.into(),
                title_hint: String::new(),
            };
        };

        open(&mut ui, "pl0");
        let row = ui.sidebar_selected_row(&layout, 0.0).unwrap();
        ui.track_sidebar_selection(Some(row), 400.0);
        assert_eq!(ui.sidebar_sel_y_spring.value, row.y);

        // The library section closes: the row climbs and takes the pill along in the same frame.
        ui.sec_library_spring.value = 0.5;
        let moved = ui.sidebar_selected_row(&layout, 0.0).unwrap();
        assert!(moved.y < row.y - 60.0);
        ui.track_sidebar_selection(Some(moved), 400.0);
        assert_eq!(ui.sidebar_sel_y_spring.value, moved.y);
        assert!(ui.sidebar_sel_y_spring.is_settled());

        // Another page makes it glide, and the list follows to a row that was out of view.
        ui.sidebar_sel_alpha_spring.snap(1.0);
        open(&mut ui, "pl29");
        let last = ui.sidebar_selected_row(&layout, 0.0).unwrap();
        ui.track_sidebar_selection(Some(last), 400.0);
        assert_eq!(ui.sidebar_sel_y_spring.value, moved.y);
        assert_eq!(ui.sidebar_sel_y_spring.target, last.y);
        assert!(ui.sidebar_scroll_target_y > 0.0);
        assert!(last.y + SIDEBAR_ROW_H <= ui.sidebar_scroll_target_y + 400.0);

        // Its own section closes over it: gone, and back in place without a flight later.
        ui.sec_playlists_spring.value = 0.0;
        let closed = ui.sidebar_selected_row(&layout, 0.0);
        assert_eq!(closed.map(|r| r.alpha), Some(0.0));
        ui.track_sidebar_selection(closed, 400.0);
        assert_eq!(ui.sidebar_sel_alpha_spring.value, 0.0);
    }

    #[test]
    fn folded_sections_survive_a_restart() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("sidebar-folded");
        let mut ui = AppUi::new(0);
        ui.execute_action(UiAction::ToggleSectionLibrary);
        ui.execute_action(UiAction::ToggleSectionPlaylists);
        ui.execute_action(UiAction::ToggleSectionPlaylists);
        assert_eq!(ui.settings.sidebar_closed_sections, ["library"]);
        let saved = serde_json::to_string(&ui.settings).unwrap();
        let back: AppSettings = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.sidebar_closed_sections, ["library"]);
        // Settings written by earlier versions have no such list.
        let old: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(old.sidebar_closed_sections.is_empty());
    }

    #[test]
    fn escape_and_back_close_the_overlay_sidebar_first() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("sidebar-escape");
        let mut ui = AppUi::new(0);
        ui.route = PageRoute::Home;
        ui.navigate_to(PageRoute::LibAlbums);
        ui.last_win_w = 700.0;
        for close in [AppUi::handle_escape_key, AppUi::trigger_back_navigation] {
            ui.execute_action(UiAction::ToggleSidebar);
            assert!(ui.narrow_sidebar_overlay_open);
            assert!(close(&mut ui));
            assert!(!ui.narrow_sidebar_overlay_open);
            assert_eq!(ui.route, PageRoute::LibAlbums);
        }
        ui.execute_action(UiAction::ToggleSidebarEdit);
        assert!(ui.handle_escape_key());
        assert!(!ui.sidebar_edit_mode);
    }

    #[test]
    fn overlay_sidebar_floats_inside_the_window_and_leaves_it_completely() {
        let win = RectF::new(0.0, 0.0, 700.0, 640.0);
        let open = AppUi::sidebar_drawer_rect(win, 1.0);
        assert!(open.x > 0.0 && open.y > 0.0 && open.bottom() < win.h);
        assert_eq!(open.w, Theme::SIDEBAR_WIDTH);
        assert!(AppUi::sidebar_drawer_rect(win, 0.0).right() <= 0.0);
    }

    #[test]
    fn pages_without_a_row_have_no_selection() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("sidebar-no-selection");
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::NetEase;
        let layout = ResolvedUiLayout::default_builtin();
        for route in [PageRoute::Search, PageRoute::Settings] {
            ui.route = route;
            assert_eq!(ui.sidebar_selected_row(&layout, 0.0), None);
        }
        ui.route = PageRoute::Home;
        assert!(ui.sidebar_selected_row(&layout, 0.0).is_some());
        ui.settings.hidden_sidebar_keys.push("home".into());
        assert_eq!(ui.sidebar_selected_row(&layout, 0.0), None);
    }
}
