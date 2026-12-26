//! Shared motion: wheel and touchpad scrolling, overscroll, page crossfades and menus that are
//! turned round half way.
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

/// Response of a scroll that follows wheel notches, keys or the scrollbar.
pub(in crate::app_ui) const SCROLL_OMEGA: f32 = 21.5;
/// A touchpad already sends a smooth stream; this only bridges the gaps between its messages.
const TOUCHPAD_OMEGA: f32 = 80.0;
/// Travel of one line of a wheel notch. Windows' default of three lines makes 84 DIP.
const NOTCH_LINE_DIP: f32 = 28.0;
/// Travel of one line of a touchpad or high-resolution wheel, as in Edge and Explorer.
const TOUCHPAD_LINE_DIP: f32 = 100.0 / 3.0;
/// `WHEEL_PAGESCROLL`: one notch moves a page.
const LINES_ARE_PAGES: u32 = u32::MAX;
/// Pause after which the next message starts a new gesture.
const GESTURE_GAP_SEC: f32 = 0.4;

static WHEEL_LINES: AtomicU32 = AtomicU32::new(3);

/// Reads "lines to scroll at a time" from the mouse settings of Windows.
pub(in crate::app_ui) fn refresh_wheel_lines() {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut lines = 3u32;
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_ok() {
        WHEEL_LINES.store(lines, Ordering::Relaxed);
    }
}

/// "Animation effects" in the accessibility settings of Windows.
pub(in crate::app_ui) fn windows_animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut on = windows::core::BOOL(1);
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || on.as_bool()
}

/// Whether a scroll still moves. Everything that reports scrolling uses this, so the last frame
/// is always the one that lands on the target.
#[inline]
pub(in crate::app_ui) fn scroll_is_moving(pos: f32, vel: f32, target: f32) -> bool {
    (pos - target).abs() >= 0.12 || vel.abs() >= 0.8
}

/// Critically damped spring in closed form: the same path at every refresh rate, no overshoot
/// from rest, and the speed is kept when the target moves.
fn step_spring(pos: &mut f32, vel: &mut f32, target: f32, dt_sec: f32, omega: f32) {
    let dt = dt_sec.clamp(0.0, 0.1);
    let from = *pos - target;
    let pull = *vel + omega * from;
    let decay = (-omega * dt).exp();
    *pos = target + (from + pull * dt) * decay;
    *vel = (*vel - omega * pull * dt) * decay;
}

/// [`step_spring`] that comes to rest within a fraction of a pixel.
pub(in crate::app_ui) fn step_scroll(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    dt_sec: f32,
    omega: f32,
) {
    if scroll_is_moving(*pos, *vel, target) {
        step_spring(pos, vel, target, dt_sec, omega);
    }
    if !scroll_is_moving(*pos, *vel, target) {
        *pos = target;
        *vel = 0.0;
    }
}

/// Puts a scroll target on the pixel grid, so text and hairlines rest as crisp as at the top.
pub(in crate::app_ui) fn rest_on_pixel(target: f32, max: f32, scale: f32) -> f32 {
    let scale = scale.max(0.5);
    let snapped = (target * scale).round() / scale;
    // A target past the end stays as it is: the page may not be laid out yet.
    if snapped > max && target <= max {
        ((max * scale).floor() / scale).max(0.0)
    } else {
        snapped.max(0.0)
    }
}

/// Turns wheel messages into scroll distances.
#[derive(Debug)]
pub(in crate::app_ui) struct WheelState {
    last_at: Option<Instant>,
    streak: f32,
    /// The current gesture comes from a touchpad or a high-resolution wheel.
    precise: bool,
    /// Notches collected for things that move in whole steps.
    steps: f32,
    /// Whether this gesture belongs to a box within the page instead of the page.
    in_box: Option<bool>,
}

impl Default for WheelState {
    fn default() -> Self {
        Self {
            last_at: None,
            streak: 1.0,
            precise: false,
            steps: 0.0,
            in_box: None,
        }
    }
}

impl WheelState {
    /// Takes note of the next message. Call once for each, before [`Self::travel`].
    pub fn note(&mut self, notches: f32, now: Instant) {
        let gap = self
            .last_at
            .map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
        self.last_at = Some(now);
        if gap > GESTURE_GAP_SEC {
            self.precise = false;
            self.steps = 0.0;
            self.in_box = None;
        }
        if (notches - notches.round()).abs() > 1e-3 {
            self.precise = true;
        }
        if self.precise || gap > 0.220 {
            self.streak = 1.0;
        } else if gap < 0.095 {
            self.streak = (self.streak + 0.24).min(1.92);
        } else {
            self.streak = (self.streak * 0.85).max(1.0);
        }
    }

    /// Travel of the current message in DIP. `notch_scale` fits a notch to the density of the
    /// page; a touchpad always follows the finger.
    pub fn travel(&self, notches: f32, page_h: f32, notch_scale: f32) -> f32 {
        self.travel_for(notches, page_h, notch_scale, WHEEL_LINES.load(Ordering::Relaxed))
    }

    fn travel_for(&self, notches: f32, page_h: f32, notch_scale: f32, lines: u32) -> f32 {
        let page = (page_h * 0.85).max(120.0);
        if lines == LINES_ARE_PAGES {
            return notches * page;
        }
        let lines = lines as f32;
        if self.precise {
            notches * lines * TOUCHPAD_LINE_DIP
        } else {
            notches * (lines * NOTCH_LINE_DIP * notch_scale * self.streak).min(page)
        }
    }

    /// Whole steps for things like Cover Flow, where a touchpad must not race through the covers.
    pub fn whole_steps(&mut self, notches: f32) -> i32 {
        if self.steps * notches < 0.0 {
            self.steps = 0.0;
        }
        self.steps += notches;
        let whole = self.steps.trunc();
        self.steps -= whole;
        whole as i32
    }

    /// Whether the message goes to a scrolling box under the pointer. The first message of a
    /// gesture decides: a page being scrolled is not caught by a box that passes under the
    /// pointer, and a box that is already at its end lets the page move.
    pub fn goes_to_box(&mut self, px: f32, pos: f32, max: f32) -> bool {
        let has_room = if px < 0.0 { pos < max - 0.5 } else { pos > 0.5 };
        *self.in_box.get_or_insert(has_room)
    }

    /// The pointer is over the page itself.
    pub fn goes_to_page(&mut self) {
        self.in_box = Some(false);
    }

    /// Whether the gesture under way comes from a touchpad.
    pub fn is_precise(&self) -> bool {
        self.precise
            && self
                .last_at
                .is_some_and(|t| t.elapsed().as_secs_f32() < GESTURE_GAP_SEC)
    }

    /// Spring response for the scroll under way.
    pub fn omega(&self) -> f32 {
        if self.is_precise() {
            TOUCHPAD_OMEGA
        } else {
            SCROLL_OMEGA
        }
    }
}

/// Lists without a scroll spring of their own. Only the one under the pointer gets the wheel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum GlideList {
    LocalFolders,
    ArtistPicker,
    WhatsNew,
    TransferUnmatched,
    ContextMenu,
    ContextSubmenu,
    MoreSubmenu,
}

/// Wheel travel still to be made in a [`GlideList`].
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app_ui) struct WheelGlide {
    list: Option<GlideList>,
    left: f32,
}

impl WheelGlide {
    /// Share of the travel made at once, so the list answers in the same frame.
    const AT_ONCE: f32 = 0.3;
    const RATE: f32 = 18.0;

    fn add(&mut self, list: GlideList, px: f32) -> f32 {
        if self.list != Some(list) || self.left * px < 0.0 {
            self.left = 0.0;
        }
        self.list = Some(list);
        let now = px * Self::AT_ONCE;
        self.left += px - now;
        now
    }

    fn take(&mut self, dt: f32) -> f32 {
        let part = if self.left.abs() < 0.5 {
            self.left
        } else {
            self.left * (1.0 - (-Self::RATE * dt.max(0.0)).exp())
        };
        self.left -= part;
        part
    }

    pub fn is_moving(&self) -> bool {
        self.left != 0.0
    }
}

/// How far the page hangs over its end while a touchpad keeps scrolling. A spring pulls it back
/// all the time, so it needs to know nothing about the finger being lifted.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app_ui) struct PageStretch {
    /// Offset of the page in DIP, downwards.
    pub y: f32,
    vel: f32,
}

impl PageStretch {
    const LIMIT_DIP: f32 = 84.0;
    const OMEGA: f32 = 13.0;

    /// `over` is the travel that found no more room, downwards.
    pub fn push(&mut self, over: f32) {
        let room = if self.y * over > 0.0 {
            (1.0 - self.y.abs() / Self::LIMIT_DIP).max(0.0)
        } else {
            1.0
        };
        self.y = (self.y + over * 0.4 * room * room).clamp(-Self::LIMIT_DIP, Self::LIMIT_DIP);
        self.vel = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        step_scroll(&mut self.y, &mut self.vel, 0.0, dt, Self::OMEGA);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_moving(&self) -> bool {
        self.y != 0.0 || self.vel != 0.0
    }
}

/// Scroll position to come back to once the page has loaded enough to reach it.
#[derive(Clone, Copy, Debug)]
pub(in crate::app_ui) struct ScrollRestore {
    want: f32,
    since: Instant,
    /// Where the page was left waiting. Any other position means the person scrolled.
    held_at: Option<f32>,
}

impl ScrollRestore {
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(8);

    pub fn to(want: f32) -> Option<Self> {
        (want > 1.0).then(|| Self {
            want,
            since: Instant::now(),
            held_at: None,
        })
    }
}

/// How long the old page takes to fade out over the new one.
pub(in crate::app_ui) const PAGE_FADE_SEC: f32 = 0.20;

impl AppUi {
    /// Plays the change of page: `dir` is `1.0` forwards and `-1.0` back.
    pub(in crate::app_ui) fn begin_route_transition(&mut self, dir: f32) {
        self.route_trans = if self.settings.reduce_motion { 1.0 } else { 0.0 };
        self.route_trans_dir = dir;
        self.page_stretch.clear();
        // A theme change under way already fades the whole window.
        self.page_fade_pending = self.theme_crossfade_t <= 0.0;
        self.page_fade_t = 0.0;
    }

    /// The next frame fades in over the last one, everywhere in the window.
    pub(in crate::app_ui) fn fade_whole_window(&mut self) {
        self.theme_crossfade_pending_capture = true;
        self.theme_crossfade_t = 1.0;
    }

    /// Draws what is left of the old frame: over the whole window, or over the page after a
    /// change of route.
    pub(in crate::app_ui) fn draw_fading_frame(
        &self,
        r: &mut D2DRenderer,
        window: RectF,
        page: Option<RectF>,
    ) {
        let (area, t) = if self.theme_crossfade_t > 0.004 {
            (window, self.theme_crossfade_t)
        } else if let Some(page) = page {
            (page, self.page_fade_t)
        } else {
            return;
        };
        r.draw_crossfade_overlay(area, smoothstep(0.0, 1.0, t));
    }

    /// Takes a picture of the old page when the route has changed, then fades it out.
    pub(in crate::app_ui) fn step_page_fade(&mut self, r: &mut D2DRenderer, dt: f32) {
        if std::mem::take(&mut self.page_fade_pending) {
            // A flying cover, the lyrics sheet and the drawer bring their own transition.
            let has_own = self.minimal_mode
                || self.is_window_minimized
                || self.bili_video_stage.open
                || self.lyrics_open_spring.value > 0.02
                || self.cover_launch_anim.is_some()
                || self.cover_return_anim.is_some()
                || self.cover_colour_retracts()
                || (self.last_win_w < Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH
                    && self.sidebar_open_spring.value > 0.02);
            self.page_fade_t = if !has_own && r.capture_crossfade_snapshot() {
                1.0
            } else {
                0.0
            };
        } else if self.page_fade_t > 0.0 {
            self.page_fade_t = (self.page_fade_t - dt / PAGE_FADE_SEC).max(0.0);
            if self.page_fade_t <= 0.004 {
                self.page_fade_t = 0.0;
                r.clear_crossfade_snapshot();
            }
        }
    }

    /// The cover flies back to its card, and its colour leaves with it.
    pub(in crate::app_ui) fn cover_colour_retracts(&self) -> bool {
        self.album_bg_expand.as_ref().is_some_and(|ab| ab.is_closing && ab.origin_from_card)
    }

    /// Vertical offset of the page past its end. A change of page does not move it: people switch
    /// all the time, and Apple Music swaps the page in place.
    pub(in crate::app_ui) fn page_shift_y(&self) -> f32 {
        if self.settings.reduce_motion {
            0.0
        } else {
            self.page_stretch.y
        }
    }

    pub(in crate::app_ui) fn page_scroll_is_moving(&self) -> bool {
        scroll_is_moving(self.scroll_y, self.scroll_vel_y, self.scroll_target_y)
            || self.page_stretch.is_moving()
    }

    /// Keeps the scroll position within the page. After going back to a page that is still
    /// loading, waits for the old position to exist again.
    pub(in crate::app_ui) fn settle_page_scroll_bounds(&mut self) {
        let max = self.max_scroll_y;
        if let Some(mut back) = self.scroll_restore.take() {
            let untouched = back
                .held_at
                .is_none_or(|at| (self.scroll_target_y - at).abs() < 1.0);
            if untouched && back.since.elapsed() < ScrollRestore::PATIENCE {
                let y = back.want.min(max);
                if (self.scroll_y - y).abs() > 0.5 {
                    // This frame was laid out elsewhere: a trace of speed asks for one more.
                    self.scroll_vel_y = 1.0;
                }
                self.scroll_y = y;
                self.scroll_target_y = y;
                if back.want > max + 1.0 {
                    back.held_at = Some(y);
                    self.scroll_restore = Some(back);
                }
            }
        }
        if self.scroll_target_y > max {
            self.scroll_target_y = max;
        }
    }

    fn glide_list(&mut self, list: GlideList) -> Option<(&mut f32, f32)> {
        match list {
            GlideList::LocalFolders => self
                .local_folder_modal
                .as_mut()
                .map(|m| (&mut m.scroll_y, m.max_scroll_y)),
            GlideList::ArtistPicker => self
                .artist_picker_modal
                .as_mut()
                .map(|m| (&mut m.scroll_y, m.max_scroll_y)),
            GlideList::WhatsNew => self
                .whats_new_modal
                .as_mut()
                .map(|m| (&mut m.scroll_y, m.max_scroll_y)),
            GlideList::TransferUnmatched => self
                .transfer_modal
                .as_mut()
                .map(|m| (&mut m.unmatched_scroll_y, m.unmatched_max_scroll_y)),
            GlideList::ContextMenu => self
                .context_menu
                .as_mut()
                .map(|m| (&mut m.scroll_y, m.max_scroll_y)),
            GlideList::ContextSubmenu => self
                .context_menu
                .as_mut()
                .map(|m| (&mut m.submenu_scroll_y, m.submenu_max_scroll_y)),
            GlideList::MoreSubmenu => self.show_more_popover.then_some((
                &mut self.more_popover_submenu_scroll_y,
                self.more_popover_submenu_max_scroll_y,
            )),
        }
    }

    /// Scrolls a list by `px` and lets most of it glide over the next frames.
    pub(in crate::app_ui) fn glide_wheel(&mut self, list: GlideList, px: f32) {
        let now = if self.settings.reduce_motion || self.wheel.is_precise() {
            self.wheel_glide = WheelGlide::default();
            px
        } else {
            self.wheel_glide.add(list, px)
        };
        self.move_glide_list(list, now);
    }

    pub(in crate::app_ui) fn step_wheel_glide(&mut self, dt: f32) {
        if !self.wheel_glide.is_moving() {
            return;
        }
        let Some(list) = self.wheel_glide.list else {
            return;
        };
        let part = self.wheel_glide.take(dt);
        self.move_glide_list(list, part);
    }

    fn move_glide_list(&mut self, list: GlideList, px: f32) {
        let stopped = match self.glide_list(list) {
            Some((y, max)) => {
                let next = *y - px;
                *y = next.clamp(0.0, max.max(0.0));
                *y != next
            }
            None => true,
        };
        if stopped {
            self.wheel_glide.left = 0.0;
        }
    }
}

/// Seconds a menu without Liquid Glass takes to fade in and out. In macOS 15 menus are there at
/// once; these only take the edge off.
pub(in crate::app_ui) const PLAIN_MENU_SECS: (f32, f32) = (0.15, 0.13);
/// Seconds the volume capsule without Liquid Glass takes to fade in and out.
const PLAIN_VOLUME_SECS: (f32, f32) = (0.26, 0.20);
/// Up to here a menu counts as shut. It is open at exactly 1, and glass may swing a little past it.
pub(in crate::app_ui) const MENU_SHUT: f32 = 0.012;
/// A menu this close to its place, and this slow, has arrived: less than a pixel.
const MENU_NEAR: f32 = 0.0015;

/// How a menu without Liquid Glass looks while it opens or closes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MenuShape {
    pub scale: f32,
    pub alpha: f32,
}

impl MenuShape {
    fn plus(self, other: Self, k: f32) -> Self {
        Self {
            scale: self.scale + other.scale * k,
            alpha: self.alpha + other.alpha * k,
        }
    }
}

/// Moves a menu on, and turns it round half way without a jump. Liquid Glass runs on a spring that
/// keeps its speed. The other materials open and close on different curves: this finds the place on
/// the other curve with the same visibility and lets the rest of the difference fade out.
#[derive(Clone, Copy, Debug)]
pub struct MenuTurn {
    /// Opens and closes like a menu without Liquid Glass.
    pub(in crate::app_ui) plain: bool,
    closing: bool,
    rest: MenuShape,
    left: f32,
    /// Speed of the glass, per second.
    velocity: f32,
    /// Where the last frame left the menu.
    at: f32,
    /// How far the glass has let go of its content: at once when it closes.
    pub(in crate::app_ui) letting_go: f32,
}

impl Default for MenuTurn {
    fn default() -> Self {
        Self {
            plain: false,
            closing: true,
            rest: MenuShape::default(),
            left: 0.0,
            velocity: 0.0,
            at: 0.0,
            letting_go: 1.0,
        }
    }
}

impl MenuTurn {
    const FADE_SEC: f32 = 0.16;
    const LET_GO_SEC: f32 = 0.04;

    /// Call once per frame, before `t` moves on.
    pub fn follow(&mut self, t: &mut f32, closing: bool, dt: f32) {
        let step = dt / Self::LET_GO_SEC;
        self.letting_go += (f32::from(closing) - self.letting_go).clamp(-step, step);
        if closing == self.closing {
            self.left = (self.left - dt / Self::FADE_SEC).max(0.0);
            return;
        }
        let half_way = self.plain && *t > MENU_SHUT && *t < 1.0;
        let before = self.shape(*t);
        self.closing = closing;
        self.left = 0.0;
        if half_way {
            *t = plain_menu_progress_at_alpha(before.alpha, closing);
            self.rest = before.plus(plain_menu_shape(*t, closing), -1.0);
            self.left = 1.0;
        }
    }

    pub fn shape(&self, t: f32) -> MenuShape {
        let k = self.left * self.left * (3.0 - 2.0 * self.left);
        plain_menu_shape(t, self.closing).plus(self.rest, k)
    }

    /// Moves the clock of a menu on by one frame.
    pub(in crate::app_ui) fn tick(&mut self, t: &mut f32, open: bool, dt: f32) {
        self.tick_with(t, open, dt, (pace::MENU_IN, pace::MENU_OUT), PLAIN_MENU_SECS);
    }

    /// Moves the clock of the volume capsule on by one frame, using its calmer spring and fade.
    pub(in crate::app_ui) fn tick_volume(&mut self, t: &mut f32, open: bool, dt: f32) {
        self.tick_with(
            t,
            open,
            dt,
            (pace::VOLUME_IN, pace::VOLUME_OUT),
            PLAIN_VOLUME_SECS,
        );
    }

    fn tick_with(
        &mut self,
        t: &mut f32,
        open: bool,
        dt: f32,
        springs: (LrSpring, LrSpring),
        plain_secs: (f32, f32),
    ) {
        if *t != self.at {
            // Opened anew somewhere else: this one starts from rest.
            self.velocity = 0.0;
        }
        self.follow(t, !open, dt);
        self.advance(t, open, dt, springs, plain_secs);
        self.at = *t;
    }

    fn advance(
        &mut self,
        t: &mut f32,
        open: bool,
        dt: f32,
        springs: (LrSpring, LrSpring),
        plain_secs: (f32, f32),
    ) {
        if self.plain {
            self.velocity = 0.0;
            *t = if open {
                (*t + dt / plain_secs.0).min(1.0)
            } else {
                (*t - dt / plain_secs.1).max(0.0)
            };
            return;
        }
        let pace = if open { springs.0 } else { springs.1 };
        pace::glide(t, &mut self.velocity, f32::from(open), dt, pace, MENU_NEAR);
        if *t <= MENU_SHUT && (!open || *t < 0.0) {
            self.jump(t, false);
        }
    }

    /// Opens or shuts a menu at once.
    pub(in crate::app_ui) fn jump(&mut self, t: &mut f32, open: bool) {
        *t = f32::from(open);
        self.at = *t;
        self.velocity = 0.0;
        self.left = 0.0;
        self.letting_go = f32::from(!open);
    }

    pub fn is_blending(&self) -> bool {
        self.left > 0.0
    }

    /// Follows a menu that opens on a spring.
    pub(in crate::app_ui) fn follow_spring(
        &mut self,
        spring: &mut lyrics::Spring1D,
        closing: bool,
        dt: f32,
    ) {
        let was = spring.value;
        self.follow(&mut spring.value, closing, dt);
        if spring.value != was {
            spring.velocity = 0.0;
        }
    }
}

/// One [`MenuTurn`] for every menu.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuTurns {
    pub queue: MenuTurn,
    pub more: MenuTurn,
    pub more_submenu: MenuTurn,
    pub output: MenuTurn,
    pub volume: MenuTurn,
    pub context: MenuTurn,
    pub context_submenu: MenuTurn,
    pub footer: MenuTurn,
}

impl MenuTurns {
    pub(in crate::app_ui) fn set_plain(&mut self, plain: bool) {
        for turn in self.each_mut() {
            turn.plain = plain;
        }
    }

    fn each_mut(&mut self) -> [&mut MenuTurn; 8] {
        [
            &mut self.queue,
            &mut self.more,
            &mut self.more_submenu,
            &mut self.output,
            &mut self.volume,
            &mut self.context,
            &mut self.context_submenu,
            &mut self.footer,
        ]
    }

    /// Ends every blend at once.
    pub fn settle(&mut self) {
        for turn in self.each_mut() {
            turn.left = 0.0;
        }
    }

    pub fn is_blending(&self) -> bool {
        [
            &self.queue,
            &self.more,
            &self.more_submenu,
            &self.output,
            &self.volume,
            &self.context,
            &self.context_submenu,
            &self.footer,
        ]
        .iter()
        .any(|t| t.is_blending())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const RATES: [f32; 4] = [60.0, 120.0, 144.0, 240.0];

    #[test]
    fn scroll_takes_the_same_path_at_every_refresh_rate() {
        for omega in [SCROLL_OMEGA, TOUCHPAD_OMEGA] {
            let at = |hz: f32, sec: f32| {
                let (mut pos, mut vel) = (0.0f32, 0.0f32);
                for _ in 0..(sec * hz).round() as usize {
                    step_scroll(&mut pos, &mut vel, 900.0, 1.0 / hz, omega);
                }
                pos
            };
            // Whole frames at every rate.
            for sec in [1.0 / 12.0, 0.25, 0.5] {
                let reference = at(240.0, sec);
                for hz in RATES {
                    assert!((at(hz, sec) - reference).abs() < 0.3, "{hz} Hz after {sec} s");
                }
            }
        }
    }

    #[test]
    fn scroll_never_overshoots_and_lands_exactly() {
        for hz in RATES {
            let (mut pos, mut vel, mut last, mut frames) = (0.0f32, 0.0f32, 0.0f32, 0);
            while scroll_is_moving(pos, vel, 5000.0) {
                step_scroll(&mut pos, &mut vel, 5000.0, 1.0 / hz, SCROLL_OMEGA);
                assert!(pos >= last && pos <= 5000.0);
                last = pos;
                frames += 1;
            }
            assert_eq!((pos, vel), (5000.0, 0.0));
            assert!((frames as f32) < 0.8 * hz, "{frames} frames at {hz} Hz");
        }
    }

    #[test]
    fn scroll_keeps_its_speed_when_the_target_moves() {
        let (mut pos, mut vel) = (0.0f32, 0.0f32);
        for _ in 0..6 {
            step_scroll(&mut pos, &mut vel, 600.0, 1.0 / 60.0, SCROLL_OMEGA);
        }
        let (was_pos, was_vel) = (pos, vel);
        assert!(was_vel > 500.0);
        step_scroll(&mut pos, &mut vel, 0.0, 0.001, SCROLL_OMEGA);
        assert!((pos - was_pos).abs() < 6.0, "no jump back");
        assert!(vel > 0.5 * was_vel, "it brakes before it turns round");
    }

    #[test]
    fn a_notch_follows_the_windows_setting() {
        let mut wheel = WheelState::default();
        wheel.note(-1.0, Instant::now());
        let notch = |lines| wheel.travel_for(-1.0, 800.0, 1.0, lines);
        assert_eq!(notch(3), -84.0);
        assert_eq!(notch(1), -28.0);
        assert_eq!(notch(0), 0.0);
        assert_eq!(notch(100), -680.0, "never further than a page");
        assert_eq!(notch(LINES_ARE_PAGES), -680.0);
    }

    #[test]
    fn fast_notches_speed_up_but_a_touchpad_follows_the_finger() {
        let start = Instant::now();
        let step = |wheel: &mut WheelState, notches: f32, ms: u64| {
            wheel.note(notches, start + Duration::from_millis(ms));
            wheel.travel_for(notches, 800.0, 1.0, 3)
        };
        let mut wheel = WheelState::default();
        let first = step(&mut wheel, 1.0, 0);
        let second = step(&mut wheel, 1.0, 40);
        assert!(second > first);

        let mut pad = WheelState::default();
        let sum: f32 = (0..40).map(|i| step(&mut pad, 0.05, i * 8)).sum();
        assert!((sum - 200.0).abs() < 0.01, "two notches worth make {sum}");
        assert!(pad.precise);
        step(&mut pad, 1.0, 5000);
        assert!(!pad.precise, "a pause ends the gesture");
    }

    #[test]
    fn a_touchpad_moves_whole_steps_only_after_a_full_notch() {
        let mut wheel = WheelState::default();
        assert_eq!(wheel.whole_steps(-1.0), -1);
        assert_eq!(wheel.whole_steps(-2.0), -2);
        let steps: i32 = (0..30).map(|_| wheel.whole_steps(0.1)).sum();
        assert!((2..=3).contains(&steps), "{steps}");
        assert_eq!(wheel.whole_steps(-0.4), 0, "turning round starts again");
    }

    #[test]
    fn a_glide_makes_the_whole_way_at_every_refresh_rate() {
        for hz in RATES {
            let mut glide = WheelGlide::default();
            let mut sum = glide.add(GlideList::WhatsNew, 84.0);
            assert!(sum > 20.0);
            let mut frames = 0;
            while glide.is_moving() {
                sum += glide.take(1.0 / hz);
                frames += 1;
            }
            assert!((sum - 84.0).abs() < 0.01);
            assert!((frames as f32) < 0.4 * hz);
        }
    }

    #[test]
    fn overscroll_is_bounded_and_returns() {
        let mut stretch = PageStretch::default();
        for _ in 0..200 {
            stretch.push(60.0);
            stretch.step(1.0 / 60.0);
            assert!(stretch.y > 0.0 && stretch.y <= PageStretch::LIMIT_DIP);
        }
        let mut last = stretch.y;
        let mut frames = 0;
        while stretch.is_moving() {
            stretch.step(1.0 / 60.0);
            assert!(stretch.y <= last && stretch.y >= 0.0);
            last = stretch.y;
            frames += 1;
        }
        assert_eq!(stretch.y, 0.0);
        assert!(frames < 60);
    }

    #[test]
    fn scroll_rests_on_the_pixel_grid() {
        assert_eq!(rest_on_pixel(100.4, 900.0, 1.0), 100.0);
        assert!((rest_on_pixel(100.4, 900.0, 1.5) * 1.5).fract() < 1e-3);
        assert_eq!(rest_on_pixel(900.7, 900.7, 1.0), 900.0, "stays within the page");
        assert_eq!(rest_on_pixel(0.3, 0.3, 1.0), 0.0);
        assert_eq!(rest_on_pixel(700.0, 200.0, 1.0), 700.0, "a page still to be laid out");
    }

    fn differ(a: MenuShape, b: MenuShape) -> f32 {
        let d = a.plus(b, -1.0);
        d.scale.abs().max(d.alpha.abs())
    }

    #[test]
    fn turning_a_menu_round_never_jumps() {
        for opening in [true, false] {
            for i in 2..99 {
                let mut turn = MenuTurn { plain: true, ..Default::default() };
                let mut t = 0.0;
                if !opening {
                    turn.follow(&mut t, false, 0.0);
                }
                t = i as f32 / 100.0;
                let before = turn.shape(t);
                turn.follow(&mut t, !opening, 1.0 / 60.0);
                assert!(differ(turn.shape(t), before) < 1e-3, "at {i} %");
                assert!((0.0..=1.0).contains(&t));
                while turn.is_blending() {
                    turn.follow(&mut t, !opening, 1.0 / 60.0);
                }
                assert_eq!(differ(turn.shape(t), plain_menu_shape(t, !opening)), 0.0);
            }
        }
    }

    #[test]
    fn a_menu_without_glass_fades_and_never_swings() {
        let mut last = plain_menu_shape(0.0, false);
        assert_eq!(last.alpha, 0.0);
        for i in 1..=100 {
            let now = plain_menu_shape(i as f32 / 100.0, false);
            assert!(now.scale >= last.scale && now.alpha >= last.alpha && now.scale <= 1.0);
            assert_eq!(plain_menu_shape(i as f32 / 100.0, true).scale, 1.0, "closes in place");
            last = now;
        }
        assert_eq!((last.scale, last.alpha), (1.0, 1.0));

        let mut turn = MenuTurn { plain: true, ..Default::default() };
        let (mut t, mut n) = (0.0, 0);
        while t < 1.0 {
            turn.tick(&mut t, true, 1.0 / 60.0);
            n += 1;
        }
        assert!((9..=10).contains(&n), "{n} frames");
    }

    #[test]
    fn glass_opens_quickly_and_lands_softly_at_every_refresh_rate() {
        let at = |hz: f32, sec: f32| {
            let (mut turn, mut t) = (MenuTurn::default(), 0.0);
            for _ in 0..(sec * hz).round() as usize {
                let before = t;
                turn.tick(&mut t, true, 1.0 / hz);
                assert!(t >= before || before > 1.0, "{hz} Hz: {before} -> {t}");
                assert!(t <= 1.015, "{hz} Hz: runs past its size to {t}");
                assert!(t != 1.0 || (before - t).abs() < 0.004, "{hz} Hz: stops hard at {before}");
            }
            t
        };
        // Whole frames at every rate.
        for sec in [1.0 / 12.0, 0.25] {
            for hz in RATES {
                assert!((at(hz, sec) - at(240.0, sec)).abs() < 0.01, "{hz} Hz after {sec} s");
            }
        }
        // The same kind of spring as in Apple's recording of an iPhone, but shorter: a pointer
        // waits for a menu of the desktop, while a finger hides the one of a phone.
        assert!(at(60.0, 0.1) > 0.7, "most of it is there after a tenth of a second");
        assert!(at(60.0, 0.2) > 0.98, "done after a fifth");
        assert_eq!(at(60.0, 0.6), 1.0);
    }

    #[test]
    fn volume_capsule_opens_more_calmly_than_menus() {
        let vol_at = |hz: f32, sec: f32| {
            let (mut turn, mut t) = (MenuTurn::default(), 0.0);
            for _ in 0..(sec * hz).round() as usize {
                turn.tick_volume(&mut t, true, 1.0 / hz);
                assert!(t <= 1.015, "{hz} Hz: runs past its size to {t}");
            }
            t
        };
        let (mut menu_turn, mut menu_t) = (MenuTurn::default(), 0.0);
        for _ in 0..6 {
            menu_turn.tick(&mut menu_t, true, 1.0 / 60.0);
        }
        assert!(vol_at(60.0, 0.1) < menu_t, "volume opens more calmly than menus");
        for hz in RATES {
            assert!(
                (vol_at(hz, 0.25) - vol_at(240.0, 0.25)).abs() < 0.01,
                "{hz} Hz after 0.25 s"
            );
        }
        assert_eq!(vol_at(60.0, 0.9), 1.0);

        let (mut close_turn, mut close_t) = (MenuTurn::default(), 0.0);
        close_turn.jump(&mut close_t, true);
        for _ in 0..42 {
            close_turn.tick_volume(&mut close_t, false, 1.0 / 60.0);
        }
        assert_eq!(close_t, 0.0);

        let mut plain = MenuTurn { plain: true, ..Default::default() };
        let (mut t, mut open_frames, mut close_frames) = (0.0, 0, 0);
        while t < 1.0 {
            plain.tick_volume(&mut t, true, 1.0 / 60.0);
            open_frames += 1;
        }
        while t > 0.0 {
            plain.tick_volume(&mut t, false, 1.0 / 60.0);
            close_frames += 1;
        }
        assert!((15..=17).contains(&open_frames), "{open_frames} frames");
        assert!((12..=13).contains(&close_frames), "{close_frames} frames");
    }

    #[test]
    fn a_menu_opened_anew_elsewhere_starts_from_rest() {
        let dt = 1.0 / 60.0;
        let (mut fresh, mut first) = (MenuTurn::default(), 0.0);
        fresh.tick(&mut first, true, dt);
        for open in [true, false] {
            let (mut turn, mut t) = (MenuTurn::default(), 0.0);
            for _ in 0..6 {
                turn.tick(&mut t, true, dt);
            }
            turn.tick(&mut t, open, dt);
            t = 0.0;
            turn.tick(&mut t, true, dt);
            assert_eq!(t, first);
        }
    }

    #[test]
    fn glass_keeps_its_speed_when_it_is_turned_round() {
        let dt = 1.0 / 240.0;
        for frames in [4, 20, 40, 60] {
            let (mut turn, mut t) = (MenuTurn::default(), 0.0);
            let mut step = 0.0;
            for _ in 0..frames {
                let before = t;
                turn.tick(&mut t, true, dt);
                step = t - before;
            }
            for open in [false, true, false] {
                for _ in 0..12 {
                    let before = t;
                    turn.tick(&mut t, open, dt);
                    assert!(((t - before) - step).abs() < 0.02, "a jolt after {frames} frames at {t}");
                    step = t - before;
                }
            }
            while t > 0.0 {
                turn.tick(&mut t, false, dt);
            }
            assert_eq!(turn.velocity, 0.0);
        }
    }

    #[test]
    fn windows_can_reduce_motion_without_changing_the_choice() {
        let mut s = AppSettings::default();
        assert!(s.follow_windows_animations(false) && s.reduce_motion);
        assert!(!s.follow_windows_animations(false), "only the change counts");
        assert!(s.follow_windows_animations(true) && !s.reduce_motion);

        s.follow_windows_animations(false);
        s.toggle_reduce_motion();
        assert!(!s.reduce_motion);
        assert!(!s.follow_windows_animations(false), "the person wants animations");
        let back: AppSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.animate_despite_windows && !back.reduce_motion);

        let mut own = AppSettings::default();
        own.toggle_reduce_motion();
        own.follow_windows_animations(false);
        assert!(!own.follow_windows_animations(true) && own.reduce_motion);
    }

    #[test]
    fn motion_reduced_by_windows_is_not_saved() {
        let dir = std::env::temp_dir().join(format!("amlight-motion-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut s = AppSettings::default();
        s.follow_windows_animations(false);
        s.save_to_paths(std::slice::from_ref(&path));
        let saved: AppSettings =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!saved.reduce_motion && s.reduce_motion);
    }

    fn page_ui() -> AppUi {
        let mut ui = AppUi::new(0);
        ui.settings.reduce_motion = false;
        ui.route = PageRoute::LibSongs;
        ui.last_win_w = 1280.0;
        ui.last_win_h = 800.0;
        ui.max_scroll_y = 1000.0;
        ui.mouse_pos = (800.0, 400.0);
        ui
    }

    #[test]
    fn only_a_touchpad_pulls_the_page_past_its_end() {
        let mut ui = page_ui();
        ui.on_wheel(1.0);
        assert!(!ui.page_stretch.is_moving(), "a notch stops at the end");
        ui.on_wheel(0.3);
        assert!(ui.page_stretch.y > 0.0 && ui.page_shift_y() > 0.0);
        assert!(ui.moves_besides_playback());
        assert_eq!(ui.scroll_target_y, 0.0);

        let mut ui = page_ui();
        ui.scroll_y = 1000.0;
        ui.scroll_target_y = 1000.0;
        ui.on_wheel(-0.3);
        assert!(ui.page_stretch.y < 0.0);

        let mut ui = page_ui();
        ui.settings.reduce_motion = true;
        ui.on_wheel(0.3);
        assert!(!ui.page_stretch.is_moving());
    }

    #[test]
    fn a_touchpad_does_not_race_through_cover_flow() {
        let mut ui = page_ui();
        ui.route = PageRoute::LibAlbums;
        ui.albums_cover_flow = true;
        let card = CachedPlaylistSummary::default().to_card();
        ui.lib_cards.insert("albums".to_string(), vec![card; 50]);
        for _ in 0..20 {
            ui.on_wheel(-0.1);
        }
        assert!((1..=2).contains(&ui.cover_flow_target), "{}", ui.cover_flow_target);
        ui.on_wheel(-1.0);
        assert!((2..=3).contains(&ui.cover_flow_target));
    }

    #[test]
    fn a_description_box_neither_catches_nor_blocks_the_page() {
        let mut ui = page_ui();
        ui.route = PageRoute::ContainerDetail {
            kind: "albums".to_string(),
            id: "1".to_string(),
            title_hint: String::new(),
        };
        ui.detail_desc_rect = RectF::new(700.0, 350.0, 300.0, 100.0);
        ui.detail_desc_max_scroll_y = 60.0;
        // The gesture started on the page, then the box came under the pointer.
        ui.mouse_pos = (400.0, 400.0);
        ui.on_wheel(-1.0);
        ui.mouse_pos = (800.0, 400.0);
        ui.on_wheel(-1.0);
        assert_eq!(ui.detail_desc_scroll_target_y, 0.0);
        let page = ui.scroll_target_y;
        assert!(page > 100.0);
        // A new gesture on the box scrolls it, and does not run on into the page.
        ui.wheel = WheelState::default();
        ui.on_wheel(-1.0);
        ui.on_wheel(-1.0);
        assert_eq!((ui.detail_desc_scroll_target_y, ui.scroll_target_y), (60.0, page));
        // At its end, the next gesture moves the page.
        ui.wheel = WheelState::default();
        ui.on_wheel(-1.0);
        assert!(ui.scroll_target_y > page);
    }

    #[test]
    fn going_back_waits_for_the_page_to_load() {
        let mut ui = page_ui();
        ui.scroll_y = 700.0;
        ui.scroll_target_y = 700.0;
        ui.scroll_restore = ScrollRestore::to(700.0);
        // Nothing but a skeleton yet.
        ui.max_scroll_y = 0.0;
        ui.settle_page_scroll_bounds();
        assert_eq!(ui.scroll_target_y, 0.0);
        assert!(ui.moves_besides_playback(), "one more frame at the new place");
        ui.scroll_vel_y = 0.0;
        ui.max_scroll_y = 2000.0;
        ui.settle_page_scroll_bounds();
        assert_eq!((ui.scroll_y, ui.scroll_target_y), (700.0, 700.0));
        assert!(ui.scroll_restore.is_none());

        // Scrolling while it loads wins.
        ui.scroll_restore = ScrollRestore::to(1500.0);
        ui.max_scroll_y = 300.0;
        ui.settle_page_scroll_bounds();
        ui.scroll_target_y = 120.0;
        ui.max_scroll_y = 2000.0;
        ui.settle_page_scroll_bounds();
        assert_eq!(ui.scroll_target_y, 120.0);
        assert!(ui.scroll_restore.is_none());
    }

    #[test]
    fn long_lists_in_dialogs_glide_to_the_same_place() {
        let mut ui = page_ui();
        ui.artist_picker_modal = Some(ArtistPickerModal {
            artists: Vec::new(),
            source_title: String::new(),
            scroll_y: 0.0,
            max_scroll_y: 400.0,
        });
        ui.on_wheel(-1.0);
        let at_once = ui.artist_picker_modal.as_ref().unwrap().scroll_y;
        assert!(at_once > 0.0 && at_once < 84.0);
        assert!(ui.moves_besides_playback());
        for _ in 0..60 {
            ui.step_wheel_glide(1.0 / 60.0);
        }
        let there = ui.artist_picker_modal.as_ref().unwrap().scroll_y;
        assert!((there - 84.0).abs() < 0.01, "{there}");
        assert!(!ui.wheel_glide.is_moving());
    }

    fn songs(n: usize) -> Vec<AgentTrackInput> {
        (0..n)
            .map(|i| AgentTrackInput {
                id: format!("local:{i}"),
                name: format!("Song {i}"),
                artist_name: "Artist".to_string(),
                ..Default::default()
            })
            .collect()
    }

    /// Draws a change of page and of menus. Set `AM_LIGHT_MOTION_PROOF_DIR` to look at it.
    #[test]
    fn pages_crossfade_and_menus_turn_round_on_screen() {
        use crate::app_ui::tests::{create_offscreen_test_renderer, destroy_offscreen_test_window};
        let dir = std::env::var_os("AM_LIGHT_MOTION_PROOF_DIR").map(PathBuf::from);
        let (hwnd, com, mut r) =
            create_offscreen_test_renderer(windows::core::w!("AM Light motion"));
        r.resize(1280, 800, 1.0);
        let shot = |r: &mut D2DRenderer, name: &str| {
            if let Some(d) = &dir {
                std::fs::create_dir_all(d).unwrap();
                r.save_backbuffer_to_png(&d.join(name)).unwrap();
            }
        };
        const DT: f32 = 1.0 / 60.0;
        let mut ui = page_ui();
        ui.settings.playback_backend = PlaybackBackend::Local;
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.lib_songs = songs(80);
        ui.mouse_pos = (-9999.0, -9999.0);
        for _ in 0..40 {
            ui.step_and_render(&mut r, DT);
        }
        assert!(!ui.has_active_ui_motion_excluding_motion_fade());
        shot(&mut r, "page_0_before.png");
        ui.on_wheel(-6.0);
        for _ in 0..60 {
            ui.step_and_render(&mut r, DT);
        }
        let scrolled = ui.scroll_y;
        assert!(scrolled > 400.0 && scrolled.fract() == 0.0, "{scrolled}");

        ui.navigate_to(PageRoute::LibRecent);
        ui.step_and_render(&mut r, DT);
        assert_eq!(ui.page_fade_t, 1.0, "the old page is still there");
        for i in 1..30 {
            assert!(ui.moves_besides_playback() || ui.page_fade_t == 0.0);
            ui.step_and_render(&mut r, DT);
            if [2, 5, 8].contains(&i) {
                shot(&mut r, &format!("page_1_forward_{i}.png"));
            }
        }
        assert_eq!((ui.page_fade_t, ui.route_trans), (0.0, 1.0));
        shot(&mut r, "page_2_after.png");

        ui.execute_action(UiAction::NavigateBack);
        for _ in 0..30 {
            ui.step_and_render(&mut r, DT);
        }
        assert_eq!(ui.route, PageRoute::LibSongs);
        assert_eq!(ui.scroll_y, scrolled, "back where it was");

        // No movement, but still a fade.
        ui.settings.reduce_motion = true;
        ui.navigate_to(PageRoute::LibRecent);
        ui.step_and_render(&mut r, DT);
        assert_eq!((ui.page_fade_t, ui.page_shift_y()), (1.0, 0.0));
        for _ in 0..20 {
            ui.step_and_render(&mut r, DT);
        }
        assert_eq!(ui.page_fade_t, 0.0);
        ui.settings.reduce_motion = false;

        // Closed after 100 ms, opened again after another 60.
        ui.execute_action(UiAction::ToggleQueuePopover);
        let mut last = ui.menu_turns.queue.shape(ui.queue_popover_anim_t);
        for i in 0..40 {
            if i == 6 || i == 10 {
                ui.execute_action(UiAction::ToggleQueuePopover);
            }
            ui.step_and_render(&mut r, DT);
            let now = ui.menu_turns.queue.shape(ui.queue_popover_anim_t);
            assert!((now.scale - last.scale).abs() < 0.16, "frame {i}: {last:?} -> {now:?}");
            last = now;
            if [5, 6, 9, 10, 11].contains(&i) {
                shot(&mut r, &format!("menu_{i:02}.png"));
            }
        }
        assert!((last.scale - 1.0).abs() < 0.01 && !ui.menu_turns.is_blending());
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
        // Both hold COM objects, which must be gone before COM is.
        drop(ui);
        drop(r);
        destroy_offscreen_test_window(hwnd, com);
    }

    /// Opening a page tinted by its cover, from the sidebar or from a card, with the cover at hand
    /// or late: the window never shows another colour first, and never changes it in one step.
    #[test]
    fn the_colour_of_a_cover_fades_in_and_out() {
        use crate::app_ui::tests::{create_offscreen_test_renderer, destroy_offscreen_test_window};
        use crate::d2d_renderer::DecodedArtworkCpu;
        const DT: f32 = 1.0 / 60.0;
        const LATE: usize = 25;
        // Bare spots: the end of the sidebar, the top bar, and the page below its rows.
        const SPOTS: [(u32, u32); 3] = [(150, 760), (700, 20), (1300, 700)];
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cover-colour");
        let (hwnd, com, mut r) =
            create_offscreen_test_renderer(windows::core::w!("AM Light cover colour test"));
        r.resize(1366, 886, 1.0);
        let look = |r: &mut D2DRenderer| {
            let (w, _, px) = r.readback_backbuffer_bgra().unwrap();
            SPOTS.map(|(x, y)| {
                let p = ((y * w + x) * 4) as usize;
                [px[p], px[p + 1], px[p + 2]]
            })
        };
        let apart = |a: &[[u8; 3]; 3], b: &[[u8; 3]; 3]| {
            let pairs = a.iter().flatten().zip(b.iter().flatten());
            pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
        };
        for (light, late, card) in [
            (true, false, false),
            (true, true, false),
            (true, true, true),
            (false, false, true),
            (false, true, false),
        ] {
            let case = format!("light {light}, late {late}, card {card}");
            let url = format!("https://example.test/{light}{late}{card}.jpg");
            let cover = || DecodedArtworkCpu {
                pixels: [40, 200, 250, 255].repeat(64 * 64),
                width: 64,
                height: 64,
                palette: [Color::rgb(250, 200, 40); 4],
            };
            let mut ui = page_ui();
            ui.settings.playback_backend = PlaybackBackend::Local;
            ui.settings.theme_mode = if light { AppThemeMode::Light } else { AppThemeMode::Dark };
            ui.settings.ui_surface_style = UiSurfaceStyle::FrostedGlass;
            ui.route = PageRoute::LibSongs;
            ui.lib_songs = songs(4);
            ui.mouse_pos = (-9999.0, -9999.0);
            if !late {
                assert!(r.upload_decoded_artwork(url.clone(), cover(), false));
            }
            for _ in 0..30 {
                ui.step_and_render(&mut r, DT);
            }
            let plain = look(&mut r);

            let (kind, id, title_hint) =
                ("library-playlists".to_string(), "pl".to_string(), "Music".to_string());
            ui.sidebar_playlists = vec![MediaCardItem {
                id: id.clone(),
                kind: kind.clone(),
                title: title_hint.clone(),
                subtitle: String::new(),
                artwork_url: Some(url.clone()),
                description: String::new(),
                badge: None,
                track_input: None,
            }];
            ui.execute_action(if card {
                UiAction::OpenContainerFromCard {
                    kind,
                    id,
                    title_hint,
                    artwork_url: Some(url.clone()),
                    motion_video_url: None,
                    card_rect: RectF::new(720.0, 480.0, 190.0, 190.0),
                    card_radius: 12.0,
                }
            } else {
                UiAction::Navigate(PageRoute::ContainerDetail { kind, id, title_hint })
            });
            let mut last = plain;
            let mut step = |ui: &mut AppUi, r: &mut D2DRenderer, frame: usize| {
                ui.step_and_render(r, DT);
                let now = look(r);
                assert!(apart(&last, &now) <= 14, "{case}, frame {frame}: {last:?} to {now:?}");
                last = now;
                now
            };
            for i in 0..LATE {
                let now = step(&mut ui, &mut r, i);
                assert!(!late || apart(&plain, &now) <= 3, "{case}, frame {i}: {now:?}");
            }
            if late {
                assert!(r.upload_decoded_artwork(url.clone(), cover(), false));
                step(&mut ui, &mut r, LATE);
                assert!(ui.has_active_album_bg_motion(), "{case}");
            }
            let mut tinted = plain;
            for i in 0..30 {
                tinted = step(&mut ui, &mut r, LATE + 1 + i);
            }
            assert!(apart(&plain, &tinted) > 14, "{case}: {tinted:?}");
            assert!(!ui.has_active_album_bg_motion(), "{case}");

            ui.execute_action(UiAction::NavigateBack);
            for i in 0..40 {
                step(&mut ui, &mut r, 100 + i);
            }
            assert!(apart(&plain, &look(&mut r)) <= 1 && ui.album_bg_expand.is_none(), "{case}");
        }
        assert_eq!(r.total_d2d_end_draw_errors(), 0);
        drop(r);
        destroy_offscreen_test_window(hwnd, com);
    }
}
