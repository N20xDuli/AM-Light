//! Keyboard focus over what the last frame drew: Tab, arrows and Enter walk the hit regions, and a
//! ring marks the focused one. The ring only shows while the keyboard is used; a click hides it.
use super::*;

const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_SPACE: u16 = 0x20;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_APPS: u16 = 0x5D;
const VK_F10: u16 = 0x79;

/// Page scrolled by one press of an arrow key.
const ARROW_SCROLL: f32 = 72.0;
/// How long a move may wait for the list to scroll its next row into view.
const PENDING_FOR: std::time::Duration = std::time::Duration::from_millis(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum FocusMove {
    Next,
    Prev,
    Left,
    Right,
    Up,
    Down,
    First,
    Last,
}

/// Order of the parts of the window for Tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Zone {
    Sidebar,
    TopBar,
    #[default]
    Content,
    Player,
}

#[derive(Clone, Copy, Debug)]
struct FocusItem {
    /// `action_key` of the region.
    key: u64,
    rect: RectF,
    zone: Zone,
    /// A row or card: Tab stops once at the whole list or shelf, arrows move inside it.
    in_list: bool,
    /// A button that belongs to the row it stands on.
    on_row: bool,
    /// Where Tab enters its list, such as the sidebar row of the open page.
    current: bool,
}

/// The hit regions that the keyboard can reach right now.
struct FocusScope {
    /// Index of the first reachable region.
    from: usize,
    kind: ScopeKind,
    /// Identifies the page or overlay, so that focus can return to where it was.
    place: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopeKind {
    Page,
    Lyrics,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slider {
    Progress,
    Volume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scroller {
    Page,
    Sidebar,
    LocalMaster,
    Queue,
    Minimal,
}

#[derive(Clone, Copy, Debug)]
struct SavedFocus {
    place: u64,
    in_overlay: bool,
    key: u64,
    rect: RectF,
}

#[derive(Clone, Debug, Default)]
pub(in crate::app_ui) struct KeyFocus {
    /// Whether the ring shows, which is only after keyboard use.
    pub visible: bool,
    /// `action_key` of the focused region; 0 for none.
    key: u64,
    /// Where it was last drawn, or where the pointer last clicked.
    rect: RectF,
    zone: Zone,
    place: u64,
    /// `place` is a dialog, menu or panel.
    in_overlay: bool,
    /// Focus left behind on other pages and below overlays.
    saved: Vec<SavedFocus>,
    /// A move that waits for the list to scroll.
    pending: Option<(FocusMove, Instant)>,
    /// Bring the focused region into view once its real position is known.
    reveal: bool,
    /// Height of the rows around the focused one, as half-hidden rows have clipped regions.
    row_h: f32,
    /// The Enter or Space being held down is repeating.
    pub held: bool,
    /// Where the page's regions end and the top bar's begin; the sidebar's lie between.
    pub content_end: usize,
    pub chrome_start: usize,
}

impl KeyFocus {
    /// Pointer use hides the ring; the next Tab goes on from the clicked spot.
    pub fn on_pointer_down(&mut self, x: f32, y: f32) {
        self.visible = false;
        self.pending = None;
        self.reveal = false;
        self.key = 0;
        self.rect = RectF::new(x, y, 0.0, 0.0);
    }

    #[cfg(test)]
    pub fn rect_for_test(&self) -> RectF {
        self.rect
    }

    pub fn hide(&mut self) -> bool {
        self.pending = None;
        self.reveal = false;
        std::mem::take(&mut self.visible)
    }

    /// Whether more frames are needed before the focus is where it belongs.
    pub fn is_waiting(&self) -> bool {
        self.visible && (self.pending.is_some() || self.reveal)
    }

    pub fn hash_view(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.visible.hash(h);
        if self.visible {
            (self.key, self.rect.x.to_bits(), self.rect.y.to_bits()).hash(h);
        }
    }

    fn current(&self, items: &[FocusItem]) -> Option<usize> {
        if self.key != 0 {
            let dist = |r: RectF| {
                (r.center_x() - self.rect.center_x()).abs()
                    + (r.center_y() - self.rect.center_y()).abs()
            };
            return items
                .iter()
                .enumerate()
                .filter(|(_, it)| it.key == self.key)
                .min_by(|a, b| dist(a.1.rect).total_cmp(&dist(b.1.rect)))
                .map(|(i, _)| i);
        }
        items
            .iter()
            .rposition(|it| it.rect.contains(self.rect.center_x(), self.rect.center_y()))
    }

    fn set(&mut self, items: &[FocusItem], i: usize) {
        let it = &items[i];
        self.key = it.key;
        self.rect = it.rect;
        self.zone = it.zone;
        self.row_h = items
            .iter()
            .filter(|o| o.in_list && it.in_list && o.zone == it.zone)
            .filter(|o| (o.rect.w - it.rect.w).abs() < 4.0)
            .map(|o| o.rect.h)
            .fold(it.rect.h, f32::max);
        self.reveal = true;
        self.pending = None;
    }
}

/// Hash of what `Debug` prints for an action. Rectangles are left out, so that a region keeps its
/// key while it scrolls.
pub(in crate::app_ui) fn debug_key(action: &impl std::fmt::Debug) -> u64 {
    struct KeyWriter {
        hash: u64,
        in_rect: bool,
    }
    impl std::fmt::Write for KeyWriter {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.in_rect |= s == "RectF";
            if self.in_rect {
                self.in_rect = !s.ends_with('}');
            } else {
                for b in s.bytes() {
                    self.hash = (self.hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
            Ok(())
        }
    }
    let mut w = KeyWriter {
        hash: 0xcbf2_9ce4_8422_2325,
        in_rect: false,
    };
    let _ = std::fmt::Write::write_fmt(&mut w, format_args!("{action:?}"));
    w.hash.max(1)
}

pub(in crate::app_ui) fn action_key(action: &UiAction) -> u64 {
    match action {
        // Every row carries the whole list; the song alone tells them apart.
        UiAction::PlayBiliVideoQueue { tracks, index } => {
            debug_key(&("bili_queue", index, tracks.get(*index)))
        }
        _ => debug_key(action),
    }
}

/// Rows and cards that come in lists, grids or shelves.
fn is_list_item(action: &UiAction, rect: RectF) -> bool {
    match action {
        // The page's Play button is the same action as its first row.
        UiAction::PlayLocalVisibleTracks { .. } | UiAction::PlayTrackList { .. } => rect.w > 200.0,
        UiAction::Navigate(PageRoute::ContainerDetail { .. })
        | UiAction::MinimalOpenRoute(_)
        | UiAction::OpenContainerFromCard { .. }
        | UiAction::CoverFlowSelect(_)
        | UiAction::PlaySingleTrack(_)
        | UiAction::PlayShelfTrack { .. }
        | UiAction::PlayHistoryTrackList { .. }
        | UiAction::PlayBiliVideo { .. }
        | UiAction::PlayBiliVideoQueue { .. }
        | UiAction::PlayBiliVideoEpisode { .. }
        | UiAction::SelectLocalMasterGroup { .. }
        | UiAction::LocalBatchToggleTrack(_)
        | UiAction::JumpQueueIndex(_)
        | UiAction::LtPlayRoomTrack(_) => true,
        _ => false,
    }
}

/// Buttons at the end of a row, all of them also in the row's menu.
fn is_row_button(action: &UiAction) -> bool {
    matches!(
        action,
        UiAction::OpenTrackContextMenu { .. }
            | UiAction::OpenLocalVisibleTrackContextMenu { .. }
            | UiAction::OpenPlaylistCardContextMenu { .. }
            | UiAction::ImportTrackToAmLibrary { .. }
            | UiAction::AddSongToLibrary(_)
            | UiAction::DownloadTrack(_)
            | UiAction::RemoveQueueIndex(_)
    )
}

/// Regions that make no sense for the keyboard: backgrounds, scroll bars and the window buttons,
/// which Windows has its own keys for.
fn is_reachable(action: &UiAction) -> bool {
    !matches!(
        action,
        UiAction::SwallowClick
            | UiAction::WindowMinimize
            | UiAction::WindowToggleMaximize
            | UiAction::WindowClose
            | UiAction::ScrubPageScrollbar { .. }
            | UiAction::ScrubAlphaIndex(_)
            | UiAction::ScrubBiliDanmakuOpacity(_)
            | UiAction::ScrubBiliDanmakuFontScale(_)
    )
}

/// Sorts into Tab order: window part by window part, row by row, left to right.
fn sort_reading_order(items: &mut [FocusItem]) {
    items.sort_by(|a, b| a.zone.cmp(&b.zone).then(a.rect.y.total_cmp(&b.rect.y)));
    let mut start = 0;
    while start < items.len() {
        let (zone, mid) = (items[start].zone, items[start].rect.center_y());
        let len = items[start..]
            .iter()
            .take_while(|it| it.zone == zone && it.rect.y < mid)
            .count()
            .max(1);
        items[start..start + len].sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
        start += len;
    }
}

/// `start..end` of the Tab stop that `i` belongs to.
fn tab_stop(items: &[FocusItem], i: usize) -> (usize, usize) {
    if !items[i].in_list {
        return (i, i + 1);
    }
    let same = |it: &FocusItem| it.in_list && it.zone == items[i].zone;
    let start = items[..i].iter().rposition(|it| !same(it)).map_or(0, |p| p + 1);
    let end = items[i..].iter().position(|it| !same(it)).map_or(items.len(), |p| i + p);
    (start, end)
}

/// Where Tab lands inside a stop: the current entry if there is one, else the first.
fn enter_stop(items: &[FocusItem], (start, end): (usize, usize)) -> usize {
    items[start..end].iter().position(|it| it.current).map_or(start, |p| start + p)
}

/// The next stop after `i`, or the one before it, going round at the ends.
fn next_stop(items: &[FocusItem], i: usize, back: bool) -> usize {
    let (start, end) = tab_stop(items, i);
    let to = if back {
        start.checked_sub(1).unwrap_or(items.len() - 1)
    } else {
        end % items.len()
    };
    enter_stop(items, tab_stop(items, to))
}

/// The nearest item in the direction of an arrow key.
fn toward(
    items: &[FocusItem],
    from: RectF,
    mv: FocusMove,
    allow: impl Fn(&FocusItem) -> bool,
) -> Option<usize> {
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
    let score = |r: RectF| -> Option<f32> {
        let (dx, dy) = (r.center_x() - from.center_x(), r.center_y() - from.center_y());
        let off_x = gap(from.x, from.right(), r.x, r.right());
        let off_y = gap(from.y, from.bottom(), r.y, r.bottom());
        match mv {
            FocusMove::Left | FocusMove::Right => {
                let ahead = if mv == FocusMove::Right { dx } else { -dx };
                (ahead > 1.0 && off_y <= 0.0).then_some(off_x + dy.abs() * 0.5 + ahead * 0.05)
            }
            _ => {
                let ahead = if mv == FocusMove::Down { dy } else { -dy };
                // Neighbours in the same row are not below or above.
                let same_row = off_y <= 0.0 && ahead < from.h.min(r.h) * 0.5;
                (ahead > 1.0 && !same_row)
                    .then_some(off_y + off_x * 2.0 + dx.abs() * 0.15 + ahead * 0.05)
            }
        }
    };
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| allow(it))
        .filter_map(|(i, it)| score(it.rect).map(|s| (i, s)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// How far a view has to scroll for `y..y + h` to lie inside `top..bottom`.
fn reveal_delta(y: f32, h: f32, top: f32, bottom: f32) -> f32 {
    if y < top || h >= bottom - top {
        y - top
    } else {
        (y + h - bottom).max(0.0)
    }
}

impl AppUi {
    fn covers_window(&self, r: RectF) -> bool {
        r.x <= 1.0
            && r.y <= 1.0
            && r.right() >= self.last_win_w - 1.0
            && r.bottom() >= self.last_win_h - 1.0
    }

    /// A dialog or menu lays a region over the whole window first; what comes after is its own.
    fn focus_scope(&self) -> FocusScope {
        let scrim = self.hit_regions.iter().rposition(|h| self.covers_window(h.rect));
        let panel = [
            (self.show_queue_popover, self.queue_popover_rect),
            (self.show_more_popover, self.more_popover_rect),
        ]
        .into_iter()
        .filter(|(open, rect)| *open && rect.w > 1.0)
        .filter_map(|(_, rect)| {
            self.hit_regions.iter().rposition(|h| {
                matches!(h.action, UiAction::SwallowClick)
                    && (h.rect.x - rect.x).abs() < 1.0
                    && (h.rect.w - rect.w).abs() < 1.0
            })
        })
        .max();
        if let Some(i) = scrim.max(panel) {
            let id = if scrim.max(panel) == panel {
                debug_key(&("panel", self.show_queue_popover))
            } else {
                action_key(&self.hit_regions[i].action)
            };
            return FocusScope {
                from: i + 1,
                kind: ScopeKind::Overlay,
                place: id,
            };
        }
        if self.show_lyrics_overlay {
            return FocusScope {
                from: 0,
                kind: ScopeKind::Lyrics,
                place: 2,
            };
        }
        let place = if self.minimal_mode {
            debug_key(&self.minimal_nav_stack.last())
        } else {
            debug_key(&self.route)
        };
        FocusScope {
            from: 0,
            kind: ScopeKind::Page,
            place,
        }
    }

    fn focus_zone(&self, scope: &FocusScope, i: usize, rect: RectF) -> Zone {
        if scope.kind != ScopeKind::Page {
            return Zone::Content;
        }
        let (cx, cy) = (rect.center_x(), rect.center_y());
        if self.minimal_mode {
            return if self.minimal_list_rect.contains(cx, cy) {
                Zone::Content
            } else if cy < self.minimal_list_rect.y {
                Zone::TopBar
            } else {
                Zone::Player
            };
        }
        if i < self.key_focus.content_end {
            Zone::Content
        } else if i < self.key_focus.chrome_start {
            Zone::Sidebar
        } else if cy < TOP_BAR_GUARD_H {
            Zone::TopBar
        } else {
            Zone::Player
        }
    }

    /// Everything the keyboard can reach, in Tab order.
    fn focus_items(&self, scope: &FocusScope) -> Vec<FocusItem> {
        let on_screen = |r: RectF| {
            r.w >= 8.0
                && r.h >= 8.0
                && r.right() > 0.0
                && r.bottom() > 0.0
                && r.x < self.last_win_w
                && r.y < self.last_win_h
        };
        let mut items: Vec<FocusItem> = Vec::new();
        if scope.kind == ScopeKind::Lyrics {
            for z in &self.lyrics_view.hit_zones {
                if on_screen(z.rect) && is_reachable_in_lyrics(&z.action) {
                    items.push(FocusItem {
                        key: debug_key(&z.action),
                        rect: z.rect,
                        zone: Zone::Content,
                        in_list: z.line_idx.is_some(),
                        on_row: false,
                        current: false,
                    });
                }
            }
            sort_reading_order(&mut items);
            return items;
        }
        for (i, h) in self.hit_regions.iter().enumerate().skip(scope.from) {
            if !is_reachable(&h.action) || !on_screen(h.rect) {
                continue;
            }
            let zone = self.focus_zone(scope, i, h.rect);
            let key = action_key(&h.action);
            // A card may have one region for the cover and one for the title.
            if let Some(same) = items.iter_mut().find(|o| {
                o.key == key
                    && o.zone == zone
                    && intersect_rect(o.rect.inset(-12.0, -12.0), h.rect).is_some()
            }) {
                let (x, y) = (same.rect.x.min(h.rect.x), same.rect.y.min(h.rect.y));
                same.rect = RectF::new(
                    x,
                    y,
                    same.rect.right().max(h.rect.right()) - x,
                    same.rect.bottom().max(h.rect.bottom()) - y,
                );
                continue;
            }
            let in_nav = zone == Zone::Sidebar
                && self.sidebar_nav_rect.contains(h.rect.center_x(), h.rect.center_y());
            items.push(FocusItem {
                key,
                rect: h.rect,
                zone,
                in_list: in_nav
                    || (scope.kind == ScopeKind::Page && is_list_item(&h.action, h.rect)),
                on_row: is_row_button(&h.action),
                current: matches!(&h.action, UiAction::Navigate(route) if *route == self.route),
            });
        }
        // The small buttons on a row or card are in its menu (Shift+F10), not on the way through.
        let rows: Vec<RectF> = items
            .iter()
            .filter(|it| it.in_list && it.zone == Zone::Content)
            .map(|it| it.rect)
            .collect();
        items.retain(|it| {
            let (cx, cy) = (it.rect.center_x(), it.rect.center_y());
            it.in_list
                || it.zone != Zone::Content
                || !rows.iter().any(|r| {
                    cy > r.y
                        && cy < r.bottom()
                        && (it.on_row || (cx > r.x && cx < r.right()))
                        && it.rect.w * it.rect.h < r.w * r.h
                })
        });
        sort_reading_order(&mut items);
        items
    }

    /// A new question starts at its own default button, also when it takes the place of another.
    pub(in crate::app_ui) fn forget_prompt_focus(&mut self) {
        let prompt = action_key(&UiAction::ClosePromptCancel);
        let kf = &mut self.key_focus;
        kf.saved.retain(|s| s.place != prompt);
        if kf.place == prompt {
            (kf.place, kf.key, kf.in_overlay) = (0, 0, false);
        }
    }

    /// Remembers the focus of the page or overlay being left and finds that of the new one.
    fn enter_focus_place(&mut self, scope: &FocusScope, items: &[FocusItem]) {
        let kf = &mut self.key_focus;
        if kf.place == scope.place {
            return;
        }
        let to_overlay = scope.kind == ScopeKind::Overlay;
        let back = kf.saved.iter().position(|s| s.place == scope.place);
        let back = back.map(|p| kf.saved.remove(p));
        // An overlay that has closed starts afresh when it opens again: its default button may
        // not be the one that was pressed last time.
        let closed = kf.in_overlay && (back.is_some() || !to_overlay);
        if kf.key != 0 && kf.place != 0 && !closed {
            let old = SavedFocus {
                place: kf.place,
                in_overlay: kf.in_overlay,
                key: kf.key,
                rect: kf.rect,
            };
            kf.saved.retain(|s| s.place != old.place);
            kf.saved.push(old);
            if kf.saved.len() > 12 {
                kf.saved.remove(0);
            }
        }
        if !to_overlay {
            kf.saved.retain(|s| !s.in_overlay);
        }
        kf.place = scope.place;
        kf.in_overlay = to_overlay;
        kf.pending = None;
        if let Some(old) = back {
            (kf.key, kf.rect, kf.reveal) = (old.key, old.rect, false);
        } else if to_overlay {
            kf.key = 0;
            kf.rect = RectF::default();
            if let Some(i) = self.first_focus(scope, items, false) {
                self.key_focus.set(items, i);
            }
        } else if !items.iter().any(|it| it.key == kf.key) {
            kf.key = 0;
            kf.rect = RectF::default();
        }
    }

    /// Where the keyboard starts: at the page itself, or at the default button of a question.
    fn first_focus(&self, scope: &FocusScope, items: &[FocusItem], back: bool) -> Option<usize> {
        if self.close_prompt_open {
            let cancel = self.confirm_prompt.as_ref().is_none_or(|p| p.destructive);
            let want = action_key(&if cancel {
                UiAction::ClosePromptCancel
            } else {
                UiAction::ConfirmPromptAccept
            });
            if let Some(i) = items.iter().position(|it| it.key == want) {
                return Some(i);
            }
        }
        if back {
            return items.len().checked_sub(1);
        }
        let page = items
            .iter()
            .position(|it| scope.kind != ScopeKind::Page || it.zone == Zone::Content);
        page.or((!items.is_empty()).then_some(0))
    }

    fn move_key_focus(&mut self, mv: FocusMove) -> bool {
        let scope = self.focus_scope();
        let items = self.focus_items(&scope);
        if items.is_empty() {
            return false;
        }
        let had_ring = std::mem::replace(&mut self.key_focus.visible, true);
        let same_place = self.key_focus.place == scope.place;
        self.enter_focus_place(&scope, &items);
        if !same_place && self.key_focus.key != 0 {
            return true;
        }
        let Some(cur) = self.key_focus.current(&items) else {
            // The focused row has scrolled away or is gone: go on from what is nearest to it.
            let from = self.key_focus.rect;
            let near = (had_ring && self.key_focus.key != 0)
                .then(|| {
                    let dist = |r: RectF| {
                        (r.center_x() - from.center_x()).abs()
                            + (r.center_y() - from.center_y()).abs()
                    };
                    (0..items.len())
                        .min_by(|&a, &b| dist(items[a].rect).total_cmp(&dist(items[b].rect)))
                })
                .flatten();
            let to = near.or_else(|| self.first_focus(&scope, &items, mv == FocusMove::Prev));
            if let Some(i) = to {
                self.key_focus.set(&items, i);
            }
            return true;
        };
        let at = items[cur];
        let same_zone = |it: &FocusItem| it.zone == at.zone && it.key != at.key;
        let to = match mv {
            FocusMove::Next | FocusMove::Prev => {
                Some(next_stop(&items, cur, mv == FocusMove::Prev))
            }
            FocusMove::First => items.iter().position(|it| it.zone == at.zone),
            FocusMove::Last => items.iter().rposition(|it| it.zone == at.zone),
            _ => toward(&items, at.rect, mv, same_zone),
        };
        if let Some(i) = to {
            self.key_focus.set(&items, i);
            return true;
        }
        if matches!(mv, FocusMove::Up | FocusMove::Down) && self.scroll_for_focus(&scope, &at, mv)
        {
            self.key_focus.pending = Some((mv, Instant::now()));
            return true;
        }
        if matches!(mv, FocusMove::Left | FocusMove::Right) && at.in_list && at.zone == Zone::Content {
            // A shelf that scrolls sideways may have more cards.
            let notches = if mv == FocusMove::Right { 2.0 } else { -2.0 };
            if self.on_wheel_h(notches, at.rect.center_x(), at.rect.center_y()) {
                self.key_focus.pending = Some((mv, Instant::now()));
                return true;
            }
        }
        if let Some(i) = toward(&items, at.rect, mv, |it| it.zone != at.zone) {
            // Coming from the page, the sidebar is entered at the open page.
            let i = if items[i].in_list && items[i].zone == Zone::Sidebar {
                enter_stop(&items, tab_stop(&items, i))
            } else {
                i
            };
            self.key_focus.set(&items, i);
        }
        true
    }

    fn scroller_at(&self, scope: &FocusScope, zone: Zone, rect: RectF) -> Option<Scroller> {
        let (cx, cy) = (rect.center_x(), rect.center_y());
        match scope.kind {
            ScopeKind::Lyrics => None,
            _ if matches!(zone, Zone::TopBar | Zone::Player) => None,
            ScopeKind::Overlay => (self.show_queue_popover
                && self.queue_popover_rect.contains(cx, cy))
            .then_some(Scroller::Queue),
            ScopeKind::Page if self.minimal_mode => {
                self.minimal_list_rect.contains(cx, cy).then_some(Scroller::Minimal)
            }
            ScopeKind::Page if zone == Zone::Sidebar || cx < self.last_sb_right_x => {
                self.sidebar_nav_rect.contains(cx, cy).then_some(Scroller::Sidebar)
            }
            ScopeKind::Page
                if self.route == PageRoute::LocalMusic
                    && self.local_master_rect.w > 0.0
                    && self.local_master_rect.contains(cx, cy) =>
            {
                Some(Scroller::LocalMaster)
            }
            ScopeKind::Page => Some(Scroller::Page),
        }
    }

    /// Visible part, position, target and end of a scrolling view.
    fn scroll_state(&self, s: Scroller) -> (RectF, f32, f32, f32) {
        match s {
            Scroller::Page => {
                let bottom = if self.last_win_w < Theme::COMPACT_WIDTH { 168.0 } else { 92.0 };
                let view = RectF::new(
                    self.last_sb_right_x,
                    TOP_BAR_GUARD_H,
                    (self.last_win_w - self.last_sb_right_x).max(0.0),
                    (self.last_win_h - TOP_BAR_GUARD_H - bottom).max(80.0),
                );
                (view, self.scroll_y, self.scroll_target_y, self.max_scroll_y)
            }
            Scroller::Sidebar => (
                self.sidebar_nav_rect,
                self.sidebar_scroll_y,
                self.sidebar_scroll_target_y,
                self.sidebar_max_scroll_y,
            ),
            Scroller::LocalMaster => (
                self.local_master_rect,
                self.local_master_scroll_y,
                self.local_master_scroll_target_y,
                self.local_master_max_scroll_y,
            ),
            Scroller::Queue => (
                self.queue_popover_rect,
                self.queue_scroll_y,
                self.queue_scroll_target_y,
                self.queue_max_scroll_y,
            ),
            Scroller::Minimal => (
                self.minimal_list_rect,
                self.minimal_scroll_y,
                self.minimal_scroll_target_y,
                self.minimal_max_scroll_y,
            ),
        }
    }

    /// Returns whether the view has any way to go.
    fn scroll_view_to(&mut self, s: Scroller, to: f32) -> bool {
        let snap = self.settings.reduce_motion;
        let (_, _, before, max) = self.scroll_state(s);
        let to = to.clamp(0.0, max.max(0.0));
        let (pos, target) = match s {
            Scroller::Page => {
                self.page_scrollbar.note_scroll_activity(snap);
                (&mut self.scroll_y, &mut self.scroll_target_y)
            }
            Scroller::Sidebar => (&mut self.sidebar_scroll_y, &mut self.sidebar_scroll_target_y),
            Scroller::LocalMaster => (
                &mut self.local_master_scroll_y,
                &mut self.local_master_scroll_target_y,
            ),
            Scroller::Queue => (&mut self.queue_scroll_y, &mut self.queue_scroll_target_y),
            Scroller::Minimal => (&mut self.minimal_scroll_y, &mut self.minimal_scroll_target_y),
        };
        *target = to;
        if snap {
            *pos = to;
        }
        (to - before).abs() > 0.5
    }

    /// A finger at `(x, y)` moved down by `dy`. The list below follows it without the wheel's glide.
    pub fn on_pan(&mut self, dy: f32, x: f32, y: f32) {
        self.note_user_interaction();
        let scope = self.focus_scope();
        let view = self
            .scroller_at(&scope, Zone::Content, RectF::new(x, y, 0.0, 0.0))
            .filter(|_| !self.settings_own_the_keyboard() && !self.bili_video_stage.open);
        let Some(s) = view else {
            let pointer = std::mem::replace(&mut self.mouse_pos, (x, y));
            self.on_wheel(dy / 84.0);
            self.mouse_pos = pointer;
            return;
        };
        let (_, pos, _, max) = self.scroll_state(s);
        let to = (pos - dy).clamp(0.0, max.max(0.0));
        self.scroll_view_to(s, to);
        *match s {
            Scroller::Page => &mut self.scroll_y,
            Scroller::Sidebar => &mut self.sidebar_scroll_y,
            Scroller::LocalMaster => &mut self.local_master_scroll_y,
            Scroller::Queue => &mut self.queue_scroll_y,
            Scroller::Minimal => &mut self.minimal_scroll_y,
        } = to;
    }

    /// Scrolls when a list has no further row on screen in the direction of an arrow key.
    fn scroll_for_focus(&mut self, scope: &FocusScope, at: &FocusItem, mv: FocusMove) -> bool {
        let from = at.rect;
        let dir = if mv == FocusMove::Down { 1.0 } else { -1.0 };
        if let Some(s) = self.scroller_at(scope, at.zone, from) {
            let (view, _, target, _) = self.scroll_state(s);
            return self.scroll_view_to(s, target + dir * (view.h * 0.4).max(from.h));
        }
        if scope.kind != ScopeKind::Overlay {
            return false;
        }
        // Dialogs and menus scroll what lies under the pointer.
        let before = self.mouse_pos;
        self.mouse_pos = (from.center_x(), from.center_y());
        self.on_wheel(-dir);
        self.mouse_pos = before;
        true
    }

    /// Runs after the regions of a frame are known: finishes waiting moves, keeps the focused
    /// region in view and draws the ring.
    pub(in crate::app_ui) fn draw_key_focus(&mut self, r: &mut D2DRenderer) {
        if !self.key_focus.visible {
            return;
        }
        if self.settings_own_the_keyboard() || self.menu_owns_the_keyboard() {
            // Nothing here may keep asking for frames meanwhile.
            self.key_focus.pending = None;
            self.key_focus.reveal = false;
            return;
        }
        let scope = self.focus_scope();
        if self.key_focus.place != scope.place {
            let items = self.focus_items(&scope);
            self.enter_focus_place(&scope, &items);
        }
        if let Some((mv, since)) = self.key_focus.pending.take() {
            let sideways = matches!(mv, FocusMove::Left | FocusMove::Right);
            let moving = sideways
                || self.scroller_at(&scope, self.key_focus.zone, self.key_focus.rect).is_some_and(|s| {
                    let (_, pos, target, _) = self.scroll_state(s);
                    (pos - target).abs() > 0.5
                });
            let items = self.focus_items(&scope);
            let next = self.key_focus.current(&items).map_or_else(
                || {
                    // It has scrolled away: take the first row past the edge it left by.
                    let from = self.key_focus.rect;
                    toward(&items, from, mv, |it| it.zone == Zone::Content && it.in_list)
                },
                |cur| {
                    let at = items[cur];
                    toward(&items, at.rect, mv, |it| it.zone == at.zone && it.key != at.key)
                },
            );
            if let Some(i) = next {
                self.key_focus.set(&items, i);
            } else if since.elapsed() < PENDING_FOR && (moving || since.elapsed().as_millis() < 60) {
                self.key_focus.pending = Some((mv, since));
            }
        }
        let Some((rect, shape, clip)) = self.locate_key_focus(&scope) else {
            self.key_focus.reveal = false;
            return;
        };
        self.key_focus.rect = rect;
        if self.key_focus.reveal {
            self.reveal_key_focus(&scope, rect);
        }
        if let Some(c) = clip {
            r.push_clip(c);
        }
        let (ring, radius) = shape;
        r.stroke_rounded_rect(ring, radius, Theme::accent().with_alpha(0.95), 2.5);
        if clip.is_some() {
            r.pop_clip();
        }
    }

    /// Region of the focused item in this frame, the ring around it, and what the ring must not
    /// spill over.
    #[allow(clippy::type_complexity)]
    fn locate_key_focus(&self, scope: &FocusScope) -> Option<(RectF, (RectF, f32), Option<RectF>)> {
        let kf = &self.key_focus;
        if kf.key == 0 {
            return None;
        }
        let dist = |r: RectF| {
            (r.center_x() - kf.rect.center_x()).abs() + (r.center_y() - kf.rect.center_y()).abs()
        };
        if scope.kind == ScopeKind::Lyrics {
            let rect = self
                .lyrics_view
                .hit_zones
                .iter()
                .filter(|z| debug_key(&z.action) == kf.key)
                .map(|z| z.rect)
                .min_by(|a, b| dist(*a).total_cmp(&dist(*b)))?;
            return Some((rect, self.focus_ring(rect, None), None));
        }
        let (i, hit) = self
            .hit_regions
            .iter()
            .enumerate()
            .skip(scope.from)
            .filter(|(_, h)| action_key(&h.action) == kf.key)
            .min_by(|a, b| dist(a.1.rect).total_cmp(&dist(b.1.rect)))?;
        let card = match &hit.action {
            UiAction::OpenContainerFromCard {
                card_rect,
                card_radius,
                ..
            } if card_rect.w > 8.0 => Some((*card_rect, *card_radius)),
            _ => None,
        };
        let clip = match self.focus_zone(scope, i, hit.rect) {
            Zone::Content if scope.kind == ScopeKind::Page && !self.minimal_mode => {
                let x = self.last_sb_right_x;
                Some(RectF::new(
                    x,
                    TOP_BAR_GUARD_H - 3.0,
                    self.last_win_w - x,
                    self.last_win_h,
                ))
            }
            Zone::Content if self.minimal_mode && scope.kind == ScopeKind::Page => {
                Some(self.minimal_list_rect.inset(0.0, -3.0))
            }
            _ => None,
        };
        Some((hit.rect, self.focus_ring(hit.rect, card), clip))
    }

    fn focus_ring(&self, rect: RectF, card: Option<(RectF, f32)>) -> (RectF, f32) {
        let (rect, radius, out) = match card {
            Some((r, radius)) => (r, radius, 3.0),
            // Rows lie close together, so theirs stays inside.
            None if rect.w > rect.h * 3.0 && rect.h >= 26.0 => (rect, 9.0, -1.25),
            None if (rect.w - rect.h).abs() < 6.0 && rect.h <= 72.0 => (rect, rect.h * 0.5, 2.5),
            // Buttons are capsules, column headings and the like hardly rounded.
            None if rect.h < 28.0 => (rect, 6.0, 2.5),
            None => (rect, if rect.h <= 44.0 { rect.h * 0.5 } else { 12.0 }, 2.5),
        };
        let ring = rect.inset(-out, -out);
        let win = RectF::new(0.0, 0.0, self.last_win_w, self.last_win_h).inset(2.0, 2.0);
        (intersect_rect(ring, win).unwrap_or(ring), radius + out)
    }

    fn reveal_key_focus(&mut self, scope: &FocusScope, rect: RectF) {
        let Some(s) = self.scroller_at(scope, self.key_focus.zone, rect) else {
            self.key_focus.reveal = false;
            return;
        };
        let (view, pos, target, max) = self.scroll_state(s);
        let (mut y, mut h) = (rect.y, rect.h);
        let row_h = self.key_focus.row_h;
        if h < row_h - 0.5 {
            // The region is cut off at the edge of the view.
            if y <= view.y + 0.5 {
                y = rect.bottom() - row_h;
            }
            h = row_h;
        }
        let pad = 10.0f32.min(view.h * 0.1);
        let delta = reveal_delta(y + pos - target, h, view.y + pad, view.bottom() - pad);
        let to = (target + delta).clamp(0.0, max.max(0.0));
        if (to - target).abs() > 0.5 {
            self.scroll_view_to(s, to);
        } else if (pos - target).abs() <= 0.5 {
            self.key_focus.reveal = false;
        }
    }

    /// Enter or Space on the focused region. Space on a song or card stays play/pause.
    pub(in crate::app_ui) fn activate_key_focus(&mut self, ch: char) -> bool {
        if !self.key_focus.visible
            || !matches!(ch, '\r' | ' ')
            || self.text_field_owns_the_keyboard()
            || self.settings_own_the_keyboard()
            || self.menu_owns_the_keyboard()
        {
            return false;
        }
        let scope = self.focus_scope();
        if scope.place != self.key_focus.place {
            return false;
        }
        let items = self.focus_items(&scope);
        let Some(item) = self.key_focus.current(&items).map(|i| items[i]) else {
            return false;
        };
        if self.key_focus.key == 0 || (ch == ' ' && item.in_list) {
            return false;
        }
        if self.key_focus.held || self.focused_slider().is_some() {
            return true;
        }
        if scope.kind == ScopeKind::Lyrics {
            let act = self
                .lyrics_view
                .hit_zones
                .iter()
                .find(|z| debug_key(&z.action) == item.key)
                .map(|z| z.action.clone());
            if let Some(act) = act {
                self.handle_lyrics_action(act);
            }
            return true;
        }
        let hit = self
            .hit_regions
            .iter()
            .skip(scope.from)
            .find(|h| {
                action_key(&h.action) == item.key && intersect_rect(h.rect, item.rect).is_some()
            })
            .cloned();
        if let Some(h) = hit {
            if matches!(h.action, UiAction::CompactTabPress { .. }) {
                // The tab bar only knows presses.
                let (pointer, focus) = (self.mouse_pos, self.key_focus.clone());
                self.on_mouse_down(h.rect.center_x(), h.rect.center_y());
                self.on_mouse_up(h.rect.center_x(), h.rect.center_y());
                self.mouse_pos = pointer;
                self.key_focus = focus;
            } else {
                self.last_clicked_hit_rect = Some(h.rect);
                self.execute_action(h.action);
                self.last_clicked_hit_rect = None;
            }
        }
        true
    }

    fn focused_slider(&self) -> Option<Slider> {
        let key = self.key_focus.key;
        if self.focus_scope().kind == ScopeKind::Lyrics {
            let zones = &self.lyrics_view.hit_zones;
            return match &zones.iter().find(|z| debug_key(&z.action) == key)?.action {
                LyricsHitAction::ScrubProgressBar(_) => Some(Slider::Progress),
                LyricsHitAction::ScrubVolumeBar(_) => Some(Slider::Volume),
                _ => None,
            };
        }
        match &self.hit_regions.iter().find(|h| action_key(&h.action) == key)?.action {
            UiAction::ScrubMiniPlayerSeek(_) => Some(Slider::Progress),
            UiAction::ScrubPopoverVolume(_) | UiAction::ScrubVerticalVolume(_) => {
                Some(Slider::Volume)
            }
            _ => None,
        }
    }

    /// Left and Right on a focused slider change it instead of moving on.
    fn nudge_focused_slider(&mut self, up: bool) -> bool {
        let sign = if up { 1.0 } else { -1.0 };
        match self.focused_slider() {
            Some(Slider::Progress) => {
                let duration = self.smtc.duration_sec;
                if duration > 0.5 {
                    let to = (self.current_playhead_sec() + 5.0 * sign).clamp(0.0, duration - 0.05);
                    self.execute_action(UiAction::SeekRatio(to / duration));
                }
                true
            }
            Some(Slider::Volume) => {
                let to = self.settings.playback_volume + 0.05 * sign;
                self.execute_action(UiAction::SetVolumeRatio(to));
                true
            }
            None => false,
        }
    }

    /// Opens the menu of the focused song or card, as a right click on it would.
    fn open_focused_menu(&mut self) -> bool {
        if !self.key_focus.visible || self.key_focus.key == 0 {
            return false;
        }
        let rect = self.key_focus.rect;
        let pointer = self.mouse_pos;
        let opened = self.on_right_click(rect.center_x(), rect.center_y());
        self.mouse_pos = pointer;
        self.key_focus.visible = true;
        opened
    }

    /// Tab, arrows, Home/End, PageUp/PageDown and the menu key. Returns whether the key was used.
    pub fn on_focus_key(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        is_repeat: bool,
    ) -> bool {
        if matches!(vk, VK_RETURN | VK_SPACE) {
            // They act when their character arrives, in `activate_key_focus`.
            self.key_focus.held = is_repeat;
            return false;
        }
        if ctrl
            || alt
            || self.recording_global_hotkey.is_some()
            || self.settings_own_the_keyboard()
        {
            return false;
        }
        if self.text_field_owns_the_keyboard() {
            return (vk == VK_TAB || (vk == VK_DOWN && self.search_focused))
                && self.leave_text_field()
                && self.move_key_focus(if shift { FocusMove::Prev } else { FocusMove::Next });
        }
        let mv = match vk {
            VK_TAB if shift => FocusMove::Prev,
            VK_TAB => FocusMove::Next,
            VK_APPS => return self.open_focused_menu(),
            VK_F10 if shift => return self.open_focused_menu(),
            _ if shift => return false,
            VK_UP => FocusMove::Up,
            VK_DOWN => FocusMove::Down,
            VK_LEFT => FocusMove::Left,
            VK_RIGHT => FocusMove::Right,
            VK_HOME => FocusMove::First,
            VK_END => FocusMove::Last,
            VK_PRIOR | VK_NEXT => return self.scroll_by_key(vk),
            _ => return false,
        };
        if self.key_focus.visible
            && matches!(vk, VK_LEFT | VK_RIGHT)
            && self.nudge_focused_slider(vk == VK_RIGHT)
        {
            return true;
        }
        let tab = vk == VK_TAB;
        let in_overlay = self.focus_scope().kind == ScopeKind::Overlay;
        if tab || in_overlay || self.key_focus.visible {
            if matches!(mv, FocusMove::First | FocusMove::Last) && !in_overlay {
                self.scroll_by_key(vk);
            }
            return self.move_key_focus(mv);
        }
        self.scroll_by_key(vk)
    }

    /// The question whether to delete a playlist has only buttons, unlike the other playlist dialogs.
    fn text_field_owns_the_keyboard(&self) -> bool {
        match &self.local_playlist_dialog {
            Some(dialog) => dialog.edits_name(),
            None => self.text_input_active(),
        }
    }

    /// An open context menu highlights its rows itself, see `menu_nav`.
    fn menu_owns_the_keyboard(&self) -> bool {
        self.context_menu.is_some() && !self.has_blocking_modal()
    }

    /// The settings have a keyboard focus of their own, except below a dialog.
    fn settings_own_the_keyboard(&self) -> bool {
        self.settings_window_view
            || (self.show_settings_overlay && !self.settings_overlay_has_child_modal())
    }

    #[cfg(test)]
    pub(in crate::app_ui) fn focused_action(&self) -> Option<&UiAction> {
        let hit = self.hit_regions.iter().find(|h| action_key(&h.action) == self.key_focus.key)?;
        Some(&hit.action)
    }

    pub fn key_focus_visible(&self) -> bool {
        self.key_focus.visible
    }

    /// Hands the keyboard back from a text box, keeping its place in the Tab order.
    fn leave_text_field(&mut self) -> bool {
        let rect = if self.search_focused {
            self.search_focused = false;
            self.search_sel_anchor = None;
            self.search_box_rect
        } else if self.route == PageRoute::LocalMusic && self.local_filter_focused {
            self.local_filter_focused = false;
            self.local_filter_rect
        } else if self.bili_video_stage.open && self.bili_video_stage.danmaku_focused {
            self.bili_video_stage.danmaku_focused = false;
            self.bili_video_stage.danmaku_input_rect
        } else {
            return false;
        };
        self.key_focus.key = 0;
        self.key_focus.rect = RectF::new(rect.x + 12.0, rect.center_y(), 0.0, 0.0);
        self.key_focus.place = self.focus_scope().place;
        true
    }

    /// Scrolls the list in front by an arrow, page or end key.
    fn scroll_by_key(&mut self, vk: u16) -> bool {
        let page = |h: f32| (h * 0.88).max(80.0);
        if self.comments_modal.open {
            let dy = match vk {
                VK_UP => ARROW_SCROLL,
                VK_DOWN => -ARROW_SCROLL,
                VK_PRIOR => page(self.comments_modal.list_rect.h),
                VK_NEXT => -page(self.comments_modal.list_rect.h),
                _ => return false,
            };
            self.comments_modal.scroll_by(dy, self.settings.reduce_motion);
            return true;
        }
        if self.has_blocking_modal() || self.bili_video_stage.open || self.context_menu.is_some() {
            return false;
        }
        if self.show_lyrics_overlay {
            let dy = match vk {
                VK_UP => ARROW_SCROLL,
                VK_DOWN => -ARROW_SCROLL,
                VK_PRIOR => page(self.last_win_h - 168.0),
                VK_NEXT => -page(self.last_win_h - 168.0),
                _ => return false,
            };
            if self.lyrics_view.show_queue {
                self.lyrics_view.on_queue_wheel(dy);
            } else {
                self.lyrics_view.animator.on_user_wheel(dy);
            }
            return true;
        }
        let s = if self.minimal_mode {
            Scroller::Minimal
        } else if self.show_queue_popover {
            Scroller::Queue
        } else if self.route == PageRoute::Visualizer || self.is_any_cover_flow_active() {
            return false;
        } else {
            Scroller::Page
        };
        let (view, _, target, max) = self.scroll_state(s);
        let to = match vk {
            VK_UP => target - ARROW_SCROLL,
            VK_DOWN => target + ARROW_SCROLL,
            VK_PRIOR => target - page(view.h),
            VK_NEXT => target + page(view.h),
            VK_HOME => 0.0,
            VK_END => max,
            _ => return false,
        };
        self.scroll_view_to(s, to);
        true
    }
}

fn is_reachable_in_lyrics(action: &LyricsHitAction) -> bool {
    !matches!(
        action,
        LyricsHitAction::Swallow
            | LyricsHitAction::WinMinimize
            | LyricsHitAction::WinToggleMaximize
            | LyricsHitAction::WinClose
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: u64, rect: RectF, zone: Zone, in_list: bool) -> FocusItem {
        FocusItem {
            key,
            rect,
            zone,
            in_list,
            on_row: false,
            current: false,
        }
    }

    /// Sidebar rows 1-3, a top bar button 4, two shelves of cards under a link each, a play button.
    fn page() -> Vec<FocusItem> {
        let mut v = vec![item(40, RectF::new(600.0, 720.0, 40.0, 40.0), Zone::Player, false)];
        for shelf in 0..2u64 {
            let y = 100.0 + shelf as f32 * 280.0;
            v.push(item(
                10 + shelf,
                RectF::new(260.0, y, 120.0, 28.0),
                Zone::Content,
                false,
            ));
            for c in (0..3u64).rev() {
                v.push(item(
                    20 + shelf * 10 + c,
                    RectF::new(260.0 + c as f32 * 200.0, y + 40.0, 180.0, 220.0),
                    Zone::Content,
                    true,
                ));
            }
        }
        for row in 0..3u64 {
            v.push(item(
                1 + row,
                RectF::new(10.0, 140.0 + row as f32 * 37.0, 220.0, 36.0),
                Zone::Sidebar,
                true,
            ));
        }
        v.push(item(4, RectF::new(260.0, 12.0, 36.0, 36.0), Zone::TopBar, false));
        sort_reading_order(&mut v);
        v
    }

    fn key_at(items: &[FocusItem], key: u64) -> usize {
        items.iter().position(|it| it.key == key).unwrap()
    }

    #[test]
    fn tab_visits_each_list_once_and_goes_round() {
        let mut items = page();
        let mut seen = vec![1];
        let mut i = key_at(&items, 1);
        for _ in 0..6 {
            i = next_stop(&items, i, false);
            seen.push(items[i].key);
        }
        assert_eq!(seen, [1, 4, 10, 20, 11, 30, 40]);
        assert_eq!(items[next_stop(&items, i, false)].key, 1);
        let last_card = key_at(&items, 22);
        assert_eq!(items[next_stop(&items, last_card, true)].key, 10);
        let open_page = key_at(&items, 3);
        items[open_page].current = true;
        assert_eq!(items[next_stop(&items, i, false)].key, 3, "enter at the open page");
    }

    #[test]
    fn arrows_follow_the_layout() {
        let items = page();
        let go = |key: u64, mv| {
            let at = items[key_at(&items, key)];
            toward(&items, at.rect, mv, |it| it.zone == at.zone && it.key != at.key)
                .map(|i| items[i].key)
        };
        assert_eq!(go(20, FocusMove::Right), Some(21));
        assert_eq!(go(22, FocusMove::Right), None);
        assert_eq!(go(21, FocusMove::Left), Some(20));
        assert_eq!(go(10, FocusMove::Down), Some(20));
        assert_eq!(go(22, FocusMove::Down), Some(32), "straight down, past the heading");
        assert_eq!(go(31, FocusMove::Down), None);
        assert_eq!(go(2, FocusMove::Up), Some(1));
    }

    #[test]
    fn keys_ignore_position_but_not_content() {
        let card = |id: &str, y: f32| UiAction::OpenContainerFromCard {
            kind: "albums".into(),
            id: id.into(),
            title_hint: "T".into(),
            artwork_url: None,
            motion_video_url: None,
            card_rect: RectF::new(1.0, y, 2.0, 3.0),
            card_radius: 8.0,
        };
        assert_eq!(action_key(&card("a", 1.0)), action_key(&card("a", 900.5)));
        assert_ne!(action_key(&card("a", 1.0)), action_key(&card("b", 1.0)));
        assert_ne!(
            action_key(&UiAction::JumpQueueIndex(1)),
            action_key(&UiAction::JumpQueueIndex(2))
        );
        // What follows a rectangle still counts.
        let tab = |tab_idx| UiAction::CompactTabPress {
            track: RectF::new(0.0, 0.0, 9.0, 9.0),
            tab_idx,
        };
        assert_ne!(action_key(&tab(0)), action_key(&tab(1)));
    }

    #[test]
    fn reveal_scrolls_no_further_than_needed() {
        assert_eq!(reveal_delta(100.0, 50.0, 60.0, 600.0), 0.0);
        assert_eq!(reveal_delta(20.0, 50.0, 60.0, 600.0), -40.0);
        assert_eq!(reveal_delta(580.0, 50.0, 60.0, 600.0), 30.0);
        assert_eq!(reveal_delta(300.0, 900.0, 60.0, 600.0), 240.0, "too tall: show its top");
    }

    fn ui_with(hits: Vec<(RectF, UiAction)>) -> AppUi {
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = true;
        (ui.last_win_w, ui.last_win_h) = (1200.0, 800.0);
        ui.route = PageRoute::Home;
        draw(&mut ui, hits);
        ui
    }

    fn draw(ui: &mut AppUi, hits: Vec<(RectF, UiAction)>) {
        ui.hit_regions = hits
            .into_iter()
            .map(|(rect, action)| HitRegion { rect, action })
            .collect();
        ui.key_focus.content_end = ui.hit_regions.len();
        ui.key_focus.chrome_start = ui.hit_regions.len();
    }

    fn focused(ui: &AppUi) -> String {
        let hit = ui.hit_regions.iter().find(|h| action_key(&h.action) == ui.key_focus.key);
        hit.map_or_else(String::new, |h| format!("{:?}", h.action))
    }

    #[test]
    fn a_dialog_keeps_the_focus_until_it_closes() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("focus_trap");
        let win = RectF::new(0.0, 0.0, 1200.0, 800.0);
        let page = vec![
            (RectF::new(300.0, 100.0, 80.0, 32.0), UiAction::RefreshPlaylistsManual),
            (RectF::new(400.0, 100.0, 80.0, 32.0), UiAction::ClearRecentSearches),
        ];
        let mut ui = ui_with(page.clone());
        assert!(ui.on_focus_key(VK_TAB, false, false, false, false));
        assert!(ui.on_focus_key(VK_RIGHT, false, false, false, false));
        assert_eq!(focused(&ui), "ClearRecentSearches");

        let mut hits = page.clone();
        hits.push((win, UiAction::CloseContextMenu));
        hits.push((RectF::new(500.0, 300.0, 240.0, 200.0), UiAction::SwallowClick));
        hits.push((RectF::new(510.0, 310.0, 220.0, 32.0), UiAction::TogglePlayPause));
        hits.push((RectF::new(510.0, 344.0, 220.0, 32.0), UiAction::NextTrack));
        draw(&mut ui, hits);
        ui.on_focus_key(VK_DOWN, false, false, false, false);
        assert_eq!(focused(&ui), "TogglePlayPause", "a menu starts at its first entry");
        for want in ["NextTrack", "TogglePlayPause", "NextTrack"] {
            ui.on_focus_key(VK_TAB, false, false, false, false);
            assert_eq!(focused(&ui), want, "Tab stays inside");
        }
        draw(&mut ui, page);
        let scope = ui.focus_scope();
        let items = ui.focus_items(&scope);
        ui.enter_focus_place(&scope, &items);
        assert_eq!(focused(&ui), "ClearRecentSearches", "back where it was");
    }

    #[test]
    fn enter_activates_space_plays_and_a_click_hides_the_ring() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("focus_enter");
        let mut ui = ui_with(vec![
            (RectF::new(300.0, 100.0, 80.0, 32.0), UiAction::ToggleSidebarEdit),
            (
                RectF::new(300.0, 200.0, 800.0, 48.0),
                UiAction::Navigate(PageRoute::ContainerDetail {
                    kind: "local-album".into(),
                    id: "x".into(),
                    title_hint: "X".into(),
                }),
            ),
        ]);
        assert!(!ui.activate_key_focus('\r'), "no ring yet");
        ui.on_focus_key(VK_TAB, false, false, false, false);
        assert!(ui.key_focus.visible);
        ui.on_focus_key(VK_RETURN, false, false, false, false);
        assert!(ui.on_char_input('\r'));
        assert!(ui.sidebar_edit_mode);
        ui.on_focus_key(VK_RETURN, false, false, false, true);
        assert!(ui.on_char_input('\r'));
        assert!(ui.sidebar_edit_mode, "a held key acts once");
        ui.on_focus_key(VK_SPACE, false, false, false, false);
        assert!(ui.on_char_input(' '));
        assert!(!ui.sidebar_edit_mode);

        ui.on_focus_key(VK_DOWN, false, false, false, false);
        assert!(focused(&ui).starts_with("Navigate"));
        assert!(!ui.activate_key_focus(' '), "Space on a row is play/pause");

        ui.on_mouse_down(900.0, 600.0);
        assert!(!ui.key_focus.visible);
        assert!(!ui.activate_key_focus('\r'));
    }

    #[test]
    fn arrows_scroll_the_page_until_the_ring_shows() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("focus_scroll");
        let mut ui = ui_with(vec![(
            RectF::new(300.0, 100.0, 80.0, 32.0),
            UiAction::RefreshPlaylistsManual,
        )]);
        ui.max_scroll_y = 2000.0;
        assert!(ui.on_focus_key(VK_DOWN, false, false, false, false));
        assert_eq!(ui.scroll_target_y, ARROW_SCROLL);
        assert!(!ui.key_focus.visible);
        assert!(ui.on_focus_key(VK_NEXT, false, false, false, false));
        assert!(ui.scroll_target_y > 500.0);
        assert!(ui.on_focus_key(VK_END, false, false, false, false));
        assert_eq!(ui.scroll_target_y, 2000.0);
        assert!(ui.on_focus_key(VK_HOME, false, false, false, false));
        assert_eq!(ui.scroll_target_y, 0.0);
        ui.search_focused = true;
        assert!(!ui.on_focus_key(VK_HOME, false, false, false, false), "the text box owns it");
        ui.search_focused = false;
        ui.close_prompt_open = true;
        ui.on_focus_key(VK_NEXT, false, false, false, false);
        assert_eq!(ui.scroll_target_y, 0.0, "nothing moves behind a question");
    }

    #[test]
    fn arrows_change_a_focused_slider() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("focus_slider");
        let bar = RectF::new(400.0, 740.0, 300.0, 20.0);
        let mut ui = ui_with(vec![
            (RectF::new(300.0, 730.0, 40.0, 40.0), UiAction::TogglePlayPause),
            (bar, UiAction::ScrubPopoverVolume(bar)),
        ]);
        ui.settings.playback_volume = 0.5;
        ui.on_focus_key(VK_TAB, false, false, false, false);
        ui.on_focus_key(VK_RIGHT, false, false, false, false);
        assert_eq!(ui.settings.playback_volume, 0.5, "on the way there it only moves");
        ui.on_focus_key(VK_RIGHT, false, false, false, false);
        assert!((ui.settings.playback_volume - 0.55).abs() < 1e-6);
        ui.on_focus_key(VK_LEFT, false, false, false, true);
        assert!((ui.settings.playback_volume - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_finger_moves_the_page_under_it() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("finger_pan");
        let mut ui = ui_with(Vec::new());
        ui.settings.reduce_motion = false;
        ui.max_scroll_y = 500.0;
        ui.on_pan(-120.0, 600.0, 400.0);
        assert_eq!((ui.scroll_y, ui.scroll_target_y), (120.0, 120.0), "no glide behind it");
        ui.on_pan(300.0, 600.0, 400.0);
        assert_eq!(ui.scroll_y, 0.0);
    }

    #[test]
    fn focus_follows_the_row_and_scrolls_it_into_view() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("focus_reveal");
        let row = |i: usize, scroll: f32| {
            (
                RectF::new(300.0, 200.0 + i as f32 * 56.0 - scroll, 800.0, 56.0),
                UiAction::PlayHistoryTrackList {
                    tab: PlayHistoryTab::default(),
                    index: i,
                },
            )
        };
        let hits = |scroll: f32| -> Vec<_> {
            (0..40)
                .map(|i| row(i, scroll))
                .filter(|(r, _)| r.bottom() > 0.0 && r.y < 800.0)
                .collect()
        };
        let mut ui = ui_with(hits(0.0));
        ui.max_scroll_y = 1700.0;
        ui.on_focus_key(VK_TAB, false, false, false, false);
        for _ in 0..25 {
            ui.on_focus_key(VK_DOWN, false, false, false, false);
            // What the end of a frame does.
            let scope = ui.focus_scope();
            for _ in 0..3 {
                let now = hits(ui.scroll_y);
                draw(&mut ui, now);
                let (rect, ..) = ui.locate_key_focus(&scope).expect("the row stays on screen");
                ui.key_focus.rect = rect;
                ui.reveal_key_focus(&scope, rect);
            }
            assert!(ui.key_focus.rect.y >= TOP_BAR_GUARD_H);
            assert!(ui.key_focus.rect.bottom() <= 800.0 - 92.0);
            assert!(!ui.key_focus.is_waiting(), "settled");
        }
        assert!(focused(&ui).contains("index: 25"), "{}", focused(&ui));
    }
}
