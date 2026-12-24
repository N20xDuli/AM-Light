//! Playlists made from local songs: name and confirmation dialogs, their actions, and the
//! songs removed from the local list.

use super::*;

/// Row id of "新建播放列表…" in lists of playlists a song can be added to.
pub(in crate::app_ui) const NEW_LOCAL_PLAYLIST_ID: &str = "new-local-playlist";
pub(in crate::app_ui) const MAX_NAME_CHARS: usize = 80;

#[derive(Clone, Debug)]
pub enum LocalPlaylistAction {
    /// Asks for a name, then creates a playlist with these songs.
    New(Vec<AgentTrackInput>),
    Rename(String),
    Delete(String),
    RemoveTrack { playlist_id: String, track_id: String },
    RestoreRemovedSongs,
    /// Shows the local music menu's playlists from this one on.
    MenuFrom(usize),
    /// The same for the menu that adds selected songs to a playlist.
    BatchMenuFrom(usize),
    Confirm,
    Cancel,
}

#[derive(Clone, Debug)]
enum DialogKind {
    New(Vec<AgentTrackInput>),
    Rename(String),
    Delete(String),
}

#[derive(Clone, Debug)]
pub struct LocalPlaylistDialog {
    kind: DialogKind,
    /// The text being edited, or the playlist about to be deleted.
    name: String,
    input_rect: RectF,
}

impl LocalPlaylistDialog {
    /// Deleting only shows the name.
    pub(in crate::app_ui) fn edits_name(&self) -> bool {
        !matches!(self.kind, DialogKind::Delete(_))
    }

    pub(in crate::app_ui) fn name_mut(&mut self) -> &mut String {
        &mut self.name
    }
}

impl AppUi {
    /// Whether one of the small dialogs in the middle of the window blocks everything below it.
    pub(in crate::app_ui) fn center_prompt_open(&self) -> bool {
        self.close_prompt_open || self.local_playlist_dialog.is_some()
    }

    /// Where the input method window belongs while a playlist name is typed.
    pub fn local_playlist_ime_anchor(&self) -> Option<(f32, f32)> {
        self.local_playlist_dialog
            .as_ref()
            .filter(|d| d.edits_name() && d.input_rect.w > 0.0)
            .map(|d| {
                self.field_edit
                    .caret_pos(TextFieldId::PlaylistName)
                    .unwrap_or((d.input_rect.x + 12.0, d.input_rect.bottom() + 2.0))
            })
    }

    pub(in crate::app_ui) fn detail_tracks_contain(&self, track_id: &str) -> bool {
        self.detail_data.as_ref().is_some_and(|d| d.tracks.iter().any(|t| t.id == track_id))
    }

    /// Ids and names only: menus ask for them in every frame.
    pub(in crate::app_ui) fn local_playlist_names() -> Vec<(String, String)> {
        local_media::user_library()
            .playlists
            .iter()
            .map(|pl| (pl.id.clone(), pl.name.clone()))
            .collect()
    }

    pub(in crate::app_ui) fn writable_local_playlists(&self) -> Vec<MediaCardItem> {
        local_media::user_playlist_cards().into_iter().map(local_card_to_media_card).collect()
    }

    /// Changes the stored playlists or removed songs and refreshes every list that shows them.
    fn edit_user_library<R>(
        &mut self,
        change: impl FnOnce(&mut local_media::UserLibrary) -> R,
    ) -> Option<R> {
        let result = local_media::update_user_library(change);
        if self.wake_hwnd != 0 {
            self.rt.spawn_blocking(local_media::save_user_library_blocking);
        }
        let cards = self.writable_local_playlists();
        let merge = |list: &mut Vec<MediaCardItem>| {
            list.retain(|c| !local_media::is_user_playlist_id(&c.id));
            list.splice(0..0, cards.iter().cloned());
        };
        merge(&mut self.local_playlists);
        if self.settings.playback_backend == PlaybackBackend::Local {
            merge(&mut self.sidebar_playlists);
            merge(&mut self.home_playlists);
            merge(self.lib_cards.entry("playlists".to_string()).or_default());
            self.playlist_cache.upsert_sidebar_for(
                PlaybackBackend::Local,
                &self.sidebar_playlists,
                current_unix_sec(),
            );
            self.save_playlist_cache_async();
            self.lib_cards_rev = self.lib_cards_rev.wrapping_add(1);
            self.home_fallback_rev = self.home_fallback_rev.wrapping_add(1);
        }
        self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
        self.detail_history_cache.retain(|(_, d, _)| !local_media::is_user_playlist_id(&d.id));
        self.detail_mem_cache.retain(|_, (d, _)| !local_media::is_user_playlist_id(&d.id));
        if let PageRoute::ContainerDetail { id, .. } = &self.route {
            if let Some(detail) = local_media::user_playlist_detail(id) {
                self.show_user_playlist(detail);
            }
        }
        result
    }

    pub(in crate::app_ui) fn show_user_playlist(&mut self, detail: local_media::LocalDetail) {
        self.detail_loading = false;
        self.detail_data = Some(local_detail_to_container(detail));
        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
    }

    pub(in crate::app_ui) fn add_tracks_to_local_playlist(
        &mut self,
        playlist_id: &str,
        playlist_name: &str,
        tracks: Vec<AgentTrackInput>,
    ) {
        self.context_menu = None;
        if playlist_id == NEW_LOCAL_PLAYLIST_ID {
            self.handle_local_playlist_action(LocalPlaylistAction::New(tracks));
            return;
        }
        let added =
            self.edit_user_library(|lib| lib.add_tracks(playlist_id, &tracks)).unwrap_or(0);
        self.set_banner(
            if added > 0 {
                format!("已将 {added} 首歌曲添加到“{playlist_name}”")
            } else {
                format!("歌曲已在“{playlist_name}”中")
            },
            false,
        );
    }

    /// Takes songs off the local list for good. The files stay where they are.
    pub(in crate::app_ui) fn exclude_local_songs(&mut self, ids: HashSet<String>) {
        self.edit_user_library(|lib| lib.excluded.extend(ids));
        self.rescan_local_library_soon();
    }

    fn rescan_local_library_soon(&mut self) {
        if self.wake_hwnd == 0 {
            return;
        }
        if self.local_scanning {
            self.local_rescan_queued = true;
        } else {
            self.scan_local_library(true);
        }
    }

    fn open_local_playlist_dialog(&mut self, kind: DialogKind, name: String) {
        self.search_focused = false;
        self.local_filter_focused = false;
        // The old name starts selected, so typing replaces it.
        self.field_edit.select_all(TextFieldId::PlaylistName, &name);
        self.local_playlist_dialog =
            Some(LocalPlaylistDialog { kind, name, input_rect: RectF::default() });
    }

    pub(in crate::app_ui) fn handle_local_playlist_action(&mut self, action: LocalPlaylistAction) {
        self.context_menu = None;
        if let LocalPlaylistAction::BatchMenuFrom(first) = action {
            self.local_batch.playlist_menu_first = first;
            return;
        }
        if let LocalPlaylistAction::MenuFrom(first) = action {
            self.local_more_menu_first = first;
            return;
        }
        self.local_more_menu_open = false;
        let name_of = |id: &str| {
            local_media::user_library()
                .playlists
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        };
        match action {
            LocalPlaylistAction::New(tracks) => {
                self.open_local_playlist_dialog(DialogKind::New(tracks), String::new());
            }
            LocalPlaylistAction::Rename(id) => {
                if let Some(name) = name_of(&id) {
                    self.open_local_playlist_dialog(DialogKind::Rename(id), name);
                }
            }
            LocalPlaylistAction::Delete(id) => {
                if let Some(name) = name_of(&id) {
                    self.open_local_playlist_dialog(DialogKind::Delete(id), name);
                }
            }
            LocalPlaylistAction::RemoveTrack { playlist_id, track_id } => {
                self.edit_user_library(|lib| lib.remove_track(&playlist_id, &track_id));
            }
            LocalPlaylistAction::RestoreRemovedSongs => {
                let count = self
                    .edit_user_library(|lib| std::mem::take(&mut lib.excluded).len())
                    .unwrap_or(0);
                self.rescan_local_library_soon();
                self.set_banner(format!("已恢复 {count} 首歌曲"), false);
            }
            LocalPlaylistAction::Cancel => {
                self.closing_local_playlist_dialog = self.local_playlist_dialog.take();
            }
            LocalPlaylistAction::Confirm => self.confirm_local_playlist_dialog(),
            LocalPlaylistAction::MenuFrom(_) | LocalPlaylistAction::BatchMenuFrom(_) => {}
        }
    }

    fn confirm_local_playlist_dialog(&mut self) {
        let Some(dialog) = self.local_playlist_dialog.take() else {
            return;
        };
        let name = dialog.name.trim().to_string();
        if name.is_empty() {
            self.local_playlist_dialog = Some(dialog);
            return;
        }
        self.closing_local_playlist_dialog = Some(dialog.clone());
        match dialog.kind {
            DialogKind::New(tracks) => {
                self.edit_user_library(|lib| lib.create_playlist(&name, &tracks));
                self.set_banner(format!("已创建播放列表“{name}”"), false);
            }
            DialogKind::Rename(id) => {
                self.edit_user_library(|lib| lib.rename_playlist(&id, &name));
            }
            DialogKind::Delete(id) => {
                self.edit_user_library(|lib| lib.playlists.retain(|p| p.id != id));
                if matches!(&self.route, PageRoute::ContainerDetail { id: open, .. } if *open == id)
                {
                    self.navigate_to(if self.settings.playback_backend == PlaybackBackend::Local {
                        PageRoute::LibPlaylists
                    } else {
                        PageRoute::LocalMusic
                    });
                }
                self.set_banner(format!("已删除播放列表“{name}”"), false);
            }
        }
    }

    /// Takes every key while the dialog is open.
    pub(in crate::app_ui) fn local_playlist_dialog_input(&mut self, ch: char) -> bool {
        let Some(edits_name) = self.local_playlist_dialog.as_ref().map(|d| d.edits_name()) else {
            return false;
        };
        match ch {
            '\r' | '\n' => self.handle_local_playlist_action(LocalPlaylistAction::Confirm),
            '\u{1b}' => self.handle_local_playlist_action(LocalPlaylistAction::Cancel),
            _ if edits_name => {
                self.text_field_char(TextFieldId::PlaylistName, ch);
            }
            _ => {}
        }
        true
    }

    pub(in crate::app_ui) fn draw_local_playlist_dialog(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
    ) {
        let is_closing = self.local_playlist_dialog.is_none();
        let Some(mut dialog) = self
            .local_playlist_dialog
            .clone()
            .or_else(|| self.closing_local_playlist_dialog.clone())
        else {
            return;
        };
        let open_t = if self.settings.reduce_motion {
            if is_closing { 0.0 } else { 1.0 }
        } else {
            self.local_playlist_dialog_spring.value
        };
        if open_t <= 0.012 {
            return;
        }
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();
        let is_delete = matches!(dialog.kind, DialogKind::Delete(_));

        r.fill_rect(win_rect, Theme::scrim(0.60 * open_t.clamp(0.0, 1.0)));
        let mw = 400.0f32.min(win_rect.w - 24.0).max(200.0);
        let mh = 184.0f32;
        let modal =
            RectF::new(win_rect.center_x() - mw * 0.5, win_rect.center_y() - mh * 0.5, mw, mh);
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::LocalPlaylist(LocalPlaylistAction::Cancel),
        });
        self.hit_regions.push(HitRegion { rect: modal, action: UiAction::SwallowClick });

        let morph = compute_popover_morph(modal, RectF::default(), 20.0, open_t, is_closing, true);
        r.draw_liquid_glass_ex(
            morph.rect,
            morph.radius,
            22.0,
            if is_light {
                Color::rgba(252, 252, 255, 0.80)
            } else {
                Color::rgba(24, 26, 34, 0.28)
            },
            Theme::glass_rim_light(),
            morph.glass_alpha,
            morph.shadow_scale,
            morph.blur_boost,
            self.glass_off(),
        );
        if morph.content_alpha > 0.015 {
            let morph_guard = self.begin_popover_morph_content(r, modal, &morph);
            let px = modal.x + 24.0;
            let pw = modal.w - 48.0;
            let (title, confirm) = match dialog.kind {
                DialogKind::New(_) => ("新建播放列表", "创建"),
                DialogKind::Rename(_) => ("重命名播放列表", "保存"),
                DialogKind::Delete(_) => ("删除播放列表", "删除播放列表"),
            };
            r.draw_text(
                title,
                RectF::new(px, modal.y + 18.0, pw, 28.0),
                19.0,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let body = RectF::new(px, modal.y + 62.0, pw, 36.0);
            if is_delete {
                r.draw_text(
                    &format!("“{}”", dialog.name),
                    RectF::new(px - 6.0, body.y - 6.0, pw + 6.0, 22.0),
                    14.0,
                    600,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.draw_text(
                    "播放列表将被删除，歌曲文件不受影响。",
                    RectF::new(px, body.y + 18.0, pw, 22.0),
                    13.0,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            } else {
                dialog.input_rect = body;
                r.fill_rounded_rect(body, 10.0, Theme::ink(0.06));
                r.stroke_rounded_rect_inset(body, 10.0, Theme::accent().with_alpha(0.70), 1.2);
                let field = body.inset(12.0, 0.0);
                if dialog.name.is_empty() {
                    r.draw_text(
                        "播放列表名称",
                        field,
                        14.0,
                        400,
                        Theme::text_muted(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                if is_closing {
                    r.draw_text_raw(
                        &dialog.name,
                        field,
                        14.0,
                        400,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                } else {
                    let style = FieldTextStyle {
                        size: 14.0,
                        weight: 400,
                        color: Theme::text_primary(),
                        accent: Theme::accent(),
                        mono: false,
                    };
                    self.draw_focused_text_field(r, TextFieldId::PlaylistName, field, style);
                }
            }

            let btn_w = ((pw - 10.0) * 0.5).min(120.0);
            let btn_y = modal.bottom() - 52.0;
            let confirm_r = RectF::new(px + pw - btn_w, btn_y, btn_w, 34.0);
            let cancel_r = RectF::new(confirm_r.x - 10.0 - btn_w, btn_y, btn_w, 34.0);
            let enabled = !dialog.name.trim().is_empty();
            let accent = if is_delete { Color::rgb(255, 59, 48) } else { Theme::accent() };
            for (rect, label, variant, color, action) in [
                (
                    cancel_r,
                    "取消",
                    GlassBtnVariant::Regular,
                    Theme::text_primary(),
                    LocalPlaylistAction::Cancel,
                ),
                (
                    confirm_r,
                    confirm,
                    if enabled { GlassBtnVariant::Tinted(accent) } else { GlassBtnVariant::Subtle },
                    if enabled { Color::rgb(255, 255, 255) } else { Theme::text_muted() },
                    LocalPlaylistAction::Confirm,
                ),
            ] {
                r.draw_liquid_glass_button(
                    rect,
                    17.0,
                    variant,
                    rect.contains(self.mouse_pos.0, self.mouse_pos.1),
                    self.mouse_down,
                    self.mouse_pos,
                    self.glass_off(),
                );
                r.draw_text(label, rect, 13.0, 600, color, TextAlign::Center, true, false);
                self.hit_regions
                    .push(HitRegion { rect, action: UiAction::LocalPlaylist(action) });
            }
            Self::end_popover_morph_content(r, morph_guard);
        }
        if is_closing {
            self.hit_regions.truncate(hit_mark);
        } else {
            self.local_playlist_dialog = Some(dialog);
        }
    }
}
