//! Single-line text editing shared by the main search box and every other text field.

use super::*;

pub(in crate::app_ui) fn clamp_idx(text: &str, raw: usize) -> usize {
    let mut idx = raw.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn prev_char(text: &str, cur: usize) -> usize {
    text[..clamp_idx(text, cur)]
        .char_indices()
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn next_char(text: &str, cur: usize) -> usize {
    let c = clamp_idx(text, cur);
    text[c..].chars().next().map_or(text.len(), |ch| c + ch.len_utf8())
}

fn prev_word(text: &str, cur: usize) -> usize {
    let head = text[..clamp_idx(text, cur)].trim_end();
    head.char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(i, ch)| i + ch.len_utf8())
}

fn next_word(text: &str, cur: usize) -> usize {
    let c = clamp_idx(text, cur);
    let tail = &text[c..];
    let Some(space) = tail.find(char::is_whitespace) else {
        return text.len();
    };
    tail[space..]
        .find(|ch: char| !ch.is_whitespace())
        .map_or(text.len(), |skip| c + space + skip)
}

pub(in crate::app_ui) fn selection(
    text: &str,
    cursor: usize,
    anchor: Option<usize>,
) -> Option<(usize, usize)> {
    let anchor = clamp_idx(text, anchor?);
    let cursor = clamp_idx(text, cursor);
    (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::app_ui) struct KeyOutcome {
    pub handled: bool,
    pub copied: Option<String>,
}

/// Borrowed view of one text field while an edit is applied to it.
pub(in crate::app_ui) struct TextEdit<'a> {
    pub text: &'a mut String,
    pub cursor: &'a mut usize,
    pub anchor: &'a mut Option<usize>,
    pub edited: bool,
}

impl<'a> TextEdit<'a> {
    pub fn new(
        text: &'a mut String,
        cursor: &'a mut usize,
        anchor: &'a mut Option<usize>,
    ) -> Self {
        *cursor = clamp_idx(text, *cursor);
        *anchor = anchor.map(|a| clamp_idx(text, a));
        Self {
            text,
            cursor,
            anchor,
            edited: false,
        }
    }

    pub fn selection(&self) -> Option<(usize, usize)> {
        selection(self.text, *self.cursor, *self.anchor)
    }

    pub fn delete_selection(&mut self) -> bool {
        let range = self.selection();
        *self.anchor = None;
        let Some((a, b)) = range else {
            return false;
        };
        self.remove(a, b);
        true
    }

    fn remove(&mut self, a: usize, b: usize) {
        if a < b {
            self.text.replace_range(a..b, "");
            *self.cursor = a;
            self.edited = true;
        }
    }

    pub fn insert(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.delete_selection();
        self.text.insert_str(*self.cursor, s);
        *self.cursor += s.len();
        self.edited = true;
    }

    pub fn backspace(&mut self) {
        if !self.delete_selection() {
            self.remove(prev_char(self.text, *self.cursor), *self.cursor);
        }
    }

    fn move_to(&mut self, to: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(*self.cursor);
        } else {
            *self.anchor = None;
        }
        *self.cursor = to;
    }

    /// Caret, selection, clipboard and delete keys. `secret` fields never hand out their text.
    pub fn key_down(&mut self, vk: u16, ctrl: bool, shift: bool, secret: bool) -> KeyOutcome {
        const A: u16 = b'A' as u16;
        const C: u16 = b'C' as u16;
        const X: u16 = b'X' as u16;
        let mut copied = None;
        match vk {
            A if ctrl => {
                *self.anchor = Some(0);
                *self.cursor = self.text.len();
            }
            C | X if ctrl => {
                if !secret {
                    copied = self.selection().map(|(a, b)| self.text[a..b].to_string());
                    if vk == X && copied.is_some() {
                        self.delete_selection();
                    }
                }
            }
            0x08 /* VK_BACK */ if ctrl => {
                if !self.delete_selection() {
                    self.remove(prev_word(self.text, *self.cursor), *self.cursor);
                }
            }
            0x25 /* VK_LEFT */ => {
                let to = match self.selection() {
                    Some((a, _)) if !shift => a,
                    _ if ctrl => prev_word(self.text, *self.cursor),
                    _ => prev_char(self.text, *self.cursor),
                };
                self.move_to(to, shift);
            }
            0x27 /* VK_RIGHT */ => {
                let to = match self.selection() {
                    Some((_, b)) if !shift => b,
                    _ if ctrl => next_word(self.text, *self.cursor),
                    _ => next_char(self.text, *self.cursor),
                };
                self.move_to(to, shift);
            }
            0x24 /* VK_HOME */ => self.move_to(0, shift),
            0x23 /* VK_END */ => self.move_to(self.text.len(), shift),
            0x2E /* VK_DELETE */ => {
                if !self.delete_selection() {
                    let to = if ctrl {
                        next_word(self.text, *self.cursor)
                    } else {
                        next_char(self.text, *self.cursor)
                    };
                    self.remove(*self.cursor, to);
                }
            }
            _ => return KeyOutcome::default(),
        }
        KeyOutcome {
            handled: true,
            copied,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app_ui) enum TextFieldId {
    SettingsSearch,
    LocalFilter,
    Proxy(NetworkProxyTarget),
    Nas(u8),
    CustomSourceUrl,
    CustomSourceCustomQuality,
    CustomSourceDownloadCustomQuality,
    Danmaku,
    PlaylistName,
    DanmakuBlocklistInput,
    NativeAmAppleId,
    NativeAmPassword,
    NativeAmTwoFactor,
    MetadataField(u8),
}

impl TextFieldId {
    fn max_len(self) -> usize {
        match self {
            Self::SettingsSearch | Self::LocalFilter => 256,
            Self::Proxy(_) => 512,
            Self::Nas(_) | Self::CustomSourceUrl => 1024,
            Self::CustomSourceCustomQuality | Self::CustomSourceDownloadCustomQuality => 64,
            Self::Danmaku => bilibili_api::BILI_DANMAKU_MAX_CHARS,
            Self::PlaylistName => local_playlists::MAX_NAME_CHARS,
            Self::DanmakuBlocklistInput => 128,
            Self::NativeAmAppleId => 128,
            Self::NativeAmPassword => 128,
            Self::NativeAmTwoFactor => 6,
            Self::MetadataField(4 | 5) => 8,
            Self::MetadataField(_) => 256,
        }
    }

    fn counts_chars(self) -> bool {
        matches!(self, Self::Danmaku | Self::PlaylistName)
    }

    /// What counts towards `max_len`: characters for danmaku (as the site does) and playlist
    /// names, else bytes.
    fn len_of(self, text: &str) -> usize {
        if self.counts_chars() {
            text.chars().count()
        } else {
            text.len()
        }
    }

    fn is_secret(self) -> bool {
        matches!(self, Self::Nas(2) | Self::NativeAmPassword | Self::NativeAmTwoFactor)
    }
}

/// Look of a focused field's text, so the caret lines up with what the field drew before.
#[derive(Clone, Copy)]
pub(in crate::app_ui) struct FieldTextStyle {
    pub size: f32,
    pub weight: u16,
    pub color: Color,
    pub accent: Color,
    pub mono: bool,
}

/// Caret, selection and scroll of the one text field that has focus on a surface.
#[derive(Clone, Debug, Default)]
pub(in crate::app_ui) struct FieldEdit {
    field: Option<TextFieldId>,
    pub cursor: usize,
    pub anchor: Option<usize>,
    scroll_x: f32,
    /// `(byte index, x)` for every char boundary, measured when the field was last drawn.
    char_xs: Vec<(usize, f32)>,
    /// Cache key for `char_xs`: non-secret text (empty for secret), secret char count, style bits.
    char_xs_text: String,
    char_xs_key: (usize, u32, u16, bool, bool),
    text_rect: RectF,
    /// Bottom-left of the caret on this surface; the IME composition window goes here.
    caret_pos: Option<(f32, f32)>,
    pending_click: Option<(f32, f32)>,
}

impl FieldEdit {
    fn attach(&mut self, id: TextFieldId, text: &str) {
        if self.field != Some(id) {
            *self = Self {
                field: Some(id),
                cursor: text.len(),
                pending_click: self.pending_click,
                ..Self::default()
            };
        }
    }

    pub fn select_all(&mut self, id: TextFieldId, text: &str) {
        self.attach(id, text);
        self.anchor = Some(0);
        self.cursor = text.len();
        self.pending_click = None;
    }

    /// Remembers where the pointer went down; the caret moves there once the field is measured.
    pub fn note_click(&mut self, x: f32, y: f32) {
        self.pending_click = Some((x, y));
    }

    /// Puts the caret under the pointer and starts a selection, if `id` was drawn there.
    pub fn begin_select(&mut self, id: TextFieldId, x: f32, y: f32) -> bool {
        if self.field != Some(id) || !self.text_rect.contains(x, y) {
            return false;
        }
        self.cursor = self.hit_test(x);
        self.anchor = Some(self.cursor);
        self.pending_click = None;
        true
    }

    fn hit_test(&self, x: f32) -> usize {
        let rel = x - self.text_rect.x + self.scroll_x;
        self.char_xs
            .iter()
            .min_by(|a, b| (a.1 - rel).abs().total_cmp(&(b.1 - rel).abs()))
            .map_or(0, |&(idx, _)| idx)
    }

    fn x_of(&self, idx: usize) -> f32 {
        self.char_xs
            .iter()
            .rev()
            .find(|&&(b, _)| b <= idx)
            .map_or(0.0, |&(_, x)| x)
    }

    pub fn drag_to(&mut self, x: f32) {
        self.anchor.get_or_insert(self.cursor);
        self.cursor = self.hit_test(x);
    }

    pub fn edit<T>(
        &mut self,
        id: TextFieldId,
        text: &mut String,
        run: impl FnOnce(&mut TextEdit) -> T,
    ) -> (T, bool) {
        self.attach(id, text);
        let mut edit = TextEdit::new(text, &mut self.cursor, &mut self.anchor);
        let out = run(&mut edit);
        (out, edit.edited)
    }

    pub fn type_char(&mut self, id: TextFieldId, text: &mut String, ch: char) -> Option<bool> {
        if ch == '\u{08}' {
            return Some(self.edit(id, text, |e| e.backspace()).1);
        }
        if ch.is_control() {
            return None;
        }
        self.attach(id, text);
        let selected = selection(text, self.cursor, self.anchor)
            .map_or(0, |(a, b)| id.len_of(&text[a..b]));
        if id.len_of(text) - selected >= id.max_len() {
            return None;
        }
        Some(self.edit(id, text, |e| e.insert(ch.encode_utf8(&mut [0; 4]))).1)
    }

    /// Inserts pasted text at the caret, cut to what the field can still hold.
    pub fn paste(&mut self, id: TextFieldId, text: &mut String, pasted: &str) -> bool {
        self.attach(id, text);
        let clean: String = pasted.trim().chars().filter(|c| !c.is_control()).collect();
        let selected = selection(text, self.cursor, self.anchor)
            .map_or(0, |(a, b)| id.len_of(&text[a..b]));
        let room = id.max_len().saturating_sub(id.len_of(text) - selected);
        let fit = if id.counts_chars() {
            clean.char_indices().nth(room).map_or(clean.len(), |(i, _)| i)
        } else {
            clamp_idx(&clean, room)
        };
        self.edit(id, text, |e| e.insert(&clean[..fit])).1
    }

    pub fn key_down(
        &mut self,
        id: TextFieldId,
        text: &mut String,
        vk: u16,
        ctrl: bool,
        shift: bool,
    ) -> (KeyOutcome, bool) {
        self.edit(id, text, |e| e.key_down(vk, ctrl, shift, id.is_secret()))
    }

    /// Draws the text, selection and caret of the focused field inside `rect`.
    pub fn draw(
        &mut self,
        r: &mut D2DRenderer,
        id: TextFieldId,
        text: &str,
        rect: RectF,
        style: FieldTextStyle,
    ) {
        self.attach(id, text);
        self.cursor = clamp_idx(text, self.cursor);
        self.text_rect = rect;
        let is_secret = id.is_secret();
        let char_count = if is_secret { text.chars().count() } else { text.len() };
        let shown: std::borrow::Cow<'_, str> = if is_secret {
            std::borrow::Cow::Owned("•".repeat(char_count))
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        let style_key = (
            char_count,
            style.size.to_bits(),
            style.weight,
            style.mono,
            is_secret,
        );
        let cache_hit = !self.char_xs.is_empty()
            && self.char_xs_key == style_key
            && (is_secret || self.char_xs_text == text);
        if !cache_hit {
            self.char_xs =
                r.compute_single_line_char_xs_ex(&shown, style.size, style.weight, style.mono);
            self.char_xs_key = style_key;
            self.char_xs_text.clear();
            if !is_secret {
                self.char_xs_text.push_str(text);
            }
        }
        if is_secret {
            let real = text.char_indices().map(|(i, _)| i).chain([text.len()]);
            for (slot, idx) in self.char_xs.iter_mut().zip(real) {
                slot.0 = idx;
            }
        }
        let total = self.char_xs.last().map_or(0.0, |&(_, x)| x);
        self.scroll_x = self.scroll_x.clamp(0.0, (total - rect.w + 6.0).max(0.0));
        if let Some((x, y)) = self.pending_click.take() {
            if rect.contains(x, y) {
                self.cursor = self.hit_test(x);
                self.anchor = None;
            }
        }
        let caret = self.x_of(self.cursor);
        if caret - self.scroll_x > rect.w - 6.0 {
            self.scroll_x = caret - (rect.w - 6.0);
        } else if caret - self.scroll_x < 2.0 {
            self.scroll_x = (caret - 2.0).max(0.0);
        }

        r.push_clip(rect);
        let line_h = (style.size + 4.0).min(rect.h);
        let line_y = rect.y + (rect.h - line_h) * 0.5;
        if let Some((a, b)) = selection(text, self.cursor, self.anchor) {
            let (xa, xb) = (self.x_of(a), self.x_of(b));
            r.fill_rounded_rect(
                RectF::new(rect.x + xa - self.scroll_x, line_y - 1.0, (xb - xa).max(2.0), line_h + 2.0),
                4.0,
                style.accent.with_alpha(0.38),
            );
        }
        let text_r = RectF::new(rect.x - self.scroll_x, rect.y, total.max(rect.w) + 12.0, rect.h);
        if style.mono {
            r.draw_mono_text_raw(&shown, text_r, style.size, style.weight, style.color);
        } else {
            r.draw_text_raw(
                &shown,
                text_r,
                style.size,
                style.weight,
                style.color,
                TextAlign::Left,
                true,
                false,
            );
        }
        let caret_x = (rect.x + caret - self.scroll_x).clamp(rect.x, (rect.right() - 1.6).max(rect.x));
        r.fill_rounded_rect(RectF::new(caret_x, line_y, 1.6, line_h), 0.8, style.accent);
        r.pop_clip();
        self.caret_pos = Some((caret_x, line_y + line_h + 2.0));
    }

    /// Feeds what the caret looks like into a cached layer's key.
    pub fn hash_view(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.cursor.hash(h);
        self.anchor.hash(h);
        self.pending_click.is_some().hash(h);
    }

    pub fn caret_pos(&self, id: TextFieldId) -> Option<(f32, f32)> {
        self.caret_pos.filter(|_| self.field == Some(id))
    }
}

impl AppUi {
    /// The text field that keyboard input goes to, apart from the main search box.
    pub(in crate::app_ui) fn focused_text_field(&self) -> Option<TextFieldId> {
        if self.native_am_login.open {
            return Some(match self.native_am_login.active_field() {
                native_am_login::NativeAmLoginField::AppleId => TextFieldId::NativeAmAppleId,
                native_am_login::NativeAmLoginField::Password => TextFieldId::NativeAmPassword,
                native_am_login::NativeAmLoginField::TwoFactor => TextFieldId::NativeAmTwoFactor,
            });
        }
        if let Some(modal) = &self.metadata_editor {
            return Some(TextFieldId::MetadataField(modal.focused_field.min(5)));
        }
        if let Some(dialog) = &self.local_playlist_dialog {
            return dialog.edits_name().then_some(TextFieldId::PlaylistName);
        }
        if self.language_picker_focused() || self.plugins_ui.focused_input.is_some() {
            return None;
        }
        if let Some((target, _)) = self.network_proxy_editor.as_ref() {
            return Some(TextFieldId::Proxy(*target));
        }
        if self.custom_source_ui.url_focused {
            return Some(TextFieldId::CustomSourceUrl);
        }
        if self.custom_source_ui.custom_quality_focused {
            return Some(TextFieldId::CustomSourceCustomQuality);
        }
        if self.custom_source_ui.dl_custom_quality_focused {
            return Some(TextFieldId::CustomSourceDownloadCustomQuality);
        }
        if self.has_nas_editor_focus() {
            return self.nas_editor.focused_field.map(TextFieldId::Nas);
        }
        if self.route == PageRoute::LocalMusic && self.local_filter_focused {
            return Some(TextFieldId::LocalFilter);
        }
        if self.bili_video_stage.open
            && self.bili_video_stage.active_popover == Some(BiliVideoPopover::DanmakuSettings)
            && self.bili_video_stage.dm_block_focused
        {
            return Some(TextFieldId::DanmakuBlocklistInput);
        }
        (self.bili_video_stage.open
            && self.bili_video_stage.active_popover.is_none()
            && self.bili_video_stage.danmaku_focused)
            .then_some(TextFieldId::Danmaku)
    }

    /// True while a key press could be meant for a text field, so app shortcuts must stay quiet.
    pub fn text_input_active(&self) -> bool {
        self.search_focused
            || self.token_box_focused
            || self.spotify_token_box_focused
            || self.language_picker_focused()
            || self.plugins_ui.focused_input.is_some()
            || self.local_playlist_dialog.is_some()
            || self.native_am_login.open
            || self.metadata_editor.is_some()
            || self.focused_text_field().is_some()
            || (self.show_settings_overlay && self.settings_overlay_text_field_focused())
    }

    fn with_text_field<T>(
        &mut self,
        id: TextFieldId,
        run: impl FnOnce(&mut FieldEdit, &mut String) -> T,
    ) -> Option<T> {
        let text = match id {
            TextFieldId::Proxy(_) => &mut self.network_proxy_editor.as_mut()?.1,
            TextFieldId::CustomSourceUrl => &mut self.custom_source_ui.url_input,
            TextFieldId::CustomSourceCustomQuality => &mut self.custom_source_ui.custom_quality_input,
            TextFieldId::CustomSourceDownloadCustomQuality => {
                &mut self.custom_source_ui.dl_custom_quality_input
            }
            TextFieldId::Nas(0) => &mut self.nas_editor.path_or_url,
            TextFieldId::Nas(1) => &mut self.nas_editor.username,
            TextFieldId::Nas(2) => &mut self.nas_editor.password,
            TextFieldId::LocalFilter => &mut self.local_filter_query,
            TextFieldId::Danmaku => &mut self.bili_video_stage.danmaku_input,
            TextFieldId::PlaylistName => self.local_playlist_dialog.as_mut()?.name_mut(),
            TextFieldId::DanmakuBlocklistInput => &mut self.bili_video_stage.dm_block_input,
            TextFieldId::NativeAmAppleId => &mut self.native_am_login.apple_id,
            TextFieldId::NativeAmPassword => &mut self.native_am_login.password,
            TextFieldId::NativeAmTwoFactor => &mut self.native_am_login.code,
            TextFieldId::MetadataField(idx) => {
                let modal = self.metadata_editor.as_mut()?;
                modal.fields.get_mut(idx as usize)?
            }
            TextFieldId::Nas(_) | TextFieldId::SettingsSearch => return None,
        };
        Some(run(&mut self.field_edit, text))
    }

    fn after_text_field_edit(&mut self, id: TextFieldId, edited: bool) {
        if edited && id == TextFieldId::LocalFilter {
            self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
        }
    }

    pub(in crate::app_ui) fn text_field_char(&mut self, id: TextFieldId, ch: char) -> bool {
        let edited = self
            .with_text_field(id, |edit, text| edit.type_char(id, text, ch))
            .flatten();
        self.after_text_field_edit(id, edited == Some(true));
        edited.is_some()
    }

    pub(in crate::app_ui) fn text_field_paste(&mut self, id: TextFieldId, pasted: &str) {
        let edited = self.with_text_field(id, |edit, text| edit.paste(id, text, pasted));
        self.after_text_field_edit(id, edited == Some(true));
    }

    /// Editing keys for whichever text field has focus. Returns `(handled, text to copy)`.
    pub fn on_text_key_down(
        &mut self,
        vk: u16,
        ctrl: bool,
        shift: bool,
    ) -> (bool, Option<String>) {
        if self.close_prompt_open {
            return (false, None);
        }
        if self.native_am_login.open {
            if vk == 0x09 {
                self.native_am_login_cycle_field(shift);
                return (true, None);
            }
            if vk == 0x0D {
                self.native_am_login_submit();
                return (true, None);
            }
            if vk == 0x1B {
                self.native_am_login_cancel();
                return (true, None);
            }
            if self.native_am_login.busy {
                return (true, None);
            }
            self.note_user_interaction();
            let Some(id) = self.focused_text_field() else {
                return (true, None);
            };
            let Some((outcome, edited)) =
                self.with_text_field(id, |edit, text| edit.key_down(id, text, vk, ctrl, shift))
            else {
                return (true, None);
            };
            self.after_text_field_edit(id, edited);
            return (outcome.handled, outcome.copied);
        }
        if self.metadata_editor.is_some() {
            if vk == 0x09 {
                self.metadata_editor_cycle_field(shift);
                return (true, None);
            }
            if vk == 0x0D {
                self.submit_metadata_editor_save();
                return (true, None);
            }
            if vk == 0x1B {
                self.close_metadata_editor();
                return (true, None);
            }
            if self.metadata_editor.as_ref().is_some_and(|m| m.saving) {
                return (true, None);
            }
            self.note_user_interaction();
            let Some(id) = self.focused_text_field() else {
                return (true, None);
            };
            let Some((outcome, edited)) =
                self.with_text_field(id, |edit, text| edit.key_down(id, text, vk, ctrl, shift))
            else {
                return (true, None);
            };
            self.after_text_field_edit(id, edited);
            return (outcome.handled, outcome.copied);
        }
        if self.show_settings_overlay
            && !self.settings_window_view
            && self.local_playlist_dialog.is_none()
        {
            return self.settings_overlay_key_down(vk, ctrl, shift);
        }
        let Some(id) = self.focused_text_field() else {
            return self.on_search_key_down(vk, ctrl, shift);
        };
        self.note_user_interaction();
        let Some((outcome, edited)) =
            self.with_text_field(id, |edit, text| edit.key_down(id, text, vk, ctrl, shift))
        else {
            return (false, None);
        };
        self.after_text_field_edit(id, edited);
        (outcome.handled, outcome.copied)
    }

    pub(in crate::app_ui) fn draw_focused_text_field(
        &mut self,
        r: &mut D2DRenderer,
        id: TextFieldId,
        rect: RectF,
        style: FieldTextStyle,
    ) {
        self.with_text_field(id, |edit, text| edit.draw(r, id, text, rect, style));
    }

    /// Where the IME should show its composition text, in window coordinates (bottom of the caret).
    pub fn ime_caret_point(&self) -> (f32, f32) {
        if self.show_settings_overlay && !self.settings_window_view {
            if let Some((x, y)) = self
                .settings_overlay_surface
                .as_ref()
                .and_then(|s| s.ime_caret_point())
            {
                let panel = self.settings_overlay_rect;
                return (panel.x + x, panel.y + y);
            }
        } else if let Some(pos) = self
            .focused_text_field()
            .and_then(|id| self.field_edit.caret_pos(id))
        {
            return pos;
        }
        let sr = self.search_box_rect;
        let x = if self.search_caret_screen_x > sr.x + 12.0 {
            self.search_caret_screen_x.min(sr.right() - 12.0)
        } else {
            sr.x + 36.0
        };
        (x, sr.bottom() + 2.0)
    }
}
