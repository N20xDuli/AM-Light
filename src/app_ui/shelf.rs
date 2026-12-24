//! Shelves of the Home, New and Radio pages: which cards they hold, how the cards are laid out,
//! and how far each shelf is scrolled sideways.
use super::*;

/// A freely scrolled shelf lines up with a card again after this long without input.
const SNAP_AFTER_SEC: f32 = 0.14;
/// Sideways travel of one wheel notch reported in fractions (touchpads).
const FREE_NOTCH_DIP: f32 = 110.0;
/// Fade from the loading placeholders to the content.
const REVEAL_SEC: f32 = 0.24;

/// One card, whichever backend it came from.
#[derive(Clone, Copy)]
pub(in crate::app_ui) struct ShelfCard<'a> {
    pub id: &'a str,
    /// Kind that opens or plays the item.
    pub kind: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub badge: &'a str,
    pub art: &'a str,
    pub motion: Option<&'a str>,
    pub motion_tall: Option<&'a str>,
    pub track: Option<&'a AgentTrackInput>,
    pub artist: bool,
    pub station: bool,
    /// An editorial song has no track data of its own: play it from what the card shows.
    pub bare_song: bool,
}

impl<'a> ShelfCard<'a> {
    pub fn from_media(it: &'a MediaCardItem) -> Self {
        Self {
            id: &it.id,
            kind: &it.kind,
            title: &it.title,
            subtitle: &it.subtitle,
            badge: it.badge.as_deref().unwrap_or(""),
            art: it.artwork_url.as_deref().unwrap_or(""),
            motion: None,
            motion_tall: None,
            track: it.track_input.as_ref(),
            artist: is_artist_media_kind(&it.kind),
            station: is_station_kind(&it.kind),
            bare_song: false,
        }
    }

    fn art_owned(&self) -> Option<String> {
        (!self.art.is_empty()).then(|| self.art.to_string())
    }

    /// Plays on a click instead of opening a page.
    pub fn is_direct(&self) -> bool {
        is_direct_song_kind(self.kind)
            || matches!(
                self.kind,
                "stations" | "ne-station" | "qq-radio" | "kg-fm" | "bili-radio" | "sp-radio"
            )
    }

    fn is_song(&self) -> bool {
        self.track.is_some() || (self.bare_song && is_direct_song_kind(self.kind))
    }

    /// The song behind the card, if it is one.
    pub fn as_track(&self) -> Option<AgentTrackInput> {
        if let Some(tr) = self.track {
            return Some(tr.clone());
        }
        self.is_song().then(|| AgentTrackInput {
            id: self.id.to_string(),
            catalog_id: (self.kind == "songs").then(|| self.id.to_string()),
            kind: Some(self.kind.to_string()),
            name: self.title.to_string(),
            artist_name: self.subtitle.to_string(),
            artwork_url: self.art_owned(),
            ..Default::default()
        })
    }

    pub fn play_action(&self) -> UiAction {
        // Apple Music looks a song up by its id, which also brings its length and album.
        let by_id = self.track.is_none() && self.kind == "songs";
        match self.as_track().filter(|_| !by_id) {
            Some(tr) => UiAction::PlaySingleTrack(tr),
            None => UiAction::PlayContainer {
                kind: if self.kind.is_empty() { "songs" } else { self.kind }.to_string(),
                id: self.id.to_string(),
                shuffle: false,
            },
        }
    }

    /// What a click on the card does. `cover` is where the cover flies from when a page opens.
    pub fn open_action(&self, cover: RectF, radius: f32, motion: Option<&str>) -> UiAction {
        if self.is_direct() {
            return self.play_action();
        }
        UiAction::OpenContainerFromCard {
            kind: self.kind.to_string(),
            id: self.id.to_string(),
            title_hint: self.title.to_string(),
            artwork_url: self.art_owned(),
            motion_video_url: motion.map(str::to_string),
            card_rect: cover,
            card_radius: radius,
        }
    }

    /// The "•••" menu. Stations have none.
    pub fn menu_action(&self, anchor: RectF) -> Option<UiAction> {
        if let Some(track) = self.as_track() {
            return Some(UiAction::OpenTrackContextMenu { track, anchor });
        }
        if self.station || self.id.is_empty() || self.is_direct() {
            return None;
        }
        Some(UiAction::OpenPlaylistCardContextMenu {
            card: MediaCardItem {
                id: self.id.to_string(),
                kind: self.kind.to_string(),
                title: self.title.to_string(),
                subtitle: self.subtitle.to_string(),
                artwork_url: self.art_owned(),
                ..Default::default()
            },
            anchor,
        })
    }

    pub fn has_menu(&self) -> bool {
        self.is_song() || !(self.station || self.id.is_empty() || self.is_direct())
    }
}

/// The cards of a shelf, borrowed from the page data.
#[derive(Clone, Copy)]
pub(in crate::app_ui) enum ShelfItems<'a> {
    Cards(&'a [PlatformCard]),
    Editorial(&'a [am_api::EditorialItem]),
    Tracks(&'a [AgentTrackInput]),
}

impl<'a> ShelfItems<'a> {
    pub fn len(&self) -> usize {
        match self {
            Self::Cards(v) => v.len(),
            Self::Editorial(v) => v.len(),
            Self::Tracks(v) => v.len(),
        }
    }

    pub fn get(&self, i: usize) -> ShelfCard<'a> {
        match self {
            Self::Cards(v) => {
                let it = &v[i];
                ShelfCard {
                    id: &it.id,
                    kind: &it.kind,
                    title: &it.title,
                    subtitle: &it.subtitle,
                    badge: it.badge.as_deref().unwrap_or(""),
                    art: it.artwork_url.as_deref().unwrap_or(""),
                    motion: it.motion_video_url.as_deref(),
                    motion_tall: it.motion_tall_video_url.as_deref(),
                    track: it.track_input.as_ref(),
                    artist: is_artist_media_kind(&it.kind),
                    station: is_station_kind(&it.kind),
                    bare_song: false,
                }
            }
            Self::Editorial(v) => {
                let it = &v[i];
                ShelfCard {
                    id: &it.id,
                    kind: &it.play_kind,
                    title: &it.title,
                    subtitle: &it.subtitle,
                    badge: &it.badge,
                    art: &it.artwork_url,
                    motion: it.motion_video_url.as_deref(),
                    motion_tall: it.motion_tall_video_url.as_deref(),
                    track: None,
                    artist: is_artist_media_kind(&it.play_kind) || is_artist_media_kind(&it.kind),
                    station: is_station_kind(&it.play_kind) || is_station_kind(&it.kind),
                    bare_song: true,
                }
            }
            Self::Tracks(v) => {
                let tr = &v[i];
                ShelfCard {
                    id: &tr.id,
                    kind: tr.kind.as_deref().unwrap_or("songs"),
                    title: &tr.name,
                    subtitle: &tr.artist_name,
                    badge: "",
                    art: tr.artwork_url.as_deref().unwrap_or(""),
                    motion: None,
                    motion_tall: None,
                    track: Some(tr),
                    artist: false,
                    station: false,
                    bare_song: false,
                }
            }
        }
    }
}

fn is_station_kind(kind: &str) -> bool {
    matches!(
        kind,
        "station" | "stations" | "ne-station" | "qq-radio" | "kg-fm" | "bili-radio" | "sp-radio" | "bili-channel"
    )
}

/// Column and row layout of one shelf. The columns always fill the page width exactly, so the
/// last one ends on the right margin and further cards peek into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app_ui) struct ShelfGrid {
    /// Columns that fit next to each other.
    pub cols: usize,
    pub rows: usize,
    /// All columns, including those scrolled out of view.
    pub total_cols: usize,
    pub card_w: f32,
    pub card_h: f32,
    pub gap: f32,
    pub row_gap: f32,
    by_column: bool,
}

/// Space above the cover of a "new" feature card for its three lines of text.
pub(in crate::app_ui) const FEATURE_TEXT_H: f32 = 62.0;

impl ShelfGrid {
    /// `expanded` shows every card in rows below each other instead of scrolling sideways.
    pub fn new(layout: HomeSectionLayout, w: f32, n: usize, max_rows: usize, expanded: bool) -> Self {
        let fit = |min_w: f32, gap: f32, lo: f32, hi: f32| {
            (((w + gap) / (min_w + gap)).floor().clamp(lo, hi) as usize, gap)
        };
        let (cols, gap) = match layout {
            HomeSectionLayout::HomeTopPicks => {
                (if w >= 1220.0 { 4 } else if w >= 720.0 { 3 } else { 2 }, 18.0)
            }
            HomeSectionLayout::NewFeatureHero => {
                (if w >= 1480.0 { 3 } else if w >= 660.0 { 2 } else { 1 }, 20.0)
            }
            HomeSectionLayout::HeroFlowcase => {
                (if w >= 1180.0 { 3 } else if w >= 680.0 { 2 } else { 1 }, 18.0)
            }
            HomeSectionLayout::QuickActionGrid => {
                (if w >= 1180.0 { 4 } else if w >= 720.0 { 3 } else { 2 }, 14.0)
            }
            HomeSectionLayout::TrackGrid => fit(306.0, 14.0, 1.0, 3.0),
            HomeSectionLayout::RankedTracks => (1, 0.0),
            HomeSectionLayout::CircularArtists => fit(150.0, 18.0, 3.0, 7.0),
            HomeSectionLayout::SquareShelf | HomeSectionLayout::RadioStationRow => {
                fit(170.0, 18.0, 2.0, 6.0)
            }
        };
        let card_w = (w - gap * (cols - 1) as f32) / cols as f32;
        let (card_h, row_gap) = match layout {
            HomeSectionLayout::HomeTopPicks => ((card_w * 1.28).clamp(245.0, 415.0), 16.0),
            HomeSectionLayout::NewFeatureHero => {
                (FEATURE_TEXT_H + (card_w * 0.5625).clamp(165.0, 300.0), 18.0)
            }
            HomeSectionLayout::HeroFlowcase => ((card_w * 0.62).clamp(180.0, 290.0), 16.0),
            HomeSectionLayout::QuickActionGrid => (66.0, 12.0),
            HomeSectionLayout::TrackGrid => (58.0, 4.0),
            HomeSectionLayout::RankedTracks => (54.0, 0.0),
            _ => (card_w + 48.0, 14.0),
        };
        let all_rows = n.div_ceil(cols);
        let rows = if expanded { all_rows } else { all_rows.min(max_rows.max(1)) };
        let scrolls = !expanded && n > cols * rows;
        Self {
            cols,
            rows,
            total_cols: if scrolls { n.div_ceil(rows) } else { cols },
            card_w,
            card_h,
            gap,
            row_gap,
            // Songs read downwards. So does anything that scrolls: a new page then goes on where
            // the last one ended.
            by_column: scrolls || (layout == HomeSectionLayout::TrackGrid && !expanded),
        }
    }

    pub fn pitch(&self) -> f32 {
        self.card_w + self.gap
    }

    pub fn height(&self) -> f32 {
        self.rows as f32 * (self.card_h + self.row_gap) - if self.rows > 0 { self.row_gap } else { 0.0 }
    }

    pub fn scrolls(&self) -> bool {
        self.total_cols > self.cols
    }

    /// Column and row of card `i`.
    pub fn cell(&self, i: usize) -> (usize, usize) {
        if self.by_column {
            (i / self.rows.max(1), i % self.rows.max(1))
        } else {
            (i % self.cols, i / self.cols)
        }
    }

    /// Card `i` relative to the top left corner of the shelf, before scrolling.
    pub fn rect(&self, i: usize) -> RectF {
        let (col, row) = self.cell(i);
        RectF::new(
            col as f32 * self.pitch(),
            row as f32 * (self.card_h + self.row_gap),
            self.card_w,
            self.card_h,
        )
    }
}

/// Where a shelf that can scroll was drawn in the last frame.
#[derive(Clone, Copy)]
struct ShelfView {
    key: u64,
    /// Full width of the content area: the wheel also works on the margins.
    band: RectF,
    pitch: f32,
    cols: usize,
    max: f32,
}

struct ShelfMotion {
    page: u8,
    pitch: f32,
    spring: lyrics::Spring1D,
    /// Follows a touchpad, not a page step.
    free: bool,
    snap_in: Option<f32>,
}

impl ShelfMotion {
    fn new(page: u8, pitch: f32) -> Self {
        Self {
            page,
            pitch,
            spring: lyrics::Spring1D::new(0.0, 1.0, 1.0, 1.0),
            free: false,
            snap_in: None,
        }
    }

    /// Both springs are critically damped and keep the current speed.
    fn aim(&mut self, target: f32, free: bool) {
        self.spring.target = target;
        self.free = free;
        let omega: f32 = if free { 32.0 } else { 14.5 };
        self.spring.stiffness = omega * omega;
        self.spring.damping = 2.0 * omega;
        self.snap_in = free.then_some(SNAP_AFTER_SEC);
    }

    fn is_moving(&self) -> bool {
        self.snap_in.is_some() || self.spring.value != self.spring.target || self.spring.velocity != 0.0
    }

    fn step(&mut self, dt: f32, anim_dt: f32, reduce_motion: bool) {
        if let Some(left) = self.snap_in {
            if left > dt {
                self.snap_in = Some(left - dt);
            } else {
                self.aim((self.spring.target / self.pitch).round() * self.pitch, false);
            }
        }
        if reduce_motion {
            self.spring.snap(self.spring.target);
            return;
        }
        self.spring.step(if self.free { dt } else { anim_dt });
        if (self.spring.value - self.spring.target).abs() < 0.15 && self.spring.velocity.abs() < 3.0 {
            self.spring.snap(self.spring.target);
        }
    }
}

/// Scroll state of all shelves, plus the fade from the loading placeholders to the content.
pub(in crate::app_ui) struct Shelves {
    /// Content area of the last frame.
    pub area: RectF,
    page: u8,
    views: Vec<ShelfView>,
    /// Only shelves that are not at their start.
    moved: HashMap<u64, ShelfMotion>,
    /// Shelves that are just opening (towards 1) or closing (towards 0).
    folds: HashMap<u64, lyrics::Spring1D>,
    loading_route: Option<PageRoute>,
    reveal_t: f32,
    /// Spectrum icons on cards, for the partial repaint of a settled Home page.
    pub bars: Vec<RectF>,
}

impl Default for Shelves {
    fn default() -> Self {
        Self {
            area: RectF::default(),
            page: 0,
            views: Vec::new(),
            moved: HashMap::new(),
            folds: HashMap::new(),
            loading_route: None,
            reveal_t: 1.0,
            bars: Vec::new(),
        }
    }
}

fn shelf_page(route: &PageRoute) -> u8 {
    match route {
        PageRoute::Home => 1,
        PageRoute::Browse => 2,
        PageRoute::Radio => 3,
        _ => 0,
    }
}

impl Shelves {
    /// Call before a page is drawn. `loading` is whether it shows placeholders this time.
    pub fn begin_frame(&mut self, route: &PageRoute, area: RectF, loading: bool) {
        self.area = area;
        self.page = shelf_page(route);
        self.views.clear();
        self.bars.clear();
        if loading {
            if self.loading_route.as_ref() != Some(route) {
                self.loading_route = Some(route.clone());
            }
            self.reveal_t = 1.0;
        } else if self.loading_route.take().is_some_and(|r| r == *route) {
            self.reveal(false);
        }
    }

    pub fn key(&self, id: &str, index: usize) -> u64 {
        fnv1a_hover_key("shelf", id) ^ ((index as u64) << 48) ^ ((self.page as u64) << 60)
    }

    /// Registers a shelf for wheel and paging. Returns how far it is scrolled.
    pub fn place(&mut self, key: u64, band: RectF, grid: &ShelfGrid) -> f32 {
        if !grid.scrolls() {
            self.moved.remove(&key);
            return 0.0;
        }
        let pitch = grid.pitch();
        let max = (grid.total_cols - grid.cols) as f32 * pitch;
        self.views.push(ShelfView {
            key,
            band,
            pitch,
            cols: grid.cols,
            max,
        });
        let Some(m) = self.moved.get_mut(&key) else {
            return 0.0;
        };
        if m.pitch != pitch {
            // The window changed size: keep the same card at the left margin.
            let k = pitch / m.pitch.max(1.0);
            m.spring.value *= k;
            m.spring.target *= k;
            m.spring.velocity *= k;
            m.pitch = pitch;
        }
        if m.spring.target > max {
            m.spring.snap(max);
        }
        m.spring.value.clamp(0.0, max)
    }

    pub fn speed(&self, key: u64) -> f32 {
        self.moved.get(&key).map_or(0.0, |m| m.spring.velocity.abs())
    }

    /// Where the shelf is heading: (more cards to the left, more cards to the right).
    pub fn can_page(&self, key: u64) -> (bool, bool) {
        let target = self.moved.get(&key).map_or(0.0, |m| m.spring.target);
        let max = self.views.iter().find(|v| v.key == key).map_or(0.0, |v| v.max);
        (target > 1.0, target < max - 1.0)
    }

    /// Moves on by as many whole cards as are in view.
    pub fn page_by(&mut self, key: u64, forward: bool) {
        let Some(v) = self.views.iter().copied().find(|v| v.key == key) else {
            return;
        };
        let step = v.cols as f32 * if forward { 1.0 } else { -1.0 };
        self.glide(v, step);
    }

    fn glide(&mut self, v: ShelfView, cards: f32) {
        let page = self.page;
        let m = self.moved.entry(v.key).or_insert_with(|| ShelfMotion::new(page, v.pitch));
        let to = ((m.spring.target / v.pitch).round() + cards) * v.pitch;
        m.aim(to.clamp(0.0, v.max), false);
    }

    /// Positive `notches` move towards the end. `false` when there is no shelf at the point.
    pub fn wheel(&mut self, notches: f32, x: f32, y: f32) -> bool {
        let Some(v) = self.views.iter().rev().copied().find(|v| v.band.contains(x, y)) else {
            return false;
        };
        if notches.abs() >= 0.99 {
            self.glide(v, notches.round());
        } else {
            let page = self.page;
            let m = self.moved.entry(v.key).or_insert_with(|| ShelfMotion::new(page, v.pitch));
            let to = (m.spring.target + notches * FREE_NOTCH_DIP).clamp(0.0, v.max);
            m.aim(to, true);
        }
        true
    }

    pub fn step(&mut self, dt: f32, anim_dt: f32, reduce_motion: bool) {
        for m in self.moved.values_mut() {
            m.step(dt, anim_dt, reduce_motion);
        }
        self.moved.retain(|_, m| m.is_moving() || m.spring.value != 0.0);
        self.folds.retain(|_, s| {
            s.step(anim_dt);
            !reduce_motion && ((s.value - s.target).abs() > 0.0015 || s.velocity.abs() > 0.02)
        });
        if self.reveal_t < 1.0 {
            self.reveal_t = if reduce_motion {
                1.0
            } else {
                (self.reveal_t + anim_dt / REVEAL_SEC).min(1.0)
            };
        }
    }

    pub fn is_animating(&self) -> bool {
        self.is_revealing()
            || !self.folds.is_empty()
            || self.moved.values().any(ShelfMotion::is_moving)
    }

    /// Fades the content in anew, after switching what the page shows.
    pub fn reveal(&mut self, reduce_motion: bool) {
        self.reveal_t = if reduce_motion { 1.0 } else { 0.0 };
    }

    pub fn is_revealing(&self) -> bool {
        self.reveal_t < 1.0
    }

    pub fn reveal_alpha(&self) -> f32 {
        let t = self.reveal_t;
        t * t * (3.0 - 2.0 * t)
    }

    /// Changes with every shelf position and height.
    pub fn fingerprint(&self) -> u64 {
        let folds = self.folds.iter().map(|(k, s)| (!k, s.value));
        self.moved
            .iter()
            .map(|(k, m)| (*k, m.spring.value))
            .chain(folds)
            .fold(0, |acc, (k, v)| {
                acc ^ k.rotate_left(v.to_bits() % 63) ^ ((v.to_bits() as u64) << 16)
            })
    }

    /// Glides a shelf open or shut from where it is.
    pub fn fold(&mut self, id: &str, open: bool) {
        let from = if open { 0.0 } else { 1.0 };
        let s = self
            .folds
            .entry(fnv1a_hover_key("fold", id))
            .or_insert(lyrics::Spring1D::new(from, 1.0, 260.0, 32.3));
        s.target = 1.0 - from;
    }

    /// How far a shelf is open, while that changes.
    pub fn open_part(&self, id: &str) -> Option<f32> {
        self.folds
            .get(&fnv1a_hover_key("fold", id))
            .map(|s| s.value.clamp(0.0, 1.0))
    }

    /// A page opened anew starts with its shelves at the first card.
    pub fn forget(&mut self, route: &PageRoute) {
        let page = shelf_page(route);
        self.moved.retain(|_, m| m.page != page);
    }

    pub fn clear(&mut self) {
        self.moved.clear();
        self.folds.clear();
        self.views.clear();
    }
}

impl AppUi {
    /// Sideways wheel or touchpad input at a point. Positive `delta_notches` moves towards the end,
    /// fractions follow the fingers and then line up with a card. `true` when a shelf took it.
    pub fn shelf_wheel(&mut self, delta_notches: f32, x: f32, y: f32) -> bool {
        if !delta_notches.is_finite()
            || delta_notches == 0.0
            || y < TOP_BAR_GUARD_H
            || self.show_lyrics_overlay
            || self.minimal_mode
            || self.last_win_w < Theme::COMPACT_WIDTH
            || self.bili_video_stage.open
            || self.has_blocking_secondary_overlay()
            || !self.shelves.wheel(delta_notches, x, y)
        {
            return false;
        }
        self.note_user_interaction();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(w: f32, n: usize, rows: usize) -> ShelfGrid {
        ShelfGrid::new(HomeSectionLayout::SquareShelf, w, n, rows, false)
    }

    #[test]
    fn columns_fill_the_page_exactly() {
        for layout in [
            HomeSectionLayout::HomeTopPicks,
            HomeSectionLayout::NewFeatureHero,
            HomeSectionLayout::HeroFlowcase,
            HomeSectionLayout::TrackGrid,
            HomeSectionLayout::SquareShelf,
            HomeSectionLayout::CircularArtists,
            HomeSectionLayout::QuickActionGrid,
        ] {
            for w in [300.0, 552.0, 716.0, 1016.0, 1180.0, 1432.0] {
                let g = ShelfGrid::new(layout, w, 40, 2, false);
                let right = (g.cols - 1) as f32 * g.pitch() + g.card_w;
                assert!((right - w).abs() < 0.01, "{layout:?} at {w}: ends at {right}");
                assert!(g.card_w > 60.0, "{layout:?} at {w}: {}", g.card_w);
                // Every card has its own cell, and the last page is full.
                assert!(g.total_cols * g.rows >= 40 && (g.total_cols - 1) * g.rows < 40);
                assert_eq!(g.cell(39), (39 / g.rows, 39 % g.rows));
            }
        }
    }

    #[test]
    fn a_shelf_scrolls_only_when_cards_are_left_over() {
        assert!(!square(1016.0, 5, 1).scrolls());
        assert!(square(1016.0, 6, 1).scrolls());
        assert!(!square(1016.0, 10, 2).scrolls());
        // Short shelves read left to right, scrolling ones downwards.
        assert_eq!(square(1016.0, 10, 2).cell(1), (1, 0));
        assert_eq!(square(1016.0, 11, 2).cell(1), (0, 1));
        let all = ShelfGrid::new(HomeSectionLayout::SquareShelf, 1016.0, 11, 1, true);
        assert!(!all.scrolls() && all.rows == 3);
    }

    fn placed(n: usize) -> (Shelves, u64, ShelfGrid) {
        let mut s = Shelves::default();
        let grid = square(1016.0, n, 1);
        let area = RectF::new(264.0, 0.0, 1080.0, 800.0);
        s.begin_frame(&PageRoute::Home, area, false);
        let key = s.key("recent", 1);
        s.place(key, RectF::new(264.0, 100.0, 1080.0, 230.0), &grid);
        (s, key, grid)
    }

    fn settle(s: &mut Shelves, dt: f32) -> usize {
        for frame in 0..2000 {
            if !s.is_animating() {
                return frame;
            }
            s.step(dt, dt, false);
        }
        panic!("never settles");
    }

    #[test]
    fn paging_moves_by_whole_cards_and_stops_at_the_ends() {
        for hz in [30.0, 60.0, 144.0, 240.0] {
            let (mut s, key, grid) = placed(12);
            let band = RectF::new(264.0, 100.0, 1080.0, 230.0);
            assert_eq!(s.can_page(key), (false, true));
            s.page_by(key, true);
            let frames = settle(&mut s, 1.0 / hz);
            assert!((0.2..0.9).contains(&(frames as f32 / hz)), "{frames} frames at {hz} Hz");
            assert_eq!(s.place(key, band, &grid), 5.0 * grid.pitch());
            assert_eq!(s.can_page(key), (true, true));
            s.page_by(key, true);
            settle(&mut s, 1.0 / hz);
            assert_eq!(s.place(key, band, &grid), 7.0 * grid.pitch());
            assert_eq!(s.can_page(key), (true, false));
            // A second click while still moving adds up.
            s.page_by(key, false);
            s.step(1.0 / hz, 1.0 / hz, false);
            s.page_by(key, false);
            settle(&mut s, 1.0 / hz);
            assert_eq!(s.place(key, band, &grid), 0.0);
            assert!(s.moved.is_empty(), "a shelf at its start keeps no state");
        }
    }

    #[test]
    fn a_touchpad_scrolls_freely_and_then_lines_up_with_a_card() {
        let (mut s, key, grid) = placed(12);
        assert!(!s.wheel(1.0, 400.0, 600.0), "no shelf there");
        for _ in 0..12 {
            assert!(s.wheel(0.2, 400.0, 200.0));
            s.step(1.0 / 60.0, 1.0 / 60.0, false);
        }
        let band = RectF::new(264.0, 100.0, 1080.0, 230.0);
        let mid = s.place(key, band, &grid);
        assert!(mid > 80.0 && mid < 270.0, "{mid}");
        settle(&mut s, 1.0 / 60.0);
        let rest = s.place(key, band, &grid) / grid.pitch();
        assert!((rest - rest.round()).abs() < 1e-3 && rest >= 1.0, "{rest}");
    }

    #[test]
    fn position_survives_a_resize_and_is_forgotten_on_a_new_visit() {
        let (mut s, key, grid) = placed(20);
        s.page_by(key, true);
        settle(&mut s, 1.0 / 60.0);
        let wide = square(1400.0, 20, 1);
        let area = RectF::new(264.0, 0.0, 1464.0, 800.0);
        s.begin_frame(&PageRoute::Home, area, false);
        assert!((s.place(key, area, &wide) - 5.0 * wide.pitch()).abs() < 0.01);
        assert_ne!(s.fingerprint(), 0);
        s.forget(&PageRoute::Browse);
        assert!(!s.moved.is_empty());
        s.forget(&PageRoute::Home);
        assert!(s.moved.is_empty() && s.fingerprint() == 0);
        let _ = grid;
    }

    #[test]
    fn a_shelf_opens_and_closes_smoothly() {
        for hz in [60.0, 144.0] {
            let mut s = Shelves::default();
            assert_eq!(s.open_part("a"), None);
            s.fold("a", true);
            let mut last = 0.0;
            for _ in 0..6 {
                s.step(1.0 / hz, 1.0 / hz, false);
                let t = s.open_part("a").expect("still opening");
                assert!(t > last && t < 1.0);
                last = t;
            }
            // Turning round midway goes on from there.
            s.fold("a", false);
            assert_eq!(s.open_part("a"), Some(last));
            assert!(settle(&mut s, 1.0 / hz) as f32 / hz < 0.8);
            assert_eq!(s.open_part("a"), None);
        }
        let mut s = Shelves::default();
        s.fold("a", true);
        s.step(0.016, 0.016, true);
        assert!(!s.is_animating(), "reduce motion shows it at once");
    }

    #[test]
    fn content_fades_in_only_where_placeholders_were() {
        let mut s = Shelves::default();
        let area = RectF::new(0.0, 0.0, 800.0, 600.0);
        s.begin_frame(&PageRoute::Home, area, false);
        assert!(!s.is_revealing());
        s.begin_frame(&PageRoute::Home, area, true);
        s.begin_frame(&PageRoute::Browse, area, false);
        assert!(!s.is_revealing(), "another page has its own transition");
        s.begin_frame(&PageRoute::Home, area, true);
        s.begin_frame(&PageRoute::Home, area, false);
        assert!(s.is_revealing() && s.reveal_alpha() == 0.0);
        settle(&mut s, 1.0 / 60.0);
        assert_eq!(s.reveal_alpha(), 1.0);
        s.begin_frame(&PageRoute::Home, area, true);
        s.begin_frame(&PageRoute::Home, area, false);
        s.step(0.016, 0.016, true);
        assert!(!s.is_revealing(), "reduce motion shows it at once");
    }
}
