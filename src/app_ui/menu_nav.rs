//! Order, icons and keyboard control of the context menu.
use super::*;

const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_TAB: u16 = 0x09;
/// How long the pointer may cross other rows on its way to an open submenu.
const AIM: std::time::Duration = std::time::Duration::from_millis(260);
/// Letters typed within this time of each other look for one word.
const TYPING: std::time::Duration = std::time::Duration::from_millis(900);

/// A row that can be chosen, where it was last drawn.
pub(in crate::app_ui) struct MenuRow {
    pub rect: RectF,
    pub action: UiAction,
    pub label: String,
}

/// Rows of the open menu and its submenu, and the one the keyboard is on.
#[derive(Default)]
pub(in crate::app_ui) struct MenuNav {
    pub rows: Vec<MenuRow>,
    pub sub_rows: Vec<MenuRow>,
    /// Part of the menu and of the submenu in which rows are visible.
    pub view: RectF,
    pub sub_view: RectF,
    /// `(in the submenu, row)`; `None` while the pointer leads.
    pub hot: Option<(bool, usize)>,
    typed: String,
    typed_at: Option<Instant>,
    pointer: (f32, f32),
    /// Last time the pointer moved towards the submenu while on another row.
    aim: Option<Instant>,
}

impl MenuNav {
    /// Whether the row that is about to be added is the highlighted one.
    pub fn next_is_hot(&self, sub: bool, under_pointer: bool) -> bool {
        match self.hot {
            Some(hot) => hot == (sub, if sub { self.sub_rows.len() } else { self.rows.len() }),
            None => under_pointer,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether a frame is needed to see if the pointer has stopped on its way to the submenu.
    pub fn is_aiming(&self) -> bool {
        self.aim.is_some()
    }
}

fn opens_submenu(action: &UiAction) -> Option<u8> {
    Some(match action {
        UiAction::ToggleContextSortSubmenu => 1,
        UiAction::ToggleContextArtistSubmenu => 2,
        UiAction::ToggleContextDisplaySubmenu => 3,
        UiAction::ToggleContextPlaylistSubmenu => 4,
        UiAction::ToggleContextLyricsSubmenu => 5,
        UiAction::ToggleContextGotoSubmenu => 6,
        _ => return None,
    })
}

pub(in crate::app_ui) fn is_destructive(action: &UiAction) -> bool {
    match action {
        UiAction::AskBefore(inner) => is_destructive(inner),
        UiAction::DeleteVirtualPlaylist(_)
        | UiAction::DeletePendingSyncEntry(_)
        | UiAction::RemovePendingTrackFromPlaylist { .. }
        | UiAction::RemoveTrackFromPlaylist { .. }
        | UiAction::RemoveSongFromLibrary { .. }
        | UiAction::RemoveContainerFromLibrary { .. }
        | UiAction::LocalPlaylist(
            LocalPlaylistAction::Delete(_) | LocalPlaylistAction::RemoveTrack { .. }
        ) => true,
        _ => false,
    }
}

/// Which part of a song, album or playlist menu a row belongs to. Parts are drawn in this order
/// with a line between them, so what cannot be undone always comes last.
pub(in crate::app_ui) fn group(action: &UiAction) -> u8 {
    match action {
        a if is_destructive(a) => 9,
        UiAction::Navigate(_)
        | UiAction::MinimalOpenRoute(_)
        | UiAction::PlayNextTrack(_)
        | UiAction::QueueNextContainer { .. }
        | UiAction::QueueNextContainerTracks { .. }
        | UiAction::PlayDetailTracks { .. }
        | UiAction::PlayContainer { .. } => 1,
        UiAction::ToggleContextPlaylistSubmenu
        | UiAction::AddSongToLibrary(_)
        | UiAction::AddContainerToLibrary { .. }
        | UiAction::DownloadTrack(_)
        | UiAction::RetrySyncSinglePendingTrack(_)
        | UiAction::ImportTrackToAmLibrary { .. } => 2,
        UiAction::ToggleContextSortSubmenu => 3,
        UiAction::GoToArtistExact(_)
        | UiAction::ToggleContextArtistSubmenu
        | UiAction::ToggleContextGotoSubmenu
        | UiAction::GoToAlbumByName { .. } => 4,
        UiAction::PluginInvokeMenuAction { .. } => 6,
        _ => 5,
    }
}

pub(in crate::app_ui) fn icon(action: &UiAction) -> Option<SfIcon> {
    Some(match action {
        a if is_destructive(a) => SfIcon::Trash,
        UiAction::Navigate(PageRoute::ContainerDetail { kind, .. })
        | UiAction::MinimalOpenRoute(PageRoute::ContainerDetail { kind, .. }) => {
            if is_artist_media_kind(kind) {
                SfIcon::Mic
            } else if kind.contains("album") {
                SfIcon::Albums
            } else {
                SfIcon::PlaylistNote
            }
        }
        UiAction::PlayNextTrack(_)
        | UiAction::QueueNextContainer { .. }
        | UiAction::QueueNextContainerTracks { .. } => SfIcon::QueueList,
        UiAction::PlayDetailTracks { shuffle: true, .. }
        | UiAction::PlayContainer { shuffle: true, .. } => SfIcon::Shuffle,
        UiAction::PlayDetailTracks { .. } | UiAction::PlayContainer { .. } => SfIcon::Play,
        UiAction::ToggleContextPlaylistSubmenu => SfIcon::PlaylistNote,
        UiAction::AddSongToLibrary(_) | UiAction::AddContainerToLibrary { .. } => SfIcon::Plus,
        UiAction::DownloadTrack(_) => SfIcon::DownloadCircle,
        UiAction::ImportTrackToAmLibrary { .. } => SfIcon::UploadCloud,
        UiAction::RetrySyncSinglePendingTrack(_) | UiAction::RematchLocalTrackCover(_) => {
            SfIcon::Refresh
        }
        UiAction::RematchLocalTrackLyrics(_) => SfIcon::LyricsBubble,
        UiAction::WriteLocalTrackTags(_) | UiAction::OpenMetadataEditor(_) => SfIcon::MusicNote,
        UiAction::ToggleContextSortSubmenu => SfIcon::AlignLeft,
        UiAction::GoToArtistExact(_) | UiAction::ToggleContextArtistSubmenu => SfIcon::Mic,
        UiAction::GoToAlbumByName { .. } => SfIcon::Albums,
        UiAction::RevealLocalTrackInExplorer(_) => SfIcon::Folder,
        UiAction::OpenPlaylistTransferModal => SfIcon::Layers,
        UiAction::ExportCurrentDetailJson | UiAction::ExportPlaylistCardJson { .. } => {
            SfIcon::Share
        }
        UiAction::NextTrack => SfIcon::Next,
        UiAction::PrevTrack => SfIcon::Prev,
        UiAction::ExitMinimalModeAndOpenLyrics => SfIcon::LyricsBubble,
        UiAction::ToggleMinimalMode => SfIcon::MinimalMode,
        _ => return None,
    })
}

/// How far the content must move so that `row` lies inside `view` with a little space around it.
fn reveal_by(row: RectF, view: RectF) -> f32 {
    let row = row.inset(0.0, -6.0);
    if row.y < view.y {
        row.y - view.y
    } else if row.bottom() > view.bottom() {
        (row.bottom() - view.bottom()).min(row.y - view.y)
    } else {
        0.0
    }
}

impl AppUi {
    /// Whether the keyboard belongs to an open menu.
    pub(in crate::app_ui) fn menu_has_keys(&self) -> bool {
        (self.context_menu.is_some() || self.show_sidebar_footer_popover)
            && !self.has_blocking_modal()
    }

    /// Arrow keys, Home and End while a menu is open.
    pub fn on_menu_key_down(&mut self, vk: u16) -> bool {
        if !self.menu_has_keys() {
            return false;
        }
        let nav = &self.menu_nav;
        let (sub, at) = match nav.hot {
            Some((sub, i)) => (sub, Some(i)),
            None => (false, None),
        };
        let len = if sub { nav.sub_rows.len() } else { nav.rows.len() };
        match vk {
            VK_UP | VK_DOWN | VK_HOME | VK_END | VK_TAB => {
                if len == 0 {
                    return true;
                }
                let to = match (vk, at) {
                    (VK_HOME, _) | (VK_DOWN | VK_TAB, None) => 0,
                    (VK_END, _) | (VK_UP, None) => len - 1,
                    (VK_UP, Some(i)) => (i + len - 1) % len,
                    (_, Some(i)) => (i + 1) % len,
                    (_, None) => 0,
                };
                self.focus_menu_row(sub, to);
            }
            VK_RIGHT if !sub => {
                let kind = at.and_then(|i| opens_submenu(&self.menu_nav.rows.get(i)?.action));
                if let Some(kind) = kind {
                    self.open_context_submenu(kind);
                    self.menu_nav.hot = Some((true, 0));
                }
            }
            VK_LEFT if sub => self.leave_context_submenu(),
            VK_LEFT | VK_RIGHT => {}
            _ => return false,
        }
        true
    }

    /// Text typed while a context menu is open: Enter and Space choose, letters look a row up.
    pub(in crate::app_ui) fn menu_char_input(&mut self, ch: char) {
        let typing = self
            .menu_nav
            .typed_at
            .is_some_and(|t| t.elapsed() < TYPING && !self.menu_nav.typed.is_empty());
        if ch == '\r' || (ch == ' ' && !typing) {
            let Some((sub, i)) = self.menu_nav.hot else {
                return;
            };
            let rows = if sub { &self.menu_nav.sub_rows } else { &self.menu_nav.rows };
            let Some(action) = rows.get(i).map(|row| row.action.clone()) else {
                return;
            };
            if let Some(kind) = opens_submenu(&action) {
                self.open_context_submenu(kind);
                self.menu_nav.hot = Some((true, 0));
            } else {
                self.execute_action(action);
            }
            return;
        }
        if ch.is_control() {
            return;
        }
        if !typing {
            self.menu_nav.typed.clear();
        }
        self.menu_nav.typed.extend(ch.to_lowercase());
        self.menu_nav.typed_at = Some(Instant::now());
        let nav = &self.menu_nav;
        let sub = nav.hot.is_some_and(|(sub, _)| sub);
        let rows = if sub { &nav.sub_rows } else { &nav.rows };
        // One letter typed again goes on to the next match, a longer word may stay.
        let from = nav.hot.map_or(0, |(_, i)| i + usize::from(nav.typed.chars().count() == 1));
        let found = (0..rows.len())
            .map(|n| (from + n) % rows.len())
            .find(|&i| rows[i].label.to_lowercase().starts_with(&nav.typed));
        if let Some(i) = found {
            self.focus_menu_row(sub, i);
        }
    }

    fn focus_menu_row(&mut self, sub: bool, i: usize) {
        let nav = &mut self.menu_nav;
        nav.hot = Some((sub, i));
        let (rows, view) = if sub {
            (&nav.sub_rows, nav.sub_view)
        } else {
            (&nav.rows, nav.view)
        };
        let Some(by) = rows.get(i).map(|row| reveal_by(row.rect, view)) else {
            return;
        };
        if let Some(cm) = &mut self.context_menu {
            if sub {
                cm.submenu_scroll_y = (cm.submenu_scroll_y + by).clamp(0.0, cm.submenu_max_scroll_y);
            } else {
                cm.scroll_y = (cm.scroll_y + by).clamp(0.0, cm.max_scroll_y);
                // Another row of the menu closes the submenu of the last one.
                cm.set_floating_submenu(0);
            }
        }
    }

    /// Back from the submenu to the row it belongs to.
    pub(in crate::app_ui) fn leave_context_submenu(&mut self) {
        let Some(cm) = &mut self.context_menu else {
            return;
        };
        let kind = cm.floating_submenu();
        cm.set_floating_submenu(0);
        if self.menu_nav.hot.is_some() {
            let parent = self
                .menu_nav
                .rows
                .iter()
                .position(|row| opens_submenu(&row.action) == Some(kind));
            self.menu_nav.hot = parent.map(|i| (false, i));
        }
    }

    /// Opens and closes submenus as the pointer moves over the rows of the context menu.
    pub(in crate::app_ui) fn hover_context_menu(&mut self, x: f32, y: f32) {
        let from = std::mem::replace(&mut self.menu_nav.pointer, (x, y));
        let Some(cm) = &self.context_menu else {
            return;
        };
        let (kind, open) = (cm.submenu_row_at(x, y), cm.floating_submenu());
        if open != 0 && (kind == open || cm.submenu_rect.contains(x, y)) {
            self.menu_nav.aim = None;
            return;
        }
        let side = if cm.submenu_rect.center_x() >= cm.menu_rect.center_x() { 1.0 } else { -1.0 };
        let aims = open != 0
            && cm.menu_rect.contains(x, y)
            && (x - from.0) * side > 0.4
            && is_in_submenu_hover_corridor((x, y), cm.submenu_anchor_row, cm.submenu_rect);
        if aims {
            self.menu_nav.aim = Some(Instant::now());
        } else {
            self.settle_context_submenu(x, y);
        }
    }

    /// The submenu that belongs to the row under the pointer, or none.
    fn settle_context_submenu(&mut self, x: f32, y: f32) {
        self.menu_nav.aim = None;
        let Some(cm) = &mut self.context_menu else {
            return;
        };
        let kind = cm.submenu_row_at(x, y);
        if kind != 0 {
            self.open_context_submenu(kind);
        } else if cm.menu_rect.contains(x, y) && !cm.submenu_rect.contains(x, y) {
            cm.set_floating_submenu(0);
        }
    }

    pub(in crate::app_ui) fn step_menu_aim(&mut self) {
        if self.context_menu.is_none() {
            self.menu_nav.aim = None;
        } else if self.menu_nav.aim.is_some_and(|t| t.elapsed() >= AIM) {
            let (x, y) = self.mouse_pos;
            self.settle_context_submenu(x, y);
        }
    }

    /// Opens submenu `kind` of the context menu, in place of another one if there is one.
    pub(in crate::app_ui) fn open_context_submenu(&mut self, kind: u8) {
        let Some(cm) = &mut self.context_menu else {
            return;
        };
        let before = cm.floating_submenu();
        if before == kind {
            return;
        }
        cm.set_floating_submenu(kind);
        self.menu_nav.sub_rows.clear();
        if before != 0 && !self.settings.reduce_motion {
            self.context_submenu_open_spring.snap(0.35);
        }
        Self::trigger_open_spring(
            &mut self.context_submenu_open_spring,
            self.settings.reduce_motion,
        );
    }

    /// The same row again closes it.
    pub(in crate::app_ui) fn toggle_context_submenu(&mut self, kind: u8) {
        let open = self.context_menu.as_ref().map_or(0, ContextMenuState::floating_submenu);
        if open == kind {
            self.leave_context_submenu();
        } else {
            self.open_context_submenu(kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_ui::tests::test_track;

    fn open_menu() -> AppUi {
        let mut ui = AppUi::new(0);
        ui.execute_action(UiAction::OpenTrackContextMenu {
            track: test_track("1", "Track (feat. SZA)", "Kendrick Lamar"),
            anchor: RectF::new(100.0, 100.0, 1.0, 1.0),
        });
        let row = |n: usize, label: &str, action: UiAction| MenuRow {
            rect: RectF::new(0.0, n as f32 * 30.0, 200.0, 28.0),
            action,
            label: label.to_string(),
        };
        ui.menu_nav.rows = vec![
            row(0, "Play Next", UiAction::NextTrack),
            row(1, "Go to Artist", UiAction::ToggleContextArtistSubmenu),
            row(2, "Go to Album", UiAction::PrevTrack),
        ];
        ui.menu_nav.view = RectF::new(0.0, 0.0, 200.0, 60.0);
        ui.context_menu.as_mut().unwrap().max_scroll_y = 30.0;
        ui
    }

    #[test]
    fn arrows_walk_the_rows_and_wrap() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_arrows");
        let mut ui = open_menu();
        assert!(ui.on_menu_key_down(VK_DOWN));
        assert_eq!(ui.menu_nav.hot, Some((false, 0)));
        ui.on_menu_key_down(VK_UP);
        assert_eq!(ui.menu_nav.hot, Some((false, 2)));
        assert_eq!(ui.context_menu.as_ref().unwrap().scroll_y, 30.0, "scrolled into view");
        ui.on_menu_key_down(VK_DOWN);
        assert_eq!(ui.menu_nav.hot, Some((false, 0)));
        ui.on_menu_key_down(VK_END);
        assert_eq!(ui.menu_nav.hot, Some((false, 2)));
        ui.on_menu_key_down(VK_HOME);
        assert_eq!(ui.menu_nav.hot, Some((false, 0)));
        ui.context_menu = None;
        assert!(!ui.on_menu_key_down(VK_DOWN), "without a menu the page gets the key");
    }

    #[test]
    fn right_enters_a_submenu_left_and_escape_return_to_its_row() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_sub");
        let mut ui = open_menu();
        ui.on_menu_key_down(VK_DOWN);
        ui.on_menu_key_down(VK_RIGHT);
        assert_eq!(ui.menu_nav.hot, Some((false, 0)), "this row has no submenu");
        for leave in [0, 1] {
            ui.menu_nav.hot = Some((false, 1));
            if leave == 0 {
                ui.on_menu_key_down(VK_RIGHT);
            } else {
                assert!(ui.on_char_input('\r'));
            }
            assert!(ui.context_menu.as_ref().unwrap().show_artist_submenu);
            assert_eq!(ui.menu_nav.hot, Some((true, 0)));
            if leave == 0 {
                ui.on_menu_key_down(VK_LEFT);
            } else {
                assert!(ui.handle_escape_key());
            }
            assert!(!ui.context_menu.as_ref().unwrap().show_artist_submenu);
            assert_eq!(ui.menu_nav.hot, Some((false, 1)));
        }
        assert!(ui.handle_escape_key() && ui.context_menu.is_none());
    }

    #[test]
    fn crossing_other_rows_on_the_way_to_a_submenu_keeps_it_open() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_aim");
        let mut ui = open_menu();
        {
            let cm = ui.context_menu.as_mut().unwrap();
            cm.menu_rect = RectF::new(0.0, 0.0, 200.0, 120.0);
            cm.playlist_row_rect = RectF::new(0.0, 30.0, 200.0, 28.0);
            cm.artist_row_rect = RectF::new(0.0, 60.0, 200.0, 28.0);
        }
        ui.hover_context_menu(100.0, 40.0);
        assert!(ui.context_menu.as_ref().unwrap().show_playlist_submenu);
        {
            let cm = ui.context_menu.as_mut().unwrap();
            cm.submenu_anchor_row = cm.playlist_row_rect;
            cm.submenu_rect = RectF::new(204.0, 24.0, 200.0, 300.0);
        }
        // Down and to the right, over "Go to Artist".
        ui.hover_context_menu(140.0, 66.0);
        assert!(ui.context_menu.as_ref().unwrap().show_playlist_submenu);
        assert!(ui.menu_nav.is_aiming() && ui.has_active_overlay_motion());
        ui.hover_context_menu(210.0, 90.0);
        assert!(!ui.menu_nav.is_aiming(), "arrived");
        // Straight down is a choice of that row, and so is staying there.
        ui.hover_context_menu(140.0, 40.0);
        ui.hover_context_menu(140.0, 66.0);
        assert!(ui.context_menu.as_ref().unwrap().show_artist_submenu);
        ui.hover_context_menu(140.0, 40.0);
        ui.hover_context_menu(150.0, 66.0);
        assert!(ui.context_menu.as_ref().unwrap().show_playlist_submenu);
        ui.mouse_pos = (150.0, 66.0);
        std::thread::sleep(AIM);
        ui.step_menu_aim();
        assert!(ui.context_menu.as_ref().unwrap().show_artist_submenu && !ui.menu_nav.is_aiming());
        ui.hover_context_menu(60.0, 5.0);
        assert!(!ui.context_menu.as_ref().unwrap().has_floating_submenu());
    }

    #[test]
    fn letters_find_rows_and_never_reach_the_player() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("menu_letters");
        let mut ui = open_menu();
        assert!(ui.on_char_input('g'));
        assert_eq!(ui.menu_nav.hot, Some((false, 1)));
        for ch in "o to al".chars() {
            assert!(ui.on_char_input(ch));
        }
        assert_eq!(ui.menu_nav.hot, Some((false, 2)));
        assert!(ui.on_char_input('l') && !ui.show_lyrics_overlay);
        assert!(ui.context_menu.is_some());
    }

    #[test]
    fn deleting_is_the_last_group_and_the_only_red_one() {
        let delete = UiAction::LocalPlaylist(LocalPlaylistAction::Delete("1".into()));
        let track = test_track("1", "A", "B");
        for harmless in [
            UiAction::DownloadTrack(track.clone()),
            UiAction::PlayNextTrack(track),
            UiAction::OpenPlaylistTransferModal,
            UiAction::ExportCurrentDetailJson,
            UiAction::ToggleContextPlaylistSubmenu,
        ] {
            assert!(!is_destructive(&harmless));
            assert!(group(&harmless) < group(&delete));
        }
        assert!(is_destructive(&delete));
    }
}
