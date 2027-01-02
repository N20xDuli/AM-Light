use super::*;

impl AppUi {
    // ========================================================================
    // Input & Action Dispatch
    // ========================================================================

    pub fn on_wheel(&mut self, delta_notches: f32) {
        self.tooltip.silence();
        let now = Instant::now();
        self.last_user_interaction_at = now;
        self.wheel.note(delta_notches, now);
        let px = self.wheel.travel(delta_notches, self.last_win_h, 1.0);

        if self.center_prompt_open() {
            return;
        }
        if self.native_am_login.open {
            return;
        }
        if self.metadata_editor.is_some() {
            return;
        }
        if self.local_folder_modal.is_some() {
            self.glide_wheel(GlideList::LocalFolders, px);
            return;
        }
        if self.local_more_menu_open
            || self.local_batch.playlist_menu_open
            || self.show_sidebar_footer_popover
        {
            return;
        }
        if self.artist_picker_modal.is_some() {
            self.glide_wheel(GlideList::ArtistPicker, px);
            return;
        }
        if self.whats_new_modal.is_some() {
            self.glide_wheel(GlideList::WhatsNew, px);
            return;
        }
        if self.transfer_modal.is_some() {
            self.glide_wheel(GlideList::TransferUnmatched, px);
            return;
        }
        if let Some(ref cm) = self.context_menu {
            let (mx, my) = self.mouse_pos;
            if cm.has_floating_submenu()
                && cm.submenu_max_scroll_y > 0.0
                && cm.submenu_rect.contains(mx, my)
            {
                self.glide_wheel(GlideList::ContextSubmenu, px);
                return;
            }
            if cm.max_scroll_y > 0.0 && cm.menu_rect.contains(mx, my) {
                self.glide_wheel(GlideList::ContextMenu, px);
                return;
            }
            // What lies under an open menu does not move.
            return;
        }
        if self.show_more_popover
            && self.more_popover_artist_submenu_open
            && self.more_popover_submenu_max_scroll_y > 0.0
            && self
                .more_popover_submenu_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            self.glide_wheel(GlideList::MoreSubmenu, px);
            return;
        }
        if self.ne_inbox.open {
            if self.ne_inbox.modal_rect.contains(self.mouse_pos.0, self.mouse_pos.1) {
                self.ne_inbox.scroll_by(px);
            }
            return;
        }
        if self.listen_together.modal_open {
            if self
                .listen_together
                .modal_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
            {
                self.listen_together.modal_scroll_target_y =
                    (self.listen_together.modal_scroll_target_y - px)
                        .clamp(0.0, self.listen_together.modal_max_scroll_y);
                if self.settings.reduce_motion {
                    self.listen_together.modal_scroll_y =
                        self.listen_together.modal_scroll_target_y;
                    self.listen_together.modal_scroll_vel_y = 0.0;
                }
            }
            return;
        }
        if self.comments_modal.open {
            if self
                .comments_modal
                .modal_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
            {
                self.comments_modal.scroll_by(px, self.settings.reduce_motion);
            }
            return;
        }
        if self.show_settings_overlay && !self.settings_overlay_has_child_modal() {
            self.settings_overlay_wheel(delta_notches);
            return;
        }
        if self.bili_video_stage.open {
            if self.bili_video_stage.confirm.is_some() {
                return;
            }
            let (mx, my) = self.mouse_pos;
            if self.bili_video_stage.active_popover.is_some() {
                if self.bili_video_stage.active_popover == Some(BiliVideoPopover::Volume)
                    && ((self.bili_video_stage.popover_rect.w > 0.0
                        && self.bili_video_stage.popover_rect.contains(mx, my))
                        || (self.bili_video_stage.volume_btn_rect.w > 0.0
                            && self.bili_video_stage.volume_btn_rect.contains(mx, my)))
                {
                    let delta = (delta_notches * 0.05).clamp(-0.20, 0.20) as f64;
                    let cur = self
                        .smtc
                        .volume
                        .unwrap_or(self.settings.playback_volume)
                        .clamp(0.0, 1.0);
                    let next = (cur + delta).clamp(0.0, 1.0);
                    self.execute_action(UiAction::SetVolumeRatio(next));
                    self.show_bili_shortcut_osd(format!("音量 {:.0}%", next * 100.0));
                    return;
                }
                if self.bili_video_stage.popover_rect.w > 0.0
                    && self.bili_video_stage.popover_rect.contains(mx, my)
                {
                    return;
                }
                self.bili_video_stage.active_popover = None;
                self.bili_video_stage.volume_popover_opened_by_hover = false;
                return;
            }
            let in_vol = (self.bili_video_stage.volume_bar_rect.w > 0.0
                && self
                    .bili_video_stage
                    .volume_bar_rect
                    .inset(-10.0, -10.0)
                    .contains(mx, my))
                || (self.bili_video_stage.volume_btn_rect.w > 0.0
                    && self
                        .bili_video_stage
                        .volume_btn_rect
                        .inset(-8.0, -8.0)
                        .contains(mx, my));
            let in_player = self.is_window_fullscreen
                || (self.bili_video_stage.player_rect.w > 0.0
                    && self.bili_video_stage.player_rect.contains(mx, my));
            if in_vol || in_player {
                self.bili_video_stage.pointer_in_player = true;
                self.bili_video_stage.pointer_left_player_at = None;
                self.bili_video_stage.last_player_activity_at = now;
                let portrait_swipe_wheel = !in_vol
                    && !self.is_window_fullscreen
                    && self.bili_video_stage.active_aspect_class
                        == page_bili_video::BiliVideoAspectClass::Portrait
                    && !self.settings.bili_portrait_scroll_volume;
                if portrait_swipe_wheel {
                    let cooled = self
                        .bili_video_stage
                        .portrait_last_wheel_switch_at
                        .is_none_or(|t| now.duration_since(t).as_millis() >= 300);
                    if cooled && delta_notches.abs() > 0.01 {
                        self.bili_video_stage.portrait_last_wheel_switch_at = Some(now);
                        let step = if delta_notches < 0.0 { 1 } else { -1 };
                        self.step_bili_portrait_video(step);
                    }
                    return;
                }
                let delta = (delta_notches * 0.05).clamp(-0.20, 0.20) as f64;
                let cur = self
                    .smtc
                    .volume
                    .unwrap_or(self.settings.playback_volume)
                    .clamp(0.0, 1.0);
                let next = (cur + delta).clamp(0.0, 1.0);
                self.execute_action(UiAction::SetVolumeRatio(next));
                self.show_bili_shortcut_osd(format!("音量 {:.0}%", next * 100.0));
                return;
            }
            if !self.is_window_fullscreen && my >= 44.0 {
                let pip_info = self.bili_video_stage.pip_info_rect;
                if pip_info.w > 1.0
                    && pip_info.h > 1.0
                    && pip_info.contains(mx, my)
                    && self.bili_video_stage.pip_info_max_scroll_y > 1.0
                {
                    let cur = self.bili_video_stage.pip_info_scroll_target_y;
                    let max_s = self.bili_video_stage.pip_info_max_scroll_y;
                    let next = (cur - px).clamp(0.0, max_s);
                    if (next - cur).abs() > 0.01 {
                        self.bili_video_stage.pip_info_scroll_target_y = next;
                        if self.settings.reduce_motion {
                            self.bili_video_stage.pip_info_scroll_y = next;
                            self.bili_video_stage.pip_info_scroll_vel_y = 0.0;
                        }
                        return;
                    }
                }
                let left_r = self.bili_video_stage.left_scroll_rect;
                let right_r = self.bili_video_stage.right_scroll_rect;
                let player_r = self.bili_video_stage.player_rect;
                let is_portrait = self.bili_video_stage.active_aspect_class
                    == page_bili_video::BiliVideoAspectClass::Portrait;
                let scroll_right = if right_r.w > 0.0 {
                    if is_portrait && player_r.w > 0.0 {
                        mx >= player_r.right()
                    } else {
                        let split_x = (left_r.right() + right_r.x) * 0.5;
                        mx >= split_x
                    }
                } else {
                    false
                };
                if scroll_right {
                    let in_outer_margin = mx > right_r.right();
                    self.bili_video_stage.right_scroll_target_y =
                        (self.bili_video_stage.right_scroll_target_y - px)
                            .clamp(0.0, self.bili_video_stage.right_max_scroll_y.max(0.0));
                    self.bili_video_stage.right_scroll_hold_sec = 1.05;
                    if in_outer_margin {
                        self.bili_video_stage.right_margin_flash_t = 1.0;
                    }
                    if self.settings.reduce_motion {
                        self.bili_video_stage.right_scroll_y =
                            self.bili_video_stage.right_scroll_target_y;
                        self.bili_video_stage.right_scroll_vel_y = 0.0;
                    }
                } else if left_r.w > 0.0 {
                    let in_single_right_margin = right_r.w <= 0.0 && mx > left_r.right();
                    self.bili_video_stage.left_scroll_target_y =
                        (self.bili_video_stage.left_scroll_target_y - px)
                            .clamp(0.0, self.bili_video_stage.left_max_scroll_y.max(0.0));
                    self.bili_video_stage.left_scroll_hold_sec = 1.05;
                    if in_single_right_margin {
                        self.bili_video_stage.right_margin_flash_t = 1.0;
                    }
                    if self.settings.reduce_motion {
                        self.bili_video_stage.left_scroll_y =
                            self.bili_video_stage.left_scroll_target_y;
                        self.bili_video_stage.left_scroll_vel_y = 0.0;
                    }
                }
            }
            return;
        }
        if self.show_lyrics_overlay {
            if matches!(
                self.effective_lyrics_view_engine(),
                crate::plugins::lyrics_canvas::LyricsViewEngine::Canvas { .. }
            ) {
                let _ = self.lyrics_canvas_host.handle_pointer_event(
                    crate::plugins::lyrics_canvas::CanvasPointerEvent::Wheel {
                        x: self.mouse_pos.0,
                        y: self.mouse_pos.1,
                        delta_y: px,
                    },
                );
                return;
            }
            if self.lyrics_view.show_queue
                && self
                    .lyrics_view
                    .queue_column_rect
                    .contains(self.mouse_pos.0, self.mouse_pos.1)
            {
                self.lyrics_view.on_queue_wheel(px);
                return;
            }
            if let Some(volume) = self
                .lyrics_view
                .volume_after_wheel(self.mouse_pos, px, self.smtc.volume)
            {
                self.execute_action(UiAction::SetVolumeRatio(volume));
                return;
            }
            if self
                .lyrics_view
                .lyrics_column_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
            {
                self.lyrics_view.animator.on_user_wheel(px);
            }
            return;
        }
        if self.show_output_device_popover
            && self.output_device_popover_rect.w > 0.0
            && self
                .output_device_popover_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            self.output_device_scroll_target_y = (self.output_device_scroll_target_y - px)
                .clamp(0.0, self.output_device_max_scroll_y);
            if self.settings.reduce_motion {
                self.output_device_scroll_y = self.output_device_scroll_target_y;
                self.output_device_scroll_vel_y = 0.0;
            }
            return;
        }
        if self.show_queue_popover
            && self.queue_popover_rect.w > 0.0
            && self
                .queue_popover_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            self.queue_scroll_target_y =
                (self.queue_scroll_target_y - px).clamp(0.0, self.queue_max_scroll_y);
            if self.settings.reduce_motion {
                self.queue_scroll_y = self.queue_scroll_target_y;
                self.queue_scroll_vel_y = 0.0;
            }
            return;
        }
        let on_volume = |rect: RectF| {
            rect.w > 0.0 && rect.inset(-6.0, -6.0).contains(self.mouse_pos.0, self.mouse_pos.1)
        };
        if self.bar_volume_visible
            && (on_volume(self.player_fx.volume_slot)
                || (self.show_volume_popover && on_volume(self.volume_popover_rect)))
        {
            self.player_fx.note_volume();
            let delta = (delta_notches * 0.05).clamp(-0.20, 0.20) as f64;
            let cur = self
                .smtc
                .volume
                .unwrap_or(self.settings.playback_volume)
                .clamp(0.0, 1.0);
            self.execute_action(UiAction::SetVolumeRatio((cur + delta).clamp(0.0, 1.0)));
            return;
        }
        if self.minimal_mode && self.context_menu.is_none() {
            if self.minimal_list_rect.w <= 0.0
                || self
                    .minimal_list_rect
                    .contains(self.mouse_pos.0, self.mouse_pos.1)
            {
                self.minimal_scroll_target_y =
                    (self.minimal_scroll_target_y - px).clamp(0.0, self.minimal_max_scroll_y);
                if self.settings.reduce_motion {
                    self.minimal_scroll_y = self.minimal_scroll_target_y;
                    self.minimal_scroll_vel_y = 0.0;
                }
            }
            return;
        }
        if self.sidebar_nav_rect.w > 0.0
            && self
                .sidebar_nav_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            self.sidebar_scroll_target_y =
                (self.sidebar_scroll_target_y - px).clamp(0.0, self.sidebar_max_scroll_y);
            if self.settings.reduce_motion {
                self.sidebar_scroll_y = self.sidebar_scroll_target_y;
            }
            return;
        }
        if self.narrow_sidebar_overlay_open {
            return;
        }
        if self.route == PageRoute::LocalMusic
            && self.local_master_rect.w > 0.0
            && self
                .local_master_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            self.local_master_scroll_target_y = (self.local_master_scroll_target_y - px)
                .clamp(0.0, self.local_master_max_scroll_y);
            if self.settings.reduce_motion {
                self.local_master_scroll_y = self.local_master_scroll_target_y;
                self.local_master_scroll_vel_y = 0.0;
            }
            return;
        }
        if matches!(self.route, PageRoute::ContainerDetail { .. })
            && self.detail_desc_max_scroll_y > 1.0
            && self.detail_desc_rect.w > 0.0
            && self.mouse_pos.1 >= TOP_BAR_GUARD_H
            && self
                .detail_desc_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
            && self.wheel.goes_to_box(
                px,
                self.detail_desc_scroll_target_y,
                self.detail_desc_max_scroll_y,
            )
        {
            let next = (self.detail_desc_scroll_target_y - px * 0.65)
                .clamp(0.0, self.detail_desc_max_scroll_y);
            // At either end the text hands the wheel on to the page.
            if (next - self.detail_desc_scroll_target_y).abs() > 0.01 {
                self.detail_desc_scroll_target_y = next;
                if self.settings.reduce_motion {
                    self.detail_desc_scroll_y = next;
                    self.detail_desc_scroll_vel_y = 0.0;
                }
                return;
            }
        }
        if self.last_win_w >= Theme::COMPACT_WIDTH
            && self.route == PageRoute::LibAlbums
            && self.albums_cover_flow
        {
            if self.mouse_pos.0 > 0.0 && self.mouse_pos.0 < self.last_sb_right_x {
                return;
            }
            let count = self.lib_cards.get("albums").map(|v| v.len()).unwrap_or(0);
            if count > 0 {
                let step = self.wheel.whole_steps(delta_notches);
                let max_i = (count - 1) as i32;
                self.cover_flow_target = (self.cover_flow_target - step).clamp(0, max_i);
                if self.settings.reduce_motion {
                    self.cover_flow_index = self.cover_flow_target as f32;
                }
            }
            return;
        }
        if self.last_win_w >= Theme::COMPACT_WIDTH
            && self.route == PageRoute::LibPlaylists
            && self.playlists_cover_flow
        {
            if self.mouse_pos.0 > 0.0 && self.mouse_pos.0 < self.last_sb_right_x {
                return;
            }
            let count = self.playlist_cover_flow_count();
            if count > 0 {
                let step = self.wheel.whole_steps(delta_notches);
                let max_i = (count - 1) as i32;
                self.playlists_cover_flow_target =
                    (self.playlists_cover_flow_target - step).clamp(0, max_i);
                if self.settings.reduce_motion {
                    self.playlists_cover_flow_index = self.playlists_cover_flow_target as f32;
                }
            }
            return;
        }
        if self.route == PageRoute::Settings
            && self.apple_park_preview_max_scroll_y > 1.0
            && self.apple_park_preview_rect.w > 0.0
            && self.mouse_pos.1 >= self.settings_nav.top_guard_bottom()
            && self
                .apple_park_preview_rect
                .contains(self.mouse_pos.0, self.mouse_pos.1)
            && self.wheel.goes_to_box(
                px,
                self.apple_park_preview_scroll_target_y,
                self.apple_park_preview_max_scroll_y,
            )
        {
            let next = (self.apple_park_preview_scroll_target_y - px * 0.85)
                .clamp(0.0, self.apple_park_preview_max_scroll_y);
            if (next - self.apple_park_preview_scroll_target_y).abs() > 0.01 {
                self.apple_park_preview_scroll_target_y = next;
                if self.settings.reduce_motion {
                    self.apple_park_preview_scroll_y = next;
                    self.apple_park_preview_scroll_vel_y = 0.0;
                }
                return;
            }
        }
        if self.route != PageRoute::Visualizer {
            self.wheel.goes_to_page();
            let wanted = self.scroll_target_y - px;
            self.scroll_target_y = wanted.clamp(0.0, self.max_scroll_y);
            let over = self.scroll_target_y - wanted;
            if over != 0.0
                && self.wheel.is_precise()
                && !self.settings.reduce_motion
                && self.max_scroll_y > 1.0
                && self.route != PageRoute::LocalMusic
            {
                self.page_stretch.push(over);
            }
            self.page_scrollbar
                .note_scroll_activity(self.settings.reduce_motion);
            if self.settings.reduce_motion {
                self.scroll_y = self.scroll_target_y;
            }
        }
    }

    /// Horizontal wheel, touchpad swipe or Shift+wheel at `(x, y)`; positive notches go right.
    /// Returns whether something scrolled.
    pub fn on_wheel_h(&mut self, notches: f32, x: f32, y: f32) -> bool {
        self.note_user_interaction();
        if self.has_blocking_modal()
            || self.context_menu.is_some()
            || self.show_settings_overlay
            || self.show_lyrics_overlay
            || self.bili_video_stage.open
            || self.minimal_mode
        {
            return false;
        }
        if self.shelf_wheel(notches, x, y) {
            return true;
        }
        if self.is_any_cover_flow_active() && x > self.last_sb_right_x && y > TOP_BAR_GUARD_H {
            // A touchpad sends many small steps: turn one cover per half notch.
            self.wheel_h_left += notches * 2.0;
            let covers = self.wheel_h_left.trunc();
            self.wheel_h_left -= covers;
            for _ in 0..covers.abs().min(8.0) as u32 {
                self.on_cover_flow_key(if covers > 0.0 { 0x27 } else { 0x25 });
            }
            return true;
        }
        false
    }

    pub(in crate::app_ui) fn clamp_search_byte_idx(&self, raw: usize) -> usize {
        text_edit::clamp_idx(&self.search_query, raw)
    }

    pub fn search_selection_range(&self) -> Option<(usize, usize)> {
        text_edit::selection(&self.search_query, self.search_cursor, self.search_sel_anchor)
    }

    pub fn search_selected_text(&self) -> Option<String> {
        let (a, b) = self.search_selection_range()?;
        Some(self.search_query[a..b].to_string())
    }

    fn edit_search<T>(&mut self, run: impl FnOnce(&mut text_edit::TextEdit) -> T) -> T {
        let mut edit = text_edit::TextEdit::new(
            &mut self.search_query,
            &mut self.search_cursor,
            &mut self.search_sel_anchor,
        );
        let out = run(&mut edit);
        if edit.edited {
            self.mark_search_query_edited();
        }
        out
    }

    pub fn search_select_all(&mut self) {
        self.search_sel_anchor = Some(0);
        self.search_cursor = self.search_query.len();
    }

    pub(in crate::app_ui) fn search_insert_str(&mut self, s: &str) {
        self.edit_search(|e| e.insert(s));
    }

    pub(in crate::app_ui) fn search_hit_test_x(&self, mouse_x: f32) -> usize {
        if self.search_query.is_empty() {
            return 0;
        }
        let text_left = self.search_box_rect.x + 36.0;
        let rel_x = (mouse_x - text_left + self.search_scroll_x).max(0.0);
        if self.search_char_xs.len() >= 2 {
            let mut best_idx = 0usize;
            let mut best_dist = f32::MAX;
            for &(b_idx, cx) in &self.search_char_xs {
                let d = (cx - rel_x).abs();
                if d < best_dist {
                    best_dist = d;
                    best_idx = b_idx;
                }
            }
            return self.clamp_search_byte_idx(best_idx);
        }
        self.search_query.len()
    }

    pub(in crate::app_ui) fn search_byte_to_x(&self, byte_idx: usize) -> f32 {
        let target = self.clamp_search_byte_idx(byte_idx);
        if target == 0 {
            return 0.0;
        }
        if let Some(&(_, x)) = self.search_char_xs.iter().find(|&&(b, _)| b == target) {
            return x;
        }
        self.search_char_xs
            .iter()
            .rev()
            .find(|&&(b, _)| b <= target)
            .map(|&(_, x)| x)
            .unwrap_or(0.0)
    }

    /// Handles navigation, selection, copy/cut/select-all and delete keys inside the search box.
    /// Returns `(handled, clipboard_text_to_write)`.
    pub fn on_search_key_down(
        &mut self,
        vk: u16,
        ctrl: bool,
        shift: bool,
    ) -> (bool, Option<String>) {
        self.note_user_interaction();
        if !self.search_focused {
            return (false, None);
        }
        let out = self.edit_search(|e| e.key_down(vk, ctrl, shift, false));
        (out.handled, out.copied)
    }

    pub fn on_char_input(&mut self, ch: char) -> bool {
        self.note_user_interaction();
        if self.native_am_login.open {
            return self.native_am_login_char_input(ch);
        }
        if self.metadata_editor.is_some() {
            return self.metadata_editor_char_input(ch);
        }
        if self.activate_key_focus(ch) {
            return true;
        }
        if self.qr_zoom_open {
            if ch == '\u{1b}' || ch == '\r' {
                self.execute_action(UiAction::CloseQrZoomModal);
            }
            return true;
        }
        if self.close_prompt_open {
            if let Some(prompt) = self.confirm_prompt.as_ref() {
                if ch == '\r' {
                    let accept = !prompt.destructive;
                    self.execute_action(if accept {
                        UiAction::ConfirmPromptAccept
                    } else {
                        UiAction::ClosePromptCancel
                    });
                }
                return true;
            }
        }
        if self.ne_inbox.create_playlist_open {
            if ch == '\u{1b}' {
                self.execute_action(UiAction::CloseNetEaseCreatePlaylist);
            } else if ch == '\u{8}' {
                self.ne_inbox.create_playlist_name.pop();
            } else if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::SubmitNetEaseCreatePlaylist);
            } else if !ch.is_control() && self.ne_inbox.create_playlist_name.chars().count() < 40 {
                self.ne_inbox.create_playlist_name.push(ch);
            }
            return true;
        }
        if self.ne_inbox.open && self.ne_inbox.active_thread.is_some() && self.ne_inbox.composer_focused {
            if ch == '\u{1b}' {
                self.execute_action(UiAction::CloseNetEaseInbox);
            } else if ch == '\u{8}' {
                self.ne_inbox.pop_composer_char();
            } else if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::NetEaseInboxSend);
            } else {
                self.ne_inbox.push_composer_char(ch);
            }
            return true;
        }
        if self.local_playlist_dialog_input(ch) || self.dialog_char_input(ch) {
            return true;
        }
        if self.menu_has_keys() {
            self.menu_char_input(ch);
            return true;
        }
        if self.show_settings_overlay && !self.settings_window_view {
            return self.settings_overlay_text(ch);
        }
        if self.language_picker_focused() {
            self.language_picker_input(ch);
            return true;
        }
        if self.handle_plugin_char_input(ch) {
            return true;
        }
        if let Some((target, _)) = self.network_proxy_editor.as_ref() {
            if ch == '\u{1b}' {
                self.network_proxy_editor = None;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                let target = *target;
                self.execute_action(UiAction::SaveNetworkProxyUrl(target));
                return true;
            }
        }
        if let Some((target, _)) = self.network_proxy_editor.as_ref() {
            return self.text_field_char(TextFieldId::Proxy(*target), ch);
        }
        if self.custom_source_ui.url_focused {
            if ch == '\u{1b}' {
                self.custom_source_ui.url_focused = false;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::CustomSourceImportUrl);
                return true;
            }
            return self.text_field_char(TextFieldId::CustomSourceUrl, ch);
        }
        if self.custom_source_ui.custom_quality_focused {
            if ch == '\u{1b}' {
                self.custom_source_ui.custom_quality_focused = false;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::ApplyCustomSourceQualityInput);
                return true;
            }
            return self.text_field_char(TextFieldId::CustomSourceCustomQuality, ch);
        }
        if self.custom_source_ui.dl_custom_quality_focused {
            if ch == '\u{1b}' {
                self.custom_source_ui.dl_custom_quality_focused = false;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::ApplyDownloadCustomSourceQualityInput);
                return true;
            }
            return self.text_field_char(TextFieldId::CustomSourceDownloadCustomQuality, ch);
        }
        if self.has_nas_editor_focus() {
            if ch == '\u{1b}' {
                self.nas_editor.focused_field = None;
                return true;
            }
            if ch == '\t' {
                let next = (self.nas_editor.focused_field.unwrap_or(0) + 1) % 3;
                self.nas_editor.focused_field = Some(next);
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::SaveNasSource);
                return true;
            }
            let field = self.nas_editor.focused_field.unwrap_or(0);
            return self.text_field_char(TextFieldId::Nas(field), ch);
        }
        if self.route == PageRoute::LocalMusic && self.local_filter_focused {
            if ch == '\u{1b}' || ch == '\r' || ch == '\n' {
                self.local_filter_focused = false;
                return true;
            }
            return self.text_field_char(TextFieldId::LocalFilter, ch);
        }
        if self.bili_video_stage.open && self.bili_video_stage.confirm.is_some() {
            return true;
        }
        if self.bili_video_stage.open
            && self.bili_video_stage.active_popover == Some(BiliVideoPopover::DanmakuSettings)
            && self.bili_video_stage.dm_block_focused
        {
            if ch == '\u{1b}' {
                self.bili_video_stage.dm_block_focused = false;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.add_bili_danmaku_block_rule_from_input();
                return true;
            }
            return self.text_field_char(TextFieldId::DanmakuBlocklistInput, ch);
        }
        if self.bili_video_stage.open && self.bili_video_stage.active_popover.is_some() {
            self.bili_video_stage.active_popover = None;
            self.bili_video_stage.dm_block_focused = false;
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.danmaku_focused {
            if ch == '\u{1b}' {
                self.bili_video_stage.danmaku_focused = false;
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.execute_action(UiAction::SubmitBiliDanmaku);
                return true;
            }
            return self.text_field_char(TextFieldId::Danmaku, ch);
        }
        if !self.search_focused {
            // Global shortcuts when not typing in search box
            match ch {
                // The key press already did it, in `on_bili_video_key_down`.
                ' ' if self.bili_video_stage.open && !self.has_blocking_modal() => return true,
                ' ' => {
                    self.execute_action(UiAction::TogglePlayPause);
                    return true;
                }
                'l' | 'L' if !self.has_blocking_modal() => {
                    self.execute_action(UiAction::ToggleLyricsOverlay);
                    return true;
                }
                _ => return false,
            }
        }
        if ch == '\u{08}' {
            self.edit_search(|e| e.backspace());
            return true;
        }
        if ch == '\r' || ch == '\n' {
            if let Some(h) = self.search_debounce_abort.take() {
                h.abort();
            }
            self.last_search_typed = None;
            let q = self.search_query.trim().to_string();
            if !q.is_empty() {
                self.dispatch_search(q);
                if self.narrow_sidebar_overlay_open {
                    // The results lie below the drawer.
                    self.search_focused = false;
                    self.execute_action(UiAction::CloseNarrowSidebarOverlay);
                }
                self.store_recent_searches();
            }
            return true;
        }
        if ch == '\u{1b}' {
            self.search_focused = false;
            self.search_sel_anchor = None;
            return true;
        }
        if !ch.is_control() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            self.search_insert_str(s);
            return true;
        }
        false
    }

    pub fn apply_pasted_user_token(&mut self, raw: &str) -> bool {
        if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb {
            self.set_banner("网页模式请通过 Apple ID 原生登录授权，无需粘贴令牌".to_string(), true);
            return false;
        }
        if self.settings.playback_backend == PlaybackBackend::AppleMusicNative
            && runtime_ctx::native_media_token().is_some()
        {
            self.set_banner(
                "当前使用 Apple ID 原生登录授权，无需粘贴令牌".to_string(),
                true,
            );
            return false;
        }
        let norm = am_api::normalize_user_token(raw);
        if norm.is_empty() {
            self.set_banner(
                "剪贴板中没有有效的 Media-User-Token".to_string(),
                true,
            );
            return false;
        }
        self.settings.user_token = norm.clone();
        self.settings.token_cleared_by_user = false;
        self.bump_sidebar_epoch();
        self.save_settings();
        self.token_box_focused = false;

        let cur_route = self.route.clone();
        self.dispatch_background_playlist_sync();
        if matches!(
            cur_route,
            PageRoute::LibRecent
                | PageRoute::LibArtists
                | PageRoute::LibAlbums
                | PageRoute::LibSongs
                | PageRoute::LibForYou
                | PageRoute::LibPlaylists
        ) {
            self.fetch_library_route(&cur_route);
        }

        // Automatically verify & detect account storefront on paste
        let sf = Some(self.settings.storefront.clone());
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let utok_verify = Some(norm.clone());
        self.rt.spawn(async move {
            if let Ok(res) = am_api::verify_am_auth(utok_verify, sf).await {
                let _ = tx.send(AsyncMsg::AuthVerified(res));
                Self::post_ui_wake(hwnd);
            }
        });

        self.set_banner(
            "已保存授权".to_string(),
            false,
        );
        true
    }

    pub fn on_paste_text(&mut self, pasted: &str) -> bool {
        self.note_user_interaction();
        if self.native_am_login.open {
            return self.native_am_login_paste(pasted);
        }
        if self.metadata_editor.is_some() {
            return self.metadata_editor_paste(pasted);
        }
        if self.local_playlist_dialog.is_some() {
            if self.focused_text_field() == Some(TextFieldId::PlaylistName) {
                self.text_field_paste(TextFieldId::PlaylistName, pasted);
            }
            return true;
        }
        if self.qr_zoom_open {
            return false;
        }
        if self.close_prompt_open {
            return false;
        }
        if self.show_settings_overlay && !self.settings_window_view {
            return self.settings_overlay_paste(pasted);
        }
        if self.language_picker_focused() {
            self.settings_nav.lyrics_font_language_query = pasted.trim().chars()
                .filter(|c| !c.is_control()).take(24).collect();
            return true;
        }
        if self.ne_inbox.create_playlist_open {
            let clean: String = pasted.trim().chars().filter(|c| !c.is_control()).take(40).collect();
            self.ne_inbox.create_playlist_name.push_str(&clean);
            return true;
        }
        if self.ne_inbox.open && self.ne_inbox.active_thread.is_some() && self.ne_inbox.composer_focused {
            for ch in pasted.chars() {
                self.ne_inbox.push_composer_char(ch);
            }
            return true;
        }
        if self.listen_together.modal_open && !self.listen_together.in_room {
            if self.join_listen_together_from_text(pasted) {
                return true;
            }
        }
        if self.show_lyrics_overlay {
            let trimmed = pasted.trim().trim_matches('"');
            let looks_like_lyrics_path = !trimmed.is_empty()
                && !trimmed.contains('\n')
                && !trimmed.contains('\r')
                && (trimmed.contains('\\') || trimmed.contains('/') || trimmed.contains(':'))
                && std::path::Path::new(trimmed)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        matches!(e.to_ascii_lowercase().as_str(), "ttml" | "lrc" | "yrc" | "txt")
                    });
            if looks_like_lyrics_path {
                return self.import_lyrics_from_path(std::path::Path::new(trimmed));
            }
            if let Some(parsed) = lyrics::parse_any_lyrics_file(pasted) {
                let key = self.attach_manual_lyrics(parsed.clone());
                self.rt.spawn_blocking(move || lyrics::save_manual_lyrics(&key, &parsed, None));
                self.set_banner("已载入歌词".to_string(), false);
                return true;
            }
        }
        let clean: String = pasted.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return false;
        }
        if self.bili_video_stage.open
            && self.bili_video_stage.active_popover == Some(BiliVideoPopover::DanmakuSettings)
            && self.bili_video_stage.dm_block_focused
        {
            self.text_field_paste(TextFieldId::DanmakuBlocklistInput, &clean);
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.active_popover.is_some() {
            self.bili_video_stage.active_popover = None;
            self.bili_video_stage.dm_block_focused = false;
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.danmaku_focused {
            let used = self.bili_video_stage.danmaku_input.chars().count();
            self.text_field_paste(TextFieldId::Danmaku, &clean);
            if self.bili_video_stage.danmaku_input.chars().count() == bilibili_api::BILI_DANMAKU_MAX_CHARS
                && used + clean.trim().chars().count() > bilibili_api::BILI_DANMAKU_MAX_CHARS
            {
                self.set_banner("弹幕最多 100 字，超出部分已截去".to_string(), true);
            }
            return true;
        }
        if self.route == PageRoute::LocalMusic && self.local_filter_focused {
            self.text_field_paste(TextFieldId::LocalFilter, &clean);
            return true;
        }
        if self.handle_plugin_paste_text(&clean) {
            return true;
        }
        if let Some(id) = self.focused_text_field() {
            self.text_field_paste(id, &clean);
            return true;
        }
        // Smart token/cookie paste: detect NetEase MUSIC_U, QQ Music uin/qm_keyst, Bilibili SESSDATA, or Apple Media-User-Token!
        if self.route == PageRoute::Settings && !self.search_focused {
            if self.settings.playback_backend == PlaybackBackend::NetEase || pasted.contains("MUSIC_U=") {
                if self.apply_pasted_netease_cookie(pasted) {
                    return true;
                }
            }
            // `uin=` without a key is a truncated QQ cookie; the helper explains what is missing.
            if (self.settings.playback_backend == PlaybackBackend::QQMusic
                && pasted.contains("uin="))
                || pasted.contains("qm_keyst=")
                || pasted.contains("qqmusic_key=")
            {
                if self.apply_pasted_qq_cookie(pasted) {
                    return true;
                }
            }
            if self.settings.playback_backend == PlaybackBackend::KuGou
                || kugou_api::looks_like_kugou_cookie(pasted)
            {
                if self.apply_pasted_kugou_cookie(pasted) {
                    return true;
                }
            }
            if self.settings.playback_backend == PlaybackBackend::Bilibili
                || pasted.contains("SESSDATA=")
            {
                if self.apply_pasted_bili_cookie(pasted) {
                    return true;
                }
            }
            if (self.settings.playback_backend == PlaybackBackend::Spotify
                && Self::looks_like_spotify_credential(pasted))
                || self.spotify_token_box_focused
            {
                if self.apply_pasted_spotify_token(pasted) {
                    return true;
                }
            }
        }
        if self.token_box_focused || am_api::looks_like_media_user_token(pasted) {
            if self.settings.playback_backend == PlaybackBackend::AppleMusicWeb
                || (self.settings.playback_backend == PlaybackBackend::AppleMusicNative
                    && runtime_ctx::native_media_token().is_some())
            {
                let _ = self.apply_pasted_user_token(pasted);
                return true;
            }
            if !am_api::could_be_media_user_token(pasted) {
                self.set_banner(
                    "粘贴的内容不是有效的 Media-User-Token，未保存".to_string(),
                    true,
                );
                return true;
            }
            self.search_focused = false;
            return self.apply_pasted_user_token(pasted);
        }
        if self.search_focused {
            self.search_insert_str(&clean);
            return true;
        }
        false
    }

    pub fn on_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let prev = self.mouse_pos;
        let move_eps = if self.active_drag.is_some() { 0.05 } else { 0.5 };
        let moved = (x - prev.0).abs() > move_eps || (y - prev.1).abs() > move_eps;
        if moved {
            let now = Instant::now();
            self.last_mouse_move_at = now;
            if x >= 0.0 && y >= 0.0 {
                self.last_user_interaction_at = now;
            }
        }
        self.mouse_pos = (x, y);
        if self.mouse_down && self.active_drag.is_some() {
            self.note_user_interaction();
            self.apply_drag_at_xy(x, y, false);
            return true;
        }
        if moved {
            self.menu_nav.hot = None;
        }
        if moved
            && !self.mouse_down
            && !self.show_settings_overlay
            && !self.center_prompt_open()
            && self.transfer_modal.is_none()
            && self.local_folder_modal.is_none()
            && !self.listen_together.modal_open
            && self.update_modal.is_none()
            && self.whats_new_modal.is_none()
            && self.artist_picker_modal.is_none()
            && !self.comments_modal.open
            && !self.bili_video_stage.open
        {
            self.update_cascading_submenu_hover(x, y);
        }

        let was_in_banner = self.banner_hovered;
        let now_in_banner = self.banner_text.is_some()
            && self.banner_toast_rect.w > 0.0
            && x >= 0.0
            && y >= 0.0
            && self.banner_toast_rect.contains(x, y);
        let banner_hover_changed = was_in_banner != now_in_banner;
        if banner_hover_changed {
            self.banner_hovered = now_in_banner;
            self.banner_hover_last_at = if now_in_banner {
                Some(Instant::now())
            } else {
                None
            };
        }
        if self.show_settings_overlay
            && !self.settings_window_view
            && !self.settings_overlay_has_child_modal()
        {
            let changed = self.settings_overlay_mouse_move(x, y);
            self.last_hovered_interactive = self.settings_overlay_is_interactive_at(x, y);
            return changed || banner_hover_changed;
        }
        if self.comments_modal.open {
            let hit_idx = if x >= 0.0 && y >= 0.0 {
                self.hit_regions
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, hr)| hr.rect.contains(x, y))
                    .and_then(|(idx, hr)| {
                        let interactive = match &hr.action {
                            UiAction::Comments(CommentsModalAction::Close) => {
                                self.comments_modal.modal_rect.contains(x, y)
                            }
                            UiAction::Comments(CommentsModalAction::CloseDropdown) => false,
                            UiAction::Comments(_) => true,
                            _ => false,
                        };
                        interactive.then_some(idx)
                    })
            } else {
                None
            };
            let over = hit_idx.is_some();
            let changed =
                hit_idx != self.last_comments_hover_hit || over != self.last_hovered_interactive;
            self.last_comments_hover_hit = hit_idx;
            self.last_hovered_interactive = over;
            return changed || banner_hover_changed;
        }
        if self.bili_video_stage.open {
            let now = Instant::now();
            let active_area = if self.is_window_fullscreen {
                self.bili_video_stage.stage_rect
            } else {
                self.bili_video_stage.player_rect
            };
            let was_in_player = self.bili_video_stage.pointer_in_player;
            let in_player = x >= 0.0 && y >= 0.0 && active_area.w > 1.0 && active_area.contains(x, y);
            let hud_woke = in_player && moved && self.bili_video_stage.hud_alpha < 0.99;
            if in_player {
                self.bili_video_stage.pointer_in_player = true;
                self.bili_video_stage.pointer_left_player_at = None;
                if moved {
                    self.bili_video_stage.last_player_activity_at = now;
                }
            } else if was_in_player {
                self.bili_video_stage.pointer_in_player = false;
                self.bili_video_stage.pointer_left_player_at = Some(now);
            }

            let mut vol_pop_changed = false;
            let vol_btn = self.bili_video_stage.volume_btn_rect;
            if vol_btn.w > 1.0 && x >= 0.0 && y >= 0.0 {
                if vol_btn.contains(x, y) && self.bili_video_stage.active_popover.is_none() {
                    self.bili_video_stage.active_popover = Some(BiliVideoPopover::Volume);
                    self.bili_video_stage.volume_popover_opened_by_hover = true;
                    self.bili_video_stage.popover_anchor = vol_btn;
                    self.bili_video_stage.popover_open_t =
                        if self.settings.reduce_motion { 1.0 } else { 0.0 };
                    vol_pop_changed = true;
                } else if self.bili_video_stage.active_popover == Some(BiliVideoPopover::Volume)
                    && self.bili_video_stage.volume_popover_opened_by_hover
                    && !self.mouse_down
                {
                    let pop = self.bili_video_stage.popover_rect;
                    let in_btn = vol_btn.inset(-8.0, -8.0).contains(x, y);
                    let in_pop = pop.w > 1.0 && pop.inset(-10.0, -10.0).contains(x, y);
                    let in_bridge = if pop.w > 1.0 {
                        let bx0 = vol_btn.x.min(pop.x) - 8.0;
                        let bx1 = vol_btn.right().max(pop.right()) + 8.0;
                        let by0 = vol_btn.y.min(pop.y);
                        let by1 = vol_btn.bottom().max(pop.bottom());
                        RectF::new(bx0, by0, (bx1 - bx0).max(1.0), (by1 - by0).max(1.0))
                            .contains(x, y)
                    } else {
                        false
                    };
                    if pop.w > 1.0 && !in_btn && !in_pop && !in_bridge {
                        self.bili_video_stage.active_popover = None;
                        self.bili_video_stage.volume_popover_opened_by_hover = false;
                        vol_pop_changed = true;
                    }
                }
            }

            let hit_idx = if x >= 0.0 && y >= 0.0 {
                self.hit_regions
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, hr)| hr.rect.contains(x, y))
                    .and_then(|(idx, hr)| (!matches!(hr.action, UiAction::SwallowClick)).then_some(idx))
            } else {
                None
            };
            let hit_changed = hit_idx != self.bili_video_stage.last_hover_hit_idx;
            self.bili_video_stage.last_hover_hit_idx = hit_idx;
            let over = hit_idx.is_some();
            let over_changed = over != self.last_hovered_interactive;
            self.last_hovered_interactive = over;

            let left_r = self.bili_video_stage.left_scroll_rect;
            let right_r = self.bili_video_stage.right_scroll_rect;
            let player_r = self.bili_video_stage.player_rect;
            let pip_info_r = self.bili_video_stage.pip_info_rect;
            let is_portrait = self.bili_video_stage.active_aspect_class
                == page_bili_video::BiliVideoAspectClass::Portrait;
            let is_fs = self.is_window_fullscreen;
            let zone_of = |px: f32, py: f32| -> u8 {
                if is_fs || px < 0.0 || py < 44.0 {
                    return 0;
                }
                if player_r.w > 0.0 && player_r.contains(px, py) {
                    return 0;
                }
                if pip_info_r.w > 1.0 && pip_info_r.h > 1.0 && pip_info_r.contains(px, py) {
                    return 3;
                }
                if right_r.w > 0.0 {
                    let is_right = if is_portrait && player_r.w > 0.0 {
                        px >= player_r.right()
                    } else {
                        px >= (left_r.right() + right_r.x) * 0.5
                    };
                    if is_right { 2 } else { 1 }
                } else if left_r.w > 0.0 {
                    1
                } else {
                    0
                }
            };
            let scroll_zone_changed = zone_of(prev.0, prev.1) != zone_of(x, y);
            let is_playing = self.smtc.status == "Playing" && !self.playback_loading;

            return is_playing
                || was_in_player != in_player
                || hit_changed
                || over_changed
                || hud_woke
                || vol_pop_changed
                || scroll_zone_changed
                || banner_hover_changed
                || self.bili_video_stage.has_active_player_layout_anim()
                || self.bili_video_stage.has_active_scroll();
        }
        if self.show_lyrics_overlay {
            if moved
                && self.context_menu.is_none()
                && matches!(
                    self.effective_lyrics_view_engine(),
                    crate::plugins::lyrics_canvas::LyricsViewEngine::Canvas { .. }
                )
            {
                let was_hit = self.lyrics_canvas_host.is_interactive_at(prev.0, prev.1);
                let now_hit = self.lyrics_canvas_host.is_interactive_at(x, y);
                let _ = self.lyrics_canvas_host.handle_pointer_event(
                    crate::plugins::lyrics_canvas::CanvasPointerEvent::Hover { x, y },
                );
                if was_hit || now_hit {
                    return true;
                }
            }
            if self.settings.lyrics_immersive_mode || self.is_window_fullscreen {
                return true;
            }
            let was_in_pill = prev.0 >= 0.0
                && prev.1 >= 0.0
                && self.lyrics_view.is_bottom_pill_hotzone(prev.0, prev.1);
            let now_in_pill =
                x >= 0.0 && y >= 0.0 && self.lyrics_view.is_bottom_pill_hotzone(x, y);
            if was_in_pill != now_in_pill || now_in_pill {
                return true;
            }
            if banner_hover_changed {
                return true;
            }
        }
        let was_in_tb = prev.0 >= 0.0 && prev.1 >= 0.0 && prev.1 < TOP_BAR_GUARD_H;
        let now_in_tb = x >= 0.0 && y >= 0.0 && y < TOP_BAR_GUARD_H;
        if self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && (!self.viz_state.style.is_instrument() || self.is_window_fullscreen)
            && self.immersive_viz_hud_alpha < 0.99
        {
            return true;
        }
        let tb_changed = was_in_tb != now_in_tb;
        let main_hit_idx = if x >= 0.0 && y >= 0.0 {
            self.hit_regions
                .iter()
                .enumerate()
                .rev()
                .find(|(_, hr)| hr.rect.contains(x, y))
                .and_then(|(idx, hr)| (!matches!(hr.action, UiAction::SwallowClick)).then_some(idx))
        } else {
            None
        };
        let main_hit_changed = main_hit_idx != self.bili_video_stage.last_main_hover_hit_idx;
        self.bili_video_stage.last_main_hover_hit_idx = main_hit_idx;
        let over_now = main_hit_idx.is_some();
        let changed_over = over_now != self.last_hovered_interactive;
        self.last_hovered_interactive = over_now;
        // Only wake idle/paused renders when pointer actually hits/leaves an interactive control,
        // enters/exits topbar or open glass popover, or while hover/toggle/glass springs are settling!
        // Never return unconditionally (eliminates paused 125-300+ FPS mouse storms!).
        let near_vol_trigger = !self.settings.player_bar_volume_expanded
            && self.bar_volume_visible
            && self.volume_popover_anchor.w > 0.0
            && RectF::new(
                self.volume_popover_anchor.x - 3.0,
                self.volume_popover_anchor.y - 8.0,
                self.volume_popover_anchor.w + 9.0,
                self.volume_popover_anchor.h + 14.0,
            )
            .contains(x, y);
        let near_glass_overlay = now_in_tb
            || near_vol_trigger
            || self.show_volume_popover
            || self.context_menu.is_some()
            || self.show_queue_popover
            || self.show_more_popover
            || self.show_output_device_popover
            || self.show_sidebar_footer_popover
            || self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.transfer_modal.is_some()
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some();
        let was_in_sb = prev.0 >= 0.0
            && prev.1 >= 0.0
            && self.page_scrollbar.last_hit_rect.w > 0.0
            && self.page_scrollbar.last_hit_rect.contains(prev.0, prev.1);
        let now_in_sb = x >= 0.0
            && y >= 0.0
            && self.page_scrollbar.last_hit_rect.w > 0.0
            && self.page_scrollbar.last_hit_rect.contains(x, y);
        let was_in_az = prev.0 >= 0.0
            && prev.1 >= 0.0
            && self.alpha_index.hit_rect.w > 0.0
            && self.alpha_index.hit_rect.contains(prev.0, prev.1);
        let now_in_az = x >= 0.0
            && y >= 0.0
            && self.alpha_index.hit_rect.w > 0.0
            && self.alpha_index.hit_rect.contains(x, y);
        main_hit_changed
            || changed_over
            || tb_changed
            || banner_hover_changed
            || was_in_sb != now_in_sb
            || was_in_az != now_in_az
            || now_in_az
            || near_glass_overlay
            || (moved && !self.hover_alphas.is_empty())
            || self.has_settling_hover
            || self.has_settling_toggle
            || self.has_active_glass_motion
    }

    /// Immediately clears pointer position to `(-9999.0, -9999.0)` when the cursor exits the
    /// window (`WM_MOUSELEAVE` / `WM_NCMOUSELEAVE`), waking the render loop so every active hover
    /// control starts its smooth ease-out fade on the very next frame.
    pub fn on_mouse_leave(&mut self) -> bool {
        let was_inside = self.mouse_pos.0 > -9000.0 || self.mouse_pos.1 > -9000.0;
        let has_active_hover = !self.hover_alphas.is_empty()
            || self.has_settling_hover
            || self.has_active_glass_motion
            || self.last_hovered_interactive
            || self.banner_hovered
            || self.show_volume_popover
            || self.volume_popover_anim_t > 0.004;
        self.mouse_pos = (-9999.0, -9999.0);
        self.last_hovered_interactive = false;
        self.last_comments_hover_hit = None;
        self.bili_video_stage.last_hover_hit_idx = None;
        self.bili_video_stage.last_main_hover_hit_idx = None;
        self.banner_hovered = false;
        self.banner_hover_last_at = None;
        if !matches!(self.active_drag, Some(ActiveDrag::VerticalVolume(_))) {
            self.show_volume_popover = false;
            self.volume_popover_leave_sec = 0.0;
            if self.bili_video_stage.active_popover == Some(BiliVideoPopover::Volume)
                && self.bili_video_stage.volume_popover_opened_by_hover
            {
                self.bili_video_stage.active_popover = None;
                self.bili_video_stage.volume_popover_opened_by_hover = false;
            }
        }
        if self.bili_video_stage.open {
            self.bili_video_stage.pointer_in_player = false;
            self.bili_video_stage
                .pointer_left_player_at
                .get_or_insert_with(Instant::now);
        }
        was_inside || has_active_hover
    }

    pub fn on_mouse_down(&mut self, x: f32, y: f32) -> bool {
        if self.language_picker_focused() {
            self.settings_nav.lyrics_font_language_search_focused = false;
        }
        self.mouse_pos = (x, y);
        self.tooltip.silence();
        if !self.settings_window_view {
            self.press_target = Some(self.pointer_target(x, y));
            self.key_focus.on_pointer_down(x, y);
        }
        let now = Instant::now();
        self.last_mouse_move_at = now;
        self.last_user_interaction_at = now;
        self.mouse_down = true;
        self.active_drag = None;
        self.viz_state.dolby_marquee = None;
        self.plugins_ui.active_slider_drag = None;
        self.field_edit.note_click(x, y);
        if self.show_volume_popover {
            let in_vol_pop = self.volume_popover_rect.w > 0.0
                && self.volume_popover_rect.contains(x, y);
            let in_vol_btn = self.volume_popover_anchor.w > 0.0
                && self.volume_popover_anchor.contains(x, y);
            if !in_vol_pop && !in_vol_btn {
                self.show_volume_popover = false;
                self.volume_popover_leave_sec = 0.0;
            }
        }

        self.menu_press = false;
        if self.native_am_login.open {
            self.native_am_login_focus_at(x, y);
            return true;
        }
        if self.metadata_editor.is_some() {
            self.metadata_editor_focus_at(x, y);
            return true;
        }
        if self.is_menu_button_at(x, y) {
            if !self.show_lyrics_overlay {
                // No field is meant, even if one lies beneath an open menu's surroundings.
                self.focus_field_at(f32::MIN, f32::MIN);
                self.search_sel_anchor = None;
            }
            self.on_mouse_up(x, y);
            self.mouse_down = true;
            self.menu_press = true;
            return true;
        }

        if self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.comments_modal.open
        {
            return true;
        }
        if self.show_settings_overlay
            && !self.settings_window_view
            && !self.settings_overlay_has_child_modal()
        {
            return self.settings_overlay_mouse_down(x, y);
        }

        if self.show_lyrics_overlay {
            if self.context_menu.is_some()
                || self.listen_together.modal_open
                || self.update_modal.is_some()
                || self.whats_new_modal.is_some()
            {
                return true;
            }
            if let Some(hz) = self
                .lyrics_view
                .hit_zones
                .iter()
                .rev()
                .find(|hz| hz.rect.contains(x, y))
                .cloned()
            {
                match hz.action {
                    LyricsHitAction::ScrubProgressBar(bar_r) => {
                        self.active_drag = Some(ActiveDrag::LyricsSeek(bar_r));
                        self.last_drag_ipc = Instant::now();
                        self.apply_drag_at(x, false);
                        return true;
                    }
                    LyricsHitAction::ScrubVolumeBar(bar_r) => {
                        self.active_drag = Some(ActiveDrag::LyricsVolume(bar_r));
                        self.apply_drag_at(x, false);
                        return true;
                    }
                    _ => {
                        self.lyrics_view.animator.set_pressed_line(hz.line_idx);
                        return true;
                    }
                }
            }
            self.lyrics_view.animator.set_pressed_line(None);
            return true;
        }

        // Check interactive sliders for immediate mouse-down + drag scrubbing
        if let Some(act) = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(x, y))
            .map(|hr| hr.action.clone())
        {
            match act {
                UiAction::ScrubMiniPlayerSeek(bar_r) => {
                    self.active_drag = Some(ActiveDrag::MiniPlayerSeek(bar_r));
                    self.last_drag_ipc = Instant::now();
                    self.on_bili_video_seek_drag_begin();
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubPopoverVolume(bar_r) => {
                    self.active_drag = Some(ActiveDrag::PopoverVolume(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubVerticalVolume(bar_r) => {
                    self.active_drag = Some(ActiveDrag::VerticalVolume(bar_r));
                    self.apply_drag_at_xy(x, y, false);
                    return true;
                }
                UiAction::ScrubBiliDanmakuOpacity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::BiliDanmakuOpacity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubBiliDanmakuFontScale(bar_r) => {
                    self.active_drag = Some(ActiveDrag::BiliDanmakuFontScale(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubPageScrollbar { track, thumb } => {
                    let grab_offset_y = compute_scrollbar_grab_offset(thumb, y);
                    self.active_drag = Some(ActiveDrag::PageScrollbar {
                        track,
                        thumb_h: thumb.h,
                        grab_offset_y,
                    });
                    self.apply_drag_at_xy(x, y, false);
                    return true;
                }
                UiAction::ScrubAlphaIndex(strip_r) => {
                    self.active_drag = Some(ActiveDrag::AlphaIndexScrub(strip_r));
                    self.apply_drag_at_xy(x, y, false);
                    return true;
                }
                UiAction::CompactTabPress { track, tab_idx } => {
                    self.active_drag = Some(ActiveDrag::CompactTabBar {
                        track,
                        press_x: x,
                        press_at: Instant::now(),
                        initial_tab_idx: tab_idx,
                        dragged: false,
                    });
                    self.compact_tab_drag_x = Some(x);
                    self.compact_tab_drag_active = false;
                    return true;
                }
                UiAction::JumpQueueIndex(idx) if self.begin_queue_row_drag(idx, y) => {
                    return true;
                }
                UiAction::ScrubWindowCornerRadius(bar_r) => {
                    self.active_drag = Some(ActiveDrag::WindowCornerRadius(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubAnimationSpeed(bar_r) => {
                    self.active_drag = Some(ActiveDrag::AnimationSpeed(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLiquidGlassRefraction(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LiquidGlassRefraction(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLiquidGlassDispersion(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LiquidGlassDispersion(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLiquidGlassOpacity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LiquidGlassOpacity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLiquidGlassBlur(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LiquidGlassBlur(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::DragAppleParkPreview(_) => {
                    self.active_drag = Some(ActiveDrag::AppleParkPreviewScroll {
                        start_y: y,
                        start_scroll: self.apple_park_preview_scroll_y,
                    });
                    return true;
                }
                UiAction::ScrubFrostedGlassOpacity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::FrostedGlassOpacity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubFrostedGlassResolution(bar_r) => {
                    self.active_drag = Some(ActiveDrag::FrostedGlassResolution(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgRed(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgRed(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgGreen(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgGreen(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgBlue(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgBlue(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgDim(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgDim(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgBlur(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgBlur(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgScale(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgScale(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgOffsetX(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgOffsetX(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgOffsetY(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgOffsetY(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubSidebarTransparency(bar_r) => {
                    self.active_drag = Some(ActiveDrag::SidebarTransparency(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubCustomBgGradientAngle(bar_r) => {
                    self.active_drag = Some(ActiveDrag::CustomBgGradientAngle(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubThemeColorChannel(target, ch, bar_r) => {
                    self.active_drag = Some(ActiveDrag::ThemeColorChannel(target, ch, bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLiquidGlassTintAlpha(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LiquidGlassTintAlpha(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubDesktopLyricsOpacity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::DesktopLyricsOpacity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubDesktopLyricsGlowIntensity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::DesktopLyricsGlowIntensity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBlossomGlowBoost(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBlossomGlowBoost(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBackdropSensitivity(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBackdropSensitivity(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBackdropSpeed(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBackdropSpeed(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBackdropSaturation(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBackdropSaturation(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBackdropManualScrim(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBackdropManualScrim(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsBackdropManualBlur(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsBackdropManualBlur(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubVizCustomFps(bar_r) => {
                    self.active_drag = Some(ActiveDrag::VizCustomFps(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsCustomFps(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsCustomFps(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::ScrubLyricsFontScale(bar_r) => {
                    self.active_drag = Some(ActiveDrag::LyricsFontScale(bar_r));
                    self.apply_drag_at(x, false);
                    return true;
                }
                UiAction::PluginScrubSlider {
                    id,
                    key,
                    bar,
                    min,
                    max,
                    step,
                } => {
                    self.plugins_ui.active_slider_drag = Some(page_plugins::PluginSliderDrag {
                        plugin_id: id,
                        key,
                        bar,
                        min,
                        max,
                        step,
                    });
                    self.active_drag = Some(ActiveDrag::PluginSlider);
                    self.apply_drag_at(x, false);
                    return true;
                }
                _ => {}
            }
        }

        // Dolby head-tracking simulation: drag inside the live head stage to
        // yaw/pitch the listener pose consumed by the binaural renderer.
        if self.route == PageRoute::Visualizer
            && !self.has_blocking_modal()
            && !self.local_playlist_dialog.is_some()
            && !self.bili_video_stage.open
            && !self.narrow_sidebar_overlay_open
            && !self.show_queue_popover
            && !self.show_more_popover
            && !self.show_output_device_popover
            && !self.show_sidebar_footer_popover
            && !self.show_lyrics_overlay
            && !self.show_settings_overlay
            && self.context_menu.is_none()
            && !self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .is_some_and(|hr| !matches!(hr.action, UiAction::SwallowClick))
        {
            if let Some(toggle) = self.viz_state.dolby_view_toggle_hit {
                if toggle.contains(x, y) {
                    crate::dolby_binaural::toggle_dolby_3d_view();
                    self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                    self.last_drag_ipc = Instant::now();
                    let _ = self.focus_field_at(x, y);
                    return true;
                }
            }
            if let Some(reset_ori) = self.viz_state.dolby_reset_orientation_hit {
                if reset_ori.contains(x, y) {
                    crate::dolby_binaural::reset_dolby_head_orientation();
                    self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                    self.last_drag_ipc = Instant::now();
                    let _ = self.focus_field_at(x, y);
                    return true;
                }
            }
            if let Some(reset_mix) = self.viz_state.dolby_reset_mix_hit {
                if reset_mix.contains(x, y) {
                    crate::dolby_binaural::reset_dolby_channel_mix();
                    self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                    self.last_drag_ipc = Instant::now();
                    let _ = self.focus_field_at(x, y);
                    return true;
                }
            }
            if let Some((preset, _)) = self
                .viz_state
                .dolby_preset_hits
                .iter()
                .copied()
                .find(|(_, rect)| rect.contains(x, y))
            {
                crate::dolby_binaural::apply_dolby_mix_preset(preset);
                self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                self.last_drag_ipc = Instant::now();
                let _ = self.focus_field_at(x, y);
                return true;
            }
            let row_hit = self
                .viz_state
                .dolby_row_hits
                .iter()
                .copied()
                .find(|hit| hit.row.contains(x, y));
            if let Some(hit) = row_hit {
                let (ctrl, shift) = selection_modifiers();
                if hit.slider.contains(x, y) {
                    self.active_drag = Some(ActiveDrag::DolbyGainSlider {
                        id: hit.id,
                        slider: hit.slider,
                    });
                    self.apply_drag_at_xy(x, y, false);
                } else if hit.checkbox.contains(x, y) {
                    crate::dolby_binaural::toggle_dolby_channel_enabled(hit.id);
                    self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                } else {
                    crate::dolby_binaural::toggle_dolby_solo_object(hit.id, ctrl || shift);
                    self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                }
                self.last_drag_ipc = Instant::now();
                let _ = self.focus_field_at(x, y);
                return true;
            }
            let object_hit = self
                .viz_state
                .dolby_object_hits
                .iter()
                .filter_map(|hit| {
                    let dx = x - hit.x;
                    let dy = y - hit.y;
                    let dist2 = dx * dx + dy * dy;
                    (dist2 <= hit.radius * hit.radius).then_some((dist2, *hit))
                })
                .min_by(|left, right| left.0.total_cmp(&right.0))
                .map(|(_, hit)| hit);
            if let Some(hit) = object_hit {
                let (ctrl, shift) = selection_modifiers();
                crate::dolby_binaural::toggle_dolby_solo_object(hit.id, ctrl || shift);
                // Consume the release so a panel-level click zone (for example the
                // AudioInspector color toggle) does not also fire.
                self.active_drag = Some(ActiveDrag::DolbyObjectClick);
                self.last_drag_ipc = Instant::now();
                let _ = self.focus_field_at(x, y);
                return true;
            }
            if let Some(stage) = self.viz_state.dolby_stage_hit {
                if stage.contains(x, y) {
                    if stage.on_head_or_knob(x, y) {
                        self.active_drag = Some(ActiveDrag::DolbyHead {
                            last_x: x,
                            last_y: y,
                        });
                    } else {
                        self.viz_state.dolby_marquee = Some(RectF::new(x, y, 0.0, 0.0));
                        self.active_drag = Some(ActiveDrag::DolbyMarquee {
                            start_x: x,
                            start_y: y,
                        });
                    }
                    self.last_drag_ipc = Instant::now();
                    let _ = self.focus_field_at(x, y);
                    return true;
                }
            }
        }

        // Portrait Bilibili video vertical swipe gesture (TikTok/Douyin style):
        // starts when pressing directly on the portrait video surface outside buttons/controls.
        if self.bili_video_stage.open
            && !self.is_window_fullscreen
            && self.bili_video_stage.active_aspect_class
                == page_bili_video::BiliVideoAspectClass::Portrait
            && self.bili_video_stage.active_popover.is_none()
            && self.bili_video_stage.confirm.is_none()
            && self.bili_video_stage.player_rect.w > 10.0
            && self.bili_video_stage.player_rect.contains(x, y)
        {
            let top_hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| &hr.action);
            let on_embedded_bar = y >= self.bili_video_stage.player_rect.bottom() - 48.0;
            if !on_embedded_bar && matches!(top_hit, None | Some(UiAction::SwallowClick)) {
                self.active_drag = Some(ActiveDrag::BiliPortraitSwipe {
                    start_y: y,
                    cur_y: y,
                    dragged: false,
                });
                return true;
            }
        }

        if self.local_playlist_dialog.is_some()
            && self.field_edit.begin_select(TextFieldId::PlaylistName, x, y)
        {
            self.active_drag = Some(ActiveDrag::FieldTextSelect);
            return true;
        }
        if self.center_prompt_open()
            || self.show_output_device_popover
            || self.show_sidebar_footer_popover
            || self.local_folder_modal.is_some()
        {
            return true;
        }

        if self.bili_carousel_takes_press(x, y) {
            self.active_drag = Some(ActiveDrag::BiliCarousel {
                start_x: x,
                cur_x: x,
                dragged: false,
            });
        }

        let focus_changed = self.focus_field_at(x, y);
        let in_search = self.search_focused;
        let in_search_clear = in_search
            && !self.search_query.is_empty()
            && x >= self.search_box_rect.right() - sidebar::SEARCH_CLEAR_W;

        if in_search && !in_search_clear {
            let now = Instant::now();
            let is_dbl = self
                .search_last_click_at
                .is_some_and(|t| now.duration_since(t) <= std::time::Duration::from_millis(400));
            if is_dbl && !self.search_query.is_empty() {
                self.search_select_all();
                self.search_last_click_at = None;
            } else {
                let idx = self.search_hit_test_x(x);
                self.search_cursor = idx;
                self.search_sel_anchor = Some(idx);
                self.active_drag = Some(ActiveDrag::SearchTextSelect);
                self.search_last_click_at = Some(now);
            }
            return true;
        } else if !in_search {
            self.search_sel_anchor = None;
        }
        if let Some(id) = self.focused_text_field() {
            if self.field_edit.begin_select(id, x, y) {
                self.active_drag = Some(ActiveDrag::FieldTextSelect);
                return true;
            }
        }
        focus_changed
    }

    /// Gives the keyboard to the text field at this point and takes it from every other one.
    fn focus_field_at(&mut self, x: f32, y: f32) -> bool {
        let was_search = self.search_focused;
        let was_tok = self.token_box_focused;
        let was_nas = self.nas_editor.focused_field;
        let was_local_filter = self.local_filter_focused;
        let was_cs_url = self.custom_source_ui.url_focused;
        let was_cs_q = self.custom_source_ui.custom_quality_focused;
        let was_cs_dl_q = self.custom_source_ui.dl_custom_quality_focused;
        let was_dm = self.bili_video_stage.danmaku_focused;
        let was_dm_block = self.bili_video_stage.dm_block_focused;
        let in_search = !self.bili_video_stage.open && self.search_box_rect.contains(x, y);
        self.search_focused = in_search;
        self.token_box_focused =
            self.route == PageRoute::Settings && self.token_box_rect.contains(x, y);
        self.local_filter_focused =
            self.route == PageRoute::LocalMusic && self.local_filter_rect.contains(x, y);
        self.custom_source_ui.url_focused = self.custom_source_url_box_shown()
            && self.custom_source_ui.url_box_rect.w > 10.0
            && self.custom_source_ui.url_box_rect.contains(x, y);
        self.custom_source_ui.custom_quality_focused = self.custom_source_url_box_shown()
            && self.custom_source_ui.custom_quality_box_rect.w > 10.0
            && self.custom_source_ui.custom_quality_box_rect.contains(x, y);
        self.custom_source_ui.dl_custom_quality_focused =
            self.custom_source_ui.dl_custom_quality_box_rect.w > 10.0
                && self.custom_source_ui.dl_custom_quality_box_rect.contains(x, y);
        let plugin_focus_changed = self.update_plugin_focus_on_click(x, y);
        self.bili_video_stage.danmaku_focused = self.bili_video_stage.open
            && !self.is_window_fullscreen
            && self.bili_video_stage.danmaku_input_rect.w > 10.0
            && self.bili_video_stage.danmaku_input_rect.contains(x, y);
        self.bili_video_stage.dm_block_focused = self.bili_video_stage.open
            && self.bili_video_stage.active_popover == Some(BiliVideoPopover::DanmakuSettings)
            && self.bili_video_stage.dm_settings_tab == 1
            && self.bili_video_stage.dm_block_input_rect.w > 10.0
            && self.bili_video_stage.dm_block_input_rect.contains(x, y);
        if self.route == PageRoute::Settings && self.nas_editor.open {
            self.nas_editor.focused_field = self
                .nas_editor
                .field_rects
                .iter()
                .position(|fr| fr.contains(x, y))
                .map(|i| i as u8);
        } else {
            self.nas_editor.focused_field = None;
        }
        was_search != self.search_focused
            || was_tok != self.token_box_focused
            || was_nas != self.nas_editor.focused_field
            || was_local_filter != self.local_filter_focused
            || was_cs_url != self.custom_source_ui.url_focused
            || was_cs_q != self.custom_source_ui.custom_quality_focused
            || was_cs_dl_q != self.custom_source_ui.dl_custom_quality_focused
            || plugin_focus_changed
            || was_dm != self.bili_video_stage.danmaku_focused
            || was_dm_block != self.bili_video_stage.dm_block_focused
    }

    pub fn on_mouse_up(&mut self, x: f32, y: f32) -> bool {
        self.mouse_pos = (x, y);
        self.note_user_interaction();
        self.mouse_down = false;
        let pressed = self.press_target.take();
        if std::mem::take(&mut self.menu_press) {
            return true;
        }

        if let Some(drag) = self.active_drag {
            self.apply_drag_at_xy(x, y, true);
            if matches!(
                drag,
                ActiveDrag::LyricsVolume(_)
                    | ActiveDrag::PopoverVolume(_)
                    | ActiveDrag::VerticalVolume(_)
            ) {
                mark_volume_drag_guard(self.wake_hwnd);
            }
            self.active_drag = None;
            self.plugins_ui.active_slider_drag = None;
            return true;
        }

        // Dragging away before letting go takes a click back.
        if pressed.is_some_and(|p| p != self.pointer_target(x, y)) {
            self.lyrics_view.animator.set_pressed_line(None);
            return true;
        }

        if self.native_am_login.open {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::NativeAmLoginSubmit
                        | UiAction::NativeAmLoginCancel
                        | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }

        if self.metadata_editor.is_some() {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::CloseMetadataEditor
                        | UiAction::MetadataEditorPickCover
                        | UiAction::MetadataEditorToggleRematch
                        | UiAction::MetadataEditorSave
                        | UiAction::FocusMetadataField(_)
                        | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }
        if self.center_prompt_open() {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::ClosePromptCancel
                        | UiAction::ConfirmPromptAccept
                        | UiAction::ClosePromptToggleRemember
                        | UiAction::ClosePromptChoose(_)
                        | UiAction::LocalPlaylist(_)
                        | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }

        if self.local_folder_modal.is_some() {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::ToggleLocalFolderModalEntry(_)
                        | UiAction::AddFolderInLocalFolderModal
                        | UiAction::ConfirmLocalFolderPickerModal
                        | UiAction::CloseLocalFolderPickerModal
                        | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }

        if self.artist_picker_modal.is_some() {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::GoToArtistExact(_)
                        | UiAction::CloseArtistPicker
                        | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }

        if self.comments_modal.open {
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| hr.action.clone());
            if let Some(act) = hit {
                if matches!(
                    act,
                    UiAction::Comments(_) | UiAction::OpenCommentLink(_) | UiAction::SwallowClick
                ) {
                    self.execute_action(act);
                }
            }
            return true;
        }
        if self.show_settings_overlay
            && !self.settings_window_view
            && !self.settings_overlay_has_child_modal()
        {
            return self.settings_overlay_mouse_up(x, y);
        }

        if self.bili_video_stage.open {
            self.last_mouse_move_at = Instant::now();
            let hit = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| hr.rect.contains(x, y))
                .map(|hr| (hr.rect, hr.action.clone()));
            if self.bili_video_stage.active_popover.is_some() {
                let in_pop = self.bili_video_stage.popover_rect.w > 0.0
                    && self.bili_video_stage.popover_rect.contains(x, y);
                if let Some((hit_rect, act)) = hit {
                    let is_pop_action = matches!(
                        act,
                        UiAction::ToggleBiliVideoPopover(_)
                            | UiAction::CloseBiliVideoPopover
                            | UiAction::SetBiliVideoMaxHeight(_)
                            | UiAction::SetBiliVideoCodecPref(_)
                            | UiAction::ToggleBiliVideoHwAccel
                            | UiAction::ScrubBiliDanmakuOpacity(_)
                            | UiAction::ScrubBiliDanmakuFontScale(_)
                            | UiAction::SetBiliDanmakuOpacity(_)
                            | UiAction::SetBiliDanmakuFontScale(_)
                            | UiAction::SetBiliDanmakuArea(_)
                            | UiAction::SetBiliDanmakuSpeed(_)
                            | UiAction::SetBiliDanmakuMaxVisible(_)
                            | UiAction::ToggleBiliDanmakuFilter(_)
                            | UiAction::ResetBiliDanmakuSettings
                            | UiAction::ToggleBiliSponsorBlock
                            | UiAction::ToggleBiliSponsorBlockAutoSkip
                            | UiAction::ToggleBiliSponsorBlockCategory(_)
                            | UiAction::ToggleBiliDanmakuBlocklist
                            | UiAction::AddBiliDanmakuBlockRule
                            | UiAction::RemoveBiliDanmakuBlockRule(_)
                            | UiAction::SyncBiliDanmakuCloudFilters
                            | UiAction::FocusBiliDanmakuBlockInput
                            | UiAction::SetBiliDanmakuSettingsTab(_)
                            | UiAction::SetBiliVideoAspectMode(_)
                            | UiAction::ToggleBiliPortraitScrollMode
                            | UiAction::ToggleBiliVideoStats
                            | UiAction::ToggleBiliLoopSingle
                            | UiAction::ScrubVerticalVolume(_)
                            | UiAction::ToggleBiliMute
                            | UiAction::SetVolumeRatio(_)
                    );
                    if is_pop_action {
                        self.last_clicked_hit_rect = Some(hit_rect);
                        self.execute_action(act);
                    } else if !in_pop {
                        self.bili_video_stage.active_popover = None;
                        self.bili_video_stage.volume_popover_opened_by_hover = false;
                        self.bili_video_stage.dm_block_focused = false;
                    }
                } else if !in_pop {
                    self.bili_video_stage.active_popover = None;
                    self.bili_video_stage.volume_popover_opened_by_hover = false;
                    self.bili_video_stage.dm_block_focused = false;
                }
                return true;
            }
            if let Some((hit_rect, act)) = hit {
                self.last_clicked_hit_rect = Some(hit_rect);
                self.execute_action(act);
            }
            return true;
        }

        if self.show_lyrics_overlay {
            if self.context_menu.is_some()
                || self.listen_together.modal_open
                || self.update_modal.is_some()
                || self.whats_new_modal.is_some()
            {
                let hit = self
                    .hit_regions
                    .iter()
                    .rev()
                    .find(|hr| hr.rect.contains(x, y))
                    .map(|hr| hr.action.clone());
                if let Some(act) = hit {
                    self.execute_action(act);
                } else if self.update_modal.is_none() && self.whats_new_modal.is_none() {
                    self.context_menu = None;
                    self.listen_together.modal_open = false;
                }
                return true;
            }
            if let Some(act) = self
                .hit_regions
                .iter()
                .rev()
                .find(|hr| {
                    matches!(hr.action, UiAction::ToggleBiliVideoStage) && hr.rect.contains(x, y)
                })
                .map(|hr| hr.action.clone())
            {
                self.execute_action(act);
                return true;
            }
            self.lyrics_view.animator.set_pressed_line(None);
            if let Some(act) = self.lyrics_view.hit_test_click(x, y) {
                self.handle_lyrics_action(act);
                return true;
            }
            if matches!(
                self.effective_lyrics_view_engine(),
                crate::plugins::lyrics_canvas::LyricsViewEngine::Canvas { .. }
            ) {
                if let Some(cact) = self.lyrics_canvas_host.handle_pointer_event(
                    crate::plugins::lyrics_canvas::CanvasPointerEvent::Click { x, y },
                ) {
                    match cact {
                        crate::plugins::lyrics_canvas::CanvasAction::SeekSec(sec) => {
                            self.handle_lyrics_action(LyricsHitAction::SeekToSec(sec));
                        }
                        crate::plugins::lyrics_canvas::CanvasAction::TogglePlay => {
                            self.handle_lyrics_action(LyricsHitAction::TogglePlayPause);
                        }
                        crate::plugins::lyrics_canvas::CanvasAction::Next => {
                            self.handle_lyrics_action(LyricsHitAction::NextTrack);
                        }
                        crate::plugins::lyrics_canvas::CanvasAction::Prev => {
                            self.handle_lyrics_action(LyricsHitAction::PrevTrack);
                        }
                        crate::plugins::lyrics_canvas::CanvasAction::Custom(_) => {}
                    }
                    return true;
                }
            }
            return false;
        }

        // Check global & Layer 2+ chrome hit regions FIRST (reverse order so floating popovers,
        // Top Bar, Docked/Narrow Sidebar, MiniPlayer, and Exit Fullscreen always win over Layer 1
        // full-canvas visualizer hit zones like AudioLink's click-to-cycle backdrop!).
        let hit = self
            .hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(x, y))
            .map(|hr| (hr.rect, hr.action.clone()));

        if let Some((hit_rect, act)) = hit {
            self.last_clicked_hit_rect = Some(hit_rect);
            self.execute_action(act);
            self.last_clicked_hit_rect = None;
            return true;
        }

        // Check Layer 1 Visualizer-specific hit zones only when no chrome/overlay claimed the click
        if self.route == PageRoute::Visualizer
            && !self.narrow_sidebar_overlay_open
            && !self.show_queue_popover
            && !self.show_more_popover
            && !self.show_output_device_popover
            && !self.show_sidebar_footer_popover
            && !self.center_prompt_open()
            && self.artist_picker_modal.is_none()
            && self.context_menu.is_none()
            && self.transfer_modal.is_none()
            && !self.listen_together.modal_open
            && self.update_modal.is_none()
            && self.whats_new_modal.is_none()
        {
            let vhit = self
                .viz_state
                .hit_zones
                .iter()
                .rev()
                .find(|z| z.rect.contains(x, y))
                .map(|z| z.action.clone());
            if let Some(vact) = vhit {
                self.handle_viz_action(vact);
                return true;
            }
        }

        if self.show_queue_popover
            || self.show_more_popover
            || self.show_output_device_popover
            || self.show_sidebar_footer_popover
            || self.context_menu.is_some()
            || self.local_more_menu_open
            || self.local_batch.playlist_menu_open
        {
            self.show_queue_popover = false;
            self.close_menus();
            return true;
        }

        false
    }

    /// Whether a click at this point does nothing but open or close a menu. As on the Mac, a menu
    /// does not wait until the button is let go.
    fn is_menu_button_at(&self, x: f32, y: f32) -> bool {
        if self.settings_window_view
            || self.show_settings_overlay
            || self.bili_video_stage.open
            || self.has_blocking_modal()
        {
            return false;
        }
        if self.show_lyrics_overlay && self.context_menu.is_none() {
            let video_button = self.hit_regions.iter().any(|h| {
                matches!(h.action, UiAction::ToggleBiliVideoStage) && h.rect.contains(x, y)
            });
            let top = self.lyrics_view.hit_zones.iter().rev().find(|z| z.rect.contains(x, y));
            return !video_button
                && top.is_some_and(|z| {
                    matches!(
                        z.action,
                        LyricsHitAction::OpenMoreMenu(_) | LyricsHitAction::OpenTranslationMenu(_)
                    )
                });
        }
        let top = self.hit_regions.iter().rev().find(|h| h.rect.contains(x, y));
        top.is_some_and(|h| {
            matches!(
                h.action,
                UiAction::ToggleMorePopover
                    | UiAction::ToggleOutputDevicePopover
                    | UiAction::OpenTrackContextMenu { .. }
                    | UiAction::OpenLocalVisibleTrackContextMenu { .. }
                    | UiAction::OpenDetailContextMenu { .. }
                    | UiAction::OpenPlaylistCardContextMenu { .. }
                    | UiAction::CloseContextMenu
                    | UiAction::ToggleLocalMoreMenu
                    | UiAction::CloseLocalMoreMenu
                    | UiAction::LocalBatchTogglePlaylistMenu
                    | UiAction::LocalBatchClosePlaylistMenu
            )
        })
    }

    /// Identifies what a click at this point would act on; 0 for nothing.
    fn pointer_target(&self, x: f32, y: f32) -> u64 {
        // The settings surface compares its own presses.
        if self.show_settings_overlay && !self.settings_overlay_has_child_modal() {
            return 0;
        }
        let on_lyrics =
            self.show_lyrics_overlay && !self.has_blocking_modal() && self.context_menu.is_none();
        let hit = self.hit_regions.iter().rev().find(|h| {
            h.rect.contains(x, y)
                && (!on_lyrics || matches!(h.action, UiAction::ToggleBiliVideoStage))
        });
        if let Some(h) = hit {
            return key_focus::action_key(&h.action);
        }
        if on_lyrics {
            // Lines move under a resting pointer while a song plays, so any line will do.
            return self
                .lyrics_view
                .hit_zones
                .iter()
                .rev()
                .find(|z| z.rect.contains(x, y))
                .map_or(0, |z| match z.line_idx {
                    Some(_) => 1,
                    None => key_focus::debug_key(&z.action),
                });
        }
        if self.route != PageRoute::Visualizer {
            return 0;
        }
        self.viz_state
            .hit_zones
            .iter()
            .rev()
            .find(|z| z.rect.contains(x, y))
            .map_or(0, |z| key_focus::debug_key(&z.action))
    }

    /// Forgets a press or drag whose button-up will never arrive. Returns whether one was active.
    pub fn cancel_pointer_drag(&mut self) -> bool {
        let was_active = self.mouse_down || self.active_drag.is_some();
        // Keep what a slider had already changed, as the release would have done.
        if self.active_drag.is_some() && self.wake_hwnd != 0 {
            self.save_settings();
        }
        self.mouse_down = false;
        self.press_target = None;
        self.menu_press = false;
        self.active_drag = None;
        self.plugins_ui.active_slider_drag = None;
        self.compact_tab_drag_x = None;
        self.compact_tab_drag_active = false;
        self.lyrics_view.animator.set_pressed_line(None);
        if let Some(mut surface) = self.settings_overlay_surface.take() {
            surface.cancel_drag(self);
            self.settings_overlay_surface = Some(surface);
        }
        was_active
    }

    pub(in crate::app_ui) fn current_playhead_sec(&self) -> f64 {
        if self.smtc.status == "Playing" {
            let rate = if self.effective_playing_backend().uses_native_stream_player() {
                native_player::get_playback_rate()
            } else {
                1.0
            };
            self.playhead_anchor_sec + self.playhead_anchor_inst.elapsed().as_secs_f64() * rate
        } else {
            self.playhead_anchor_sec
        }
    }

    /// Bilibili Web player keyboard shortcuts active while the Bilibili video stage is open:
    /// `F` fullscreen, `M` mute, `Space` play/pause, `D` danmaku, `←` seek -5s,
    /// `→` short press seek +5s / long press (>=280ms) 2.0x speed boost,
    /// `↑`/`↓` volume ±5%, `[`/`]` prev/next episode, `Q`/`W`/`E` like/coin/favorite.
    pub fn on_bili_video_key_down(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        is_repeat: bool,
    ) -> bool {
        const SPACE: u16 = 0x20;
        const LEFT: u16 = 0x25;
        const UP: u16 = 0x26;
        const RIGHT: u16 = 0x27;
        const DOWN: u16 = 0x28;
        const OEM_LBRACKET: u16 = 0xDB;
        const OEM_RBRACKET: u16 = 0xDD;
        const F: u16 = b'F' as u16;
        const M: u16 = b'M' as u16;
        const D: u16 = b'D' as u16;
        const Q: u16 = b'Q' as u16;
        const W: u16 = b'W' as u16;
        const E: u16 = b'E' as u16;

        if !self.bili_video_stage.open
            || ctrl
            || alt
            || shift
            || self.text_input_active()
            || self.recording_global_hotkey.is_some()
            || self.has_blocking_modal()
            || self.bili_video_stage.confirm.is_some()
            // While the ring shows, these belong to it.
            || (self.key_focus.visible && matches!(vk, SPACE | LEFT | UP | RIGHT | DOWN))
        {
            return false;
        }
        match vk {
            F => {
                if !is_repeat {
                    let was_fs = self.is_window_fullscreen;
                    self.execute_action(UiAction::ToggleFullscreen);
                    self.show_bili_shortcut_osd(if was_fs { "退出全屏" } else { "全屏" });
                }
                true
            }
            M => {
                if !is_repeat {
                    self.execute_action(UiAction::ToggleBiliMute);
                    let muted = self
                        .smtc
                        .volume
                        .unwrap_or(self.settings.playback_volume)
                        <= 0.005;
                    self.show_bili_shortcut_osd(if muted { "已静音" } else { "取消静音" });
                }
                true
            }
            SPACE => {
                if !is_repeat {
                    let was_playing = self.smtc.status == "Playing";
                    self.execute_action(UiAction::TogglePlayPause);
                    self.show_bili_shortcut_osd(if was_playing { "暂停" } else { "播放" });
                }
                true
            }
            D => {
                if !is_repeat {
                    self.execute_action(UiAction::ToggleBiliDanmaku);
                    self.show_bili_shortcut_osd(if self.bili_video_stage.danmaku_enabled {
                        "弹幕已开启"
                    } else {
                        "弹幕已关闭"
                    });
                }
                true
            }
            LEFT => {
                let dur = self.smtc.duration_sec;
                if dur > 0.5 {
                    let target = (self.current_playhead_sec() - 5.0).clamp(0.0, (dur - 0.05).max(0.0));
                    self.on_bili_video_seek_commit(target, None);
                    self.show_bili_shortcut_osd("快退 5 秒");
                }
                true
            }
            RIGHT => {
                if !is_repeat && self.bili_video_stage.right_key_down_at.is_none() {
                    self.bili_video_stage.right_key_down_at = Some(Instant::now());
                    self.bili_video_stage.right_key_long_press_active = false;
                } else {
                    self.step_bili_video_hold_shortcuts();
                }
                true
            }
            UP | DOWN => {
                let step = if vk == UP { 0.05 } else { -0.05 };
                let cur = self
                    .smtc
                    .volume
                    .unwrap_or(self.settings.playback_volume)
                    .clamp(0.0, 1.0);
                let next = (cur + step).clamp(0.0, 1.0);
                self.execute_action(UiAction::SetVolumeRatio(next));
                self.show_bili_shortcut_osd(format!("音量 {:.0}%", next * 100.0));
                true
            }
            OEM_LBRACKET => {
                if !is_repeat {
                    self.execute_action(UiAction::PrevTrack);
                    self.show_bili_shortcut_osd("上一集");
                }
                true
            }
            OEM_RBRACKET => {
                if !is_repeat {
                    self.execute_action(UiAction::NextTrack);
                    self.show_bili_shortcut_osd("下一集");
                }
                true
            }
            Q => {
                if !is_repeat {
                    self.execute_action(UiAction::ToggleBiliVideoLike);
                }
                true
            }
            W => {
                if !is_repeat {
                    self.execute_action(UiAction::CoinBiliVideo);
                }
                true
            }
            E => {
                if !is_repeat {
                    self.execute_action(UiAction::ToggleBiliVideoFavorite);
                }
                true
            }
            _ => false,
        }
    }

    /// Handles key release events (`WM_KEYUP` / `WM_SYSKEYUP`), finalizing Bilibili short-press
    /// Right Arrow seek (+5s) or releasing long-press 2.0x speed boost back to 1.0x.
    pub fn on_key_up(&mut self, vk: u16) -> bool {
        const RIGHT: u16 = 0x27;
        if vk == RIGHT && self.bili_video_stage.right_key_down_at.is_some() {
            let was_boost = self.bili_video_stage.right_key_long_press_active;
            self.release_bili_speed_boost();
            if !was_boost && self.bili_video_stage.open {
                let dur = self.smtc.duration_sec;
                if dur > 0.5 {
                    let target =
                        (self.current_playhead_sec() + 5.0).clamp(0.0, (dur - 0.05).max(0.0));
                    self.on_bili_video_seek_commit(target, None);
                    self.show_bili_shortcut_osd("快进 5 秒");
                }
            }
            return true;
        }
        false
    }

    /// Cleans up held shortcut state (such as Right-Arrow 2.0x speed hold) when the window loses focus.
    pub fn on_window_focus_lost(&mut self) {
        self.release_bili_speed_boost();
        self.close_menus();
    }

    /// Closes every open menu, as happens once one of its commands is chosen or another window
    /// takes over. The queue is no menu and stays.
    pub(in crate::app_ui) fn close_menus(&mut self) {
        self.show_more_popover = false;
        self.more_popover_artist_submenu_open = false;
        self.more_popover_goto_artists_expanded = false;
        self.show_output_device_popover = false;
        self.show_sidebar_footer_popover = false;
        self.context_menu = None;
        self.local_more_menu_open = false;
        self.local_batch.playlist_menu_open = false;
    }

    /// Playback shortcuts of Apple Music for Windows. Returns whether the key was used.
    pub fn on_playback_shortcut(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        is_repeat: bool,
    ) -> bool {
        const LEFT: u16 = 0x25;
        const UP: u16 = 0x26;
        const RIGHT: u16 = 0x27;
        const DOWN: u16 = 0x28;
        const L: u16 = b'L' as u16;
        if !ctrl
            || shift
            || !matches!((vk, alt), (LEFT | RIGHT | DOWN, _) | (UP | L, false))
            || self.text_input_active()
            || self.recording_global_hotkey.is_some()
            || self.has_blocking_modal()
        {
            return false;
        }
        let mods = HOTKEY_MOD_CONTROL | if alt { HOTKEY_MOD_ALT } else { 0 };
        let binding = GlobalHotkeyBinding::new(mods, vk);
        if self.settings.global_hotkeys_enabled
            && GlobalHotkeySlot::ALL
                .iter()
                .any(|&slot| self.settings.global_hotkey_for(slot) == binding)
        {
            return false;
        }
        match vk {
            LEFT | RIGHT if alt => {
                let duration = self.smtc.duration_sec;
                if duration > 0.5 {
                    let step = if vk == RIGHT { 10.0 } else { -10.0 };
                    let target = (self.current_playhead_sec() + step).clamp(0.0, duration - 0.05);
                    self.execute_action(UiAction::SeekRatio(target / duration));
                }
            }
            LEFT | RIGHT if is_repeat => {}
            RIGHT => self.execute_action(UiAction::NextTrack),
            LEFT => self.execute_action(UiAction::PrevTrack),
            DOWN if alt => {
                if !is_repeat {
                    self.execute_action(UiAction::ToggleBiliMute);
                }
            }
            UP | DOWN => {
                let step = if vk == UP { 0.05 } else { -0.05 };
                let volume = self.settings.playback_volume + step;
                self.execute_action(UiAction::SetVolumeRatio(volume));
            }
            _ => {
                if self.minimal_mode || self.smtc.title.trim().is_empty() {
                    return false;
                }
                if !is_repeat {
                    self.close_settings_overlay();
                    if self.show_lyrics_overlay {
                        self.execute_action(UiAction::ToggleLyricsOverlay);
                    }
                    self.execute_action(UiAction::GoToAlbumByName {
                        album_name: self.smtc.album.clone(),
                        artist_name: self.smtc.artist.clone(),
                    });
                }
            }
        }
        true
    }

    /// Shortcuts that lead around the app, as in Apple Music. Returns whether the key was used.
    pub fn on_app_shortcut(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        is_repeat: bool,
    ) -> bool {
        const F: u16 = b'F' as u16;
        const R: u16 = b'R' as u16;
        const U: u16 = b'U' as u16;
        const DIGIT_1: u16 = b'1' as u16;
        const DIGIT_9: u16 = b'9' as u16;
        const RIGHT: u16 = 0x27;
        const BROWSER_BACK: u16 = 0xA6;
        const BROWSER_FORWARD: u16 = 0xA7;
        const BROWSER_REFRESH: u16 = 0xA8;
        const OEM_LBRACKET: u16 = 0xDB;
        const OEM_RBRACKET: u16 = 0xDD;
        if self.recording_global_hotkey.is_some() {
            return false;
        }
        match (vk, ctrl, alt, shift) {
            (BROWSER_BACK, ..) | (OEM_LBRACKET, true, false, false) => {
                self.trigger_back_navigation();
            }
            (BROWSER_FORWARD, ..)
            | (OEM_RBRACKET, true, false, false)
            | (RIGHT, false, true, false) => {
                self.trigger_forward_navigation();
            }
            (BROWSER_REFRESH, ..) | (R, true, false, false) => {
                if !is_repeat && !self.has_blocking_modal() {
                    self.execute_action(UiAction::RefreshCurrentView);
                }
            }
            (F, true, false, true) => {
                if !is_repeat && !self.has_blocking_modal() {
                    self.toggle_full_screen_player();
                }
            }
            (U, true, true, false) => {
                if is_repeat || self.has_blocking_modal() || self.bili_video_stage.open {
                    return true;
                }
                if self.show_lyrics_overlay {
                    self.handle_lyrics_action(LyricsHitAction::ToggleLyricsQueue);
                } else if !self.minimal_mode && !self.show_settings_overlay {
                    self.execute_action(UiAction::ToggleQueuePopover);
                }
            }
            (DIGIT_1..=DIGIT_9, true, false, false) => {
                return !is_repeat && self.open_sidebar_entry(usize::from(vk - DIGIT_1));
            }
            _ => return false,
        }
        true
    }

    /// Ctrl+, opens the settings, but not below a dialog.
    pub fn settings_from_shortcut(&mut self) {
        if !self.has_blocking_modal() {
            self.execute_action(UiAction::Navigate(PageRoute::Settings));
        }
    }

    /// Puts the caret into the search box, which may first have to come on screen.
    pub fn search_from_shortcut(&mut self) {
        if self.has_blocking_modal() || self.minimal_mode {
            return;
        }
        if self.show_settings_overlay {
            self.settings_overlay_focus_search();
            return;
        }
        if self.show_lyrics_overlay {
            self.show_lyrics_overlay = false;
            self.sync_fullscreen_eligibility();
            self.update_viz_subscription();
        }
        self.execute_action(UiAction::FocusSearch);
        if !self.search_query.is_empty() {
            self.search_select_all();
        }
        let narrow = self.last_win_w < Theme::SIDEBAR_AUTO_COLLAPSE_WIDTH;
        let sidebar_shown = if narrow {
            self.narrow_sidebar_overlay_open
        } else {
            !self.settings.sidebar_collapsed
        };
        // The compact layout and the video pages have a search box of their own.
        if !sidebar_shown && self.last_win_w >= Theme::COMPACT_WIDTH && !self.is_bili_video_mode() {
            self.execute_action(UiAction::ToggleSidebar);
        }
    }

    /// The lyrics page filling the screen, or back to the window from there.
    fn toggle_full_screen_player(&mut self) {
        if self.minimal_mode || self.smtc.title.trim().is_empty() {
            return;
        }
        if self.show_lyrics_overlay && self.is_window_fullscreen {
            self.set_fullscreen_mode(false);
            return;
        }
        if !self.show_lyrics_overlay {
            self.close_settings_overlay();
            self.execute_action(UiAction::ToggleLyricsOverlay);
        }
        self.set_fullscreen_mode(true);
    }

    /// Opens the page of the sidebar entry at `index`, counted from the top without hidden ones.
    fn open_sidebar_entry(&mut self, index: usize) -> bool {
        if self.minimal_mode || self.has_blocking_modal() || self.is_bili_video_mode() {
            return false;
        }
        let first = [
            ("home", PageRoute::Home),
            ("browse", PageRoute::Browse),
            ("radio", PageRoute::Radio),
            ("viz", PageRoute::Visualizer),
        ];
        let library = self.sidebar_library_items_for();
        let shown = |key: &str| !self.settings.hidden_sidebar_keys.iter().any(|k| k == key);
        let entry = first
            .into_iter()
            .chain(library.into_iter().map(|(key, _, _, route)| (key, route)))
            .filter(|(key, _)| shown(key))
            .nth(index);
        let Some((_, route)) = entry else {
            return false;
        };
        self.close_settings_overlay();
        if self.route == route {
            // Opening the same page again would switch Cover Flow on.
            self.show_lyrics_overlay = false;
            self.sync_fullscreen_eligibility();
            self.update_viz_subscription();
        } else {
            self.execute_action(UiAction::Navigate(route));
        }
        true
    }

    /// A dialog that must be answered before anything behind it reacts.
    pub(in crate::app_ui) fn has_blocking_modal(&self) -> bool {
        self.center_prompt_open()
            || self.native_am_login.open
            || self.metadata_editor.is_some()
            || self.artist_picker_modal.is_some()
            || self.local_folder_modal.is_some()
            || self.comments_modal.open
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.transfer_modal.is_some()
            || self.listen_together.modal_open
            || self.ne_inbox.open
            || self.ne_inbox.create_playlist_open
    }

    pub fn on_right_click(&mut self, x: f32, y: f32) -> bool {
        self.mouse_pos = (x, y);
        self.tooltip.silence();
        self.key_focus.hide();
        self.note_user_interaction();
        if self.has_blocking_modal() {
            return false;
        }
        if self.minimal_mode
            && self.minimal_pill_rect.w > 4.0
            && self.minimal_pill_rect.contains(x, y)
        {
            if matches!(
                self.context_menu.as_ref().map(|c| &c.target),
                Some(ContextMenuTarget::MinimalNowPlaying)
            ) {
                self.context_menu = None;
            } else {
                self.context_menu = Some(ContextMenuState::new(
                    RectF::new(x, y, 1.0, 1.0),
                    ContextMenuTarget::MinimalNowPlaying,
                    false,
                ));
                self.context_submenu_open_spring.snap(0.0);
                Self::trigger_open_spring(
                    &mut self.context_menu_open_spring,
                    self.settings.reduce_motion,
                );
            }
            return true;
        }
        if let Some(menu) = self.context_menu.take() {
            // Like the system's own menus: a right-click on something else opens its menu there.
            let beneath = self
                .hit_regions
                .iter()
                .position(|hr| matches!(hr.action, UiAction::CloseContextMenu));
            if menu.menu_rect.contains(x, y) || menu.submenu_rect.contains(x, y) {
                return true;
            }
            if let Some(at) = beneath {
                self.hit_regions.truncate(at);
            }
            if self.open_context_menu_at(x, y) {
                self.context_menu_open_spring.snap(0.0);
                self.context_menu_anim_t = 0.0;
                Self::trigger_open_spring(
                    &mut self.context_menu_open_spring,
                    self.settings.reduce_motion,
                );
            }
            return true;
        }
        self.open_context_menu_at(x, y)
    }

    fn open_context_menu_at(&mut self, x: f32, y: f32) -> bool {
        if self.show_lyrics_overlay
            || self.show_settings_overlay
            || self.bili_video_stage.open
            || self.show_queue_popover
            || self.show_more_popover
            || self.show_output_device_popover
            || self.show_sidebar_footer_popover
            || self.local_more_menu_open
            || self.local_batch.playlist_menu_open
            || (self.route == PageRoute::LocalMusic && self.local_batch.active)
        {
            return false;
        }
        match self.context_menu_action_at(x, y) {
            Some(act) => {
                self.execute_action(act);
                self.context_menu.is_some()
            }
            None => false,
        }
    }

    /// The current song as a list entry, for its menu.
    fn current_song_track(&self) -> AgentTrackInput {
        if let Some(tr) = self
            .cached_queue_upcoming_at
            .checked_sub(1)
            .and_then(|i| self.cached_queue_tracks.get(i))
            .filter(|tr| tr.name == self.smtc.title && tr.artist_name == self.smtc.artist)
        {
            return tr.clone();
        }
        AgentTrackInput {
            id: self.smtc.adam_id.clone().unwrap_or_default(),
            catalog_id: self.smtc.adam_id.clone(),
            name: self.smtc.title.clone(),
            artist_name: self.smtc.artist.clone(),
            album_name: self.smtc.album.clone(),
            duration_sec: self.smtc.duration_sec,
            artwork_url: self.smtc.artwork_url.clone(),
            ..Default::default()
        }
    }

    /// The "•••" menu of whatever song or container lies under the pointer, opened at the pointer.
    fn context_menu_action_at(&self, x: f32, y: f32) -> Option<UiAction> {
        let anchor = RectF::new(x, y, 1.0, 1.0);
        let track_menu = |track: AgentTrackInput| UiAction::OpenTrackContextMenu { track, anchor };
        let card_menu = |kind: &str, id: &str, title: &str, artwork_url: Option<String>| {
            UiAction::OpenPlaylistCardContextMenu {
                card: MediaCardItem {
                    id: id.to_string(),
                    kind: kind.to_string(),
                    title: title.to_string(),
                    artwork_url,
                    ..Default::default()
                },
                anchor,
            }
        };
        for hr in self.hit_regions.iter().rev().filter(|hr| hr.rect.contains(x, y)) {
            return match &hr.action {
                // Buttons that sit on a row or card: use the item beneath them.
                UiAction::PlayContainer { .. }
                | UiAction::TogglePlayPause
                | UiAction::GoToArtistByName(_)
                | UiAction::GoToArtistExact(_)
                | UiAction::OpenArtistMenu { .. }
                | UiAction::GoToAlbumByName { .. }
                | UiAction::OpenArtistPicker { .. } => continue,
                UiAction::OpenTrackContextMenu { track, .. }
                | UiAction::ImportTrackToAmLibrary { track, .. }
                | UiAction::DownloadTrack(track)
                | UiAction::PlaySingleTrack(track) => Some(track_menu(track.clone())),
                UiAction::PlayTrackList { source, index } => self
                    .tracks_for_list_source(*source)
                    .get(*index)
                    .cloned()
                    .map(track_menu),
                UiAction::PlayShelfTrack {
                    from_browse,
                    section_index,
                    track_index,
                } => {
                    let sections = if *from_browse {
                        &self.browse_sections
                    } else {
                        &self.home_sections
                    };
                    resolve_section_tracks(sections.get(*section_index)?)
                        .get(*track_index)
                        .cloned()
                        .map(track_menu)
                }
                UiAction::PlayHistoryTrackList { tab, index } => {
                    self.history_tab_tracks(*tab).get(*index).cloned().map(track_menu)
                }
                UiAction::OpenLocalVisibleTrackContextMenu { index, .. } => {
                    self.local_visible_track_at(*index).map(track_menu)
                }
                // The page's Play button uses this action too; only rows have a menu of their own.
                UiAction::PlayLocalVisibleTracks { index } => self
                    .hit_regions
                    .iter()
                    .any(|other| {
                        matches!(
                            other.action,
                            UiAction::OpenLocalVisibleTrackContextMenu { index: i, .. } if i == *index
                        ) && other.rect.y < hr.rect.bottom()
                            && hr.rect.y < other.rect.bottom()
                    })
                    .then(|| self.local_visible_track_at(*index))
                    .flatten()
                    .map(track_menu),
                // Cover and title in the player bar; the lyrics button is smaller.
                UiAction::ToggleLyricsOverlay
                    if hr.rect.w > 60.0 && !self.smtc.title.is_empty() =>
                {
                    Some(track_menu(self.current_song_track()))
                }
                UiAction::OpenDetailContextMenu { .. } => {
                    Some(UiAction::OpenDetailContextMenu { anchor })
                }
                UiAction::OpenPlaylistCardContextMenu { card, .. } => {
                    Some(UiAction::OpenPlaylistCardContextMenu {
                        card: card.clone(),
                        anchor,
                    })
                }
                UiAction::Navigate(PageRoute::ContainerDetail {
                    kind,
                    id,
                    title_hint,
                })
                | UiAction::MinimalOpenRoute(PageRoute::ContainerDetail {
                    kind,
                    id,
                    title_hint,
                }) => Some(card_menu(kind, id, title_hint, None)),
                UiAction::OpenContainerFromCard {
                    kind,
                    id,
                    title_hint,
                    artwork_url,
                    ..
                } if !matches!(
                    kind.as_str(),
                    "station" | "stations" | "songs" | "ne-station" | "kg-fm"
                ) =>
                {
                    Some(card_menu(kind, id, title_hint, artwork_url.clone()))
                }
                _ => None,
            };
        }
        None
    }

    pub(in crate::app_ui) fn apply_drag_at(&mut self, x: f32, commit: bool) {
        self.apply_drag_at_xy(x, self.mouse_pos.1, commit);
    }

    pub(in crate::app_ui) fn apply_drag_at_xy(&mut self, x: f32, y: f32, commit: bool) {
        let Some(drag) = self.active_drag else {
            return;
        };
        self.note_user_interaction();
        match drag {
            ActiveDrag::LyricsSeek(bar) | ActiveDrag::MiniPlayerSeek(bar) => {
                let ratio = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                if self.smtc.duration_sec > 0.5 {
                    let sec = ratio * self.smtc.duration_sec;
                    self.smtc.position_sec = sec;
                    self.playhead_anchor_sec = sec;
                    self.playhead_anchor_inst = Instant::now();
                    self.reset_playhead_startup_floor(false);
                    // P2-7: Immediately fold manual wheel scroll offset & release 3.2s scroll lock on progress seek.
                    self.lyrics_view.release_user_scroll_for_seek();
                    self.lyrics_view.animator.reset_word_clamps();
                    // Coalesce scrubber drag: preview only while dragging; dispatch backend seek ONLY on release!
                    if commit {
                        self.last_drag_ipc = Instant::now();
                        if self.bili_video_stage.open && self.is_playing_bilibili_track() {
                            self.on_bili_video_seek_commit(sec, None);
                        } else {
                            self.control_player("seek", Some(sec));
                        }
                    } else if self.bili_video_stage.open
                        && self.is_playing_bilibili_track()
                        && self.bili_video_engine.is_loading_or_seeking()
                        && self.smtc.status == "Playing"
                    {
                        self.bili_video_stage.seek_pause_resume_playing = true;
                        self.bili_video_stage.internal_seek_pause_guard = true;
                        self.control_player("pause", None);
                        self.bili_video_stage.internal_seek_pause_guard = false;
                        self.smtc.position_sec = sec;
                        self.playhead_anchor_sec = sec;
                        self.playhead_anchor_inst = Instant::now();
                    }
                }
            }
            ActiveDrag::LyricsVolume(bar) | ActiveDrag::PopoverVolume(bar) => {
                let ratio = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                self.apply_volume_drag_ratio(ratio, commit);
            }
            ActiveDrag::VerticalVolume(bar) => {
                let ratio = ((bar.bottom() - y) / bar.h.max(1.0)).clamp(0.0, 1.0) as f64;
                self.apply_volume_drag_ratio(ratio, commit);
            }
            ActiveDrag::BiliDanmakuOpacity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (0.20 + t * 0.80).clamp(0.20, 1.0);
                self.settings.bili_danmaku_opacity = v;
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::BiliDanmakuFontScale(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (0.65 + t * 0.95).clamp(0.65, 1.60);
                self.settings.bili_danmaku_font_scale = v;
                self.bili_video_stage.danmaku_config = self
                    .settings
                    .to_bili_danmaku_config(self.bili_video_stage.danmaku_enabled);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::BiliPortraitSwipe {
                start_y,
                cur_y: _,
                dragged,
            } => {
                let dy = y - start_y;
                let now_dragged = dragged || dy.abs() > 8.0;
                if !commit {
                    self.bili_video_stage.portrait_swipe_offset_y = if now_dragged {
                        dy.clamp(-160.0, 160.0)
                    } else {
                        0.0
                    };
                    self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                    self.active_drag = Some(ActiveDrag::BiliPortraitSwipe {
                        start_y,
                        cur_y: y,
                        dragged: now_dragged,
                    });
                } else {
                    const SWIPE_THRESHOLD: f32 = 68.0;
                    if dy <= -SWIPE_THRESHOLD {
                        self.step_bili_portrait_video(1);
                    } else if dy >= SWIPE_THRESHOLD {
                        self.step_bili_portrait_video(-1);
                    } else if !now_dragged {
                        self.bili_video_stage.portrait_swipe_offset_y = 0.0;
                        self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                        self.execute_action(UiAction::TogglePlayPause);
                    } else if self.settings.reduce_motion {
                        self.bili_video_stage.portrait_swipe_offset_y = 0.0;
                        self.bili_video_stage.portrait_swipe_vel_y = 0.0;
                    }
                }
            }
            ActiveDrag::BiliCarousel { .. } => self.drag_bili_carousel(x, y, commit),
            ActiveDrag::WindowCornerRadius(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let rad = (t * 28.0).round();
                self.settings.window_corner_radius = rad;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::AnimationSpeed(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (((0.5 + t * 1.5) * 10.0).round() / 10.0).clamp(0.5, 2.0);
                self.settings.animation_speed = v;
                if commit {
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                    self.sync_desktop_lyrics();
                }
            }
            ActiveDrag::LiquidGlassRefraction(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 1.8) * 20.0).round() / 20.0;
                self.settings.liquid_glass_refraction = v.clamp(0.0, 1.8);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LiquidGlassDispersion(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 2.0) * 20.0).round() / 20.0;
                self.settings.liquid_glass_dispersion = v.clamp(0.0, 2.0);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LiquidGlassOpacity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = (t * 100.0).round() / 100.0;
                self.settings.liquid_glass_opacity = clamp_liquid_glass_opacity(snapped);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LiquidGlassBlur(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = ((t * 2.0) * 20.0).round() / 20.0;
                self.settings.liquid_glass_blur = clamp_liquid_glass_blur(snapped);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::AppleParkPreviewScroll {
                start_y,
                start_scroll,
            } => {
                let next = (start_scroll - (y - start_y))
                    .clamp(0.0, self.apple_park_preview_max_scroll_y);
                self.apple_park_preview_scroll_y = next;
                self.apple_park_preview_scroll_target_y = next;
                self.apple_park_preview_scroll_vel_y = 0.0;
            }
            ActiveDrag::CompactTabBar {
                track,
                press_x,
                press_at,
                initial_tab_idx,
                dragged,
            } => {
                self.compact_tab_drag_x = Some(x);
                let now_dragged = dragged || (x - press_x).abs() > 4.0;
                if !commit {
                    if now_dragged {
                        self.compact_tab_drag_active = true;
                    }
                    self.active_drag = Some(ActiveDrag::CompactTabBar {
                        track,
                        press_x,
                        press_at,
                        initial_tab_idx,
                        dragged: now_dragged,
                    });
                } else {
                    let was_scrub = now_dragged || self.compact_tab_drag_active;
                    self.compact_tab_drag_active = false;
                    self.compact_tab_drag_x = None;
                    let col = ((track.w - 12.0) / 5.0).max(1.0);
                    let target_idx = if was_scrub {
                        (((x - (track.x + 6.0)) / col).floor() as isize).clamp(0, 4) as usize
                    } else {
                        initial_tab_idx.min(4)
                    };
                    let act = match target_idx {
                        0 => UiAction::Navigate(PageRoute::Home),
                        1 => UiAction::Navigate(PageRoute::Browse),
                        2 => UiAction::Navigate(PageRoute::Radio),
                        3 => UiAction::Navigate(PageRoute::LibPlaylists),
                        _ => UiAction::FocusSearch,
                    };
                    self.execute_action(act);
                }
            }
            ActiveDrag::FrostedGlassOpacity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let span = d2d_renderer::MAX_FROSTED_GLASS_OPACITY
                    - d2d_renderer::MIN_FROSTED_GLASS_OPACITY;
                let raw = d2d_renderer::MIN_FROSTED_GLASS_OPACITY + t * span;
                let snapped = (raw * 100.0).round() / 100.0;
                self.settings.frosted_glass_opacity = clamp_frosted_glass_opacity(snapped);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::FrostedGlassResolution(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let span = d2d_renderer::MAX_FROSTED_GLASS_RESOLUTION
                    - d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION;
                let raw = d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION + t * span;
                let snapped = (raw * 20.0).round() / 20.0;
                self.settings.frosted_glass_resolution = clamp_frosted_glass_resolution(snapped);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgRed(bar) => {
                self.apply_custom_bg_stop_channel(RgbChannel::R, bar, x, commit);
            }
            ActiveDrag::CustomBgGreen(bar) => {
                self.apply_custom_bg_stop_channel(RgbChannel::G, bar, x, commit);
            }
            ActiveDrag::CustomBgBlue(bar) => {
                self.apply_custom_bg_stop_channel(RgbChannel::B, bar, x, commit);
            }
            ActiveDrag::CustomBgDim(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = ((t * 0.85) * 100.0).round() / 100.0;
                self.settings.custom_bg_dim = v.clamp(0.0, 0.85);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgBlur(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let v = (t * 24.0).round();
                self.settings.custom_bg_blur = v.clamp(0.0, 24.0);
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgScale(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = crate::custom_bg::CUSTOM_BG_SCALE_MIN
                    + t * (crate::custom_bg::CUSTOM_BG_SCALE_MAX - crate::custom_bg::CUSTOM_BG_SCALE_MIN);
                self.settings.custom_bg_scale = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgOffsetX(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = -crate::custom_bg::CUSTOM_BG_OFFSET_MAX
                    + t * (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX);
                self.settings.custom_bg_offset_x = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgOffsetY(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = -crate::custom_bg::CUSTOM_BG_OFFSET_MAX
                    + t * (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX);
                self.settings.custom_bg_offset_y = (raw * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::SidebarTransparency(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                self.settings.sidebar_transparency = (t * 100.0).round() / 100.0;
                self.backdrop_fp.valid = false;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::CustomBgGradientAngle(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let deg = (t * 360.0).round().clamp(0.0, 360.0);
                self.settings.custom_bg_gradient_angle_deg = if deg >= 360.0 { 0.0 } else { deg };
                self.settings.custom_bg_mode = CustomBgMode::SolidColor;
                self.settings.custom_bg_gradient_enabled = true;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::ThemeColorChannel(target, ch, bar) => {
                self.apply_theme_color_channel(target, ch, bar, x, commit);
            }
            ActiveDrag::LiquidGlassTintAlpha(bar) => {
                self.apply_liquid_glass_tint_alpha(bar, x, commit);
            }
            ActiveDrag::DesktopLyricsOpacity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = crate::desktop_lyrics::OPACITY_MIN
                    + t * (crate::desktop_lyrics::OPACITY_MAX - crate::desktop_lyrics::OPACITY_MIN);
                let snapped = (raw * 20.0).round() / 20.0;
                self.settings.desktop_lyrics_opacity = crate::desktop_lyrics::clamp_opacity(snapped);
                self.sync_desktop_lyrics();
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::DesktopLyricsGlowIntensity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let snapped = (t * 20.0).round() / 20.0;
                self.settings.desktop_lyrics_glow_intensity =
                    crate::desktop_lyrics::clamp_glow_intensity(snapped);
                self.sync_desktop_lyrics();
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBlossomGlowBoost(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let val = (t * crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_MAX * 10.0).round() / 10.0;
                self.settings.lyrics_blossom_glow_boost =
                    crate::lyrics_blossom::clamp_glow_boost(val);
                let cfg = self.settings.blossom_motion_config();
                self.lyrics_view.blossom_cfg = cfg;
                self.lyrics_view.animator.blossom_cfg = cfg;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBackdropSensitivity(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::SENSITIVITY_MIN;
                let hi = crate::lyrics_backdrop_gpu::SENSITIVITY_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.sensitivity = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBackdropSpeed(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::SPEED_MUL_MIN;
                let hi = crate::lyrics_backdrop_gpu::SPEED_MUL_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.speed_mul = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBackdropSaturation(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::BASE_SAT_MIN;
                let hi = crate::lyrics_backdrop_gpu::BASE_SAT_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.base_saturation = (raw / 0.05).round() * 0.05;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBackdropManualScrim(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MIN;
                let hi = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.manual_scrim = (raw / 0.01).round() * 0.01;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsBackdropManualBlur(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let lo = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MIN;
                let hi = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MAX;
                let raw = lo + t * (hi - lo);
                self.settings.lyrics_backdrop.manual_blur = (raw / 0.5).round() * 0.5;
                self.settings.lyrics_backdrop = self.settings.lyrics_backdrop.clamped();
                self.lyrics_view.backdrop_config = self.settings.lyrics_backdrop;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::VizCustomFps(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let fps = (30.0 + t * 330.0).round() as u32;
                self.settings.viz_custom_fps = fps.clamp(30, 360);
                self.settings.viz_fps_cap = FpsCap::Custom;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsCustomFps(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let fps = (30.0 + t * 330.0).round() as u32;
                self.settings.lyrics_custom_fps = fps.clamp(30, 360);
                self.settings.lyrics_fps_cap = FpsCap::Custom;
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::LyricsFontScale(bar) => {
                let t = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                let raw = d2d_renderer::LYRICS_FONT_SCALE_MIN
                    + t * (d2d_renderer::LYRICS_FONT_SCALE_MAX
                        - d2d_renderer::LYRICS_FONT_SCALE_MIN);
                let snapped = (raw * 20.0).round() / 20.0;
                self.settings.lyrics_font_style.lyrics_font_scale = snapped.clamp(
                    d2d_renderer::LYRICS_FONT_SCALE_MIN,
                    d2d_renderer::LYRICS_FONT_SCALE_MAX,
                );
                self.lyrics_view.invalidate_layout_cache();
                if commit && self.wake_hwnd != 0 {
                    self.save_settings();
                }
            }
            ActiveDrag::PluginSlider => {
                self.apply_plugin_slider_drag(x, commit);
            }
            ActiveDrag::QueueRow(drag) => self.apply_queue_row_drag(drag, x, y, commit),
            ActiveDrag::PageScrollbar {
                track,
                thumb_h,
                grab_offset_y,
            } => {
                let target = scrub_scroll_y_from_pointer(
                    track,
                    thumb_h,
                    grab_offset_y,
                    y,
                    self.max_scroll_y,
                );
                self.scroll_y = target;
                self.scroll_target_y = target;
                self.scroll_vel_y = 0.0;
                self.page_scrollbar
                    .note_scroll_activity(self.settings.reduce_motion);
            }
            ActiveDrag::AlphaIndexScrub(strip_rect) => {
                self.apply_alpha_index_scrub(strip_rect, y);
            }
            ActiveDrag::DolbyObjectClick => {}
            ActiveDrag::DolbyGainSlider { id, slider } => {
                let frac = ((x - slider.x) / slider.w.max(1.0)).clamp(0.0, 1.0);
                crate::dolby_binaural::set_dolby_channel_gain(id, frac * 2.0);
            }
            ActiveDrag::DolbyMarquee { start_x, start_y } => {
                let rect = RectF::new(
                    start_x.min(x),
                    start_y.min(y),
                    (x - start_x).abs(),
                    (y - start_y).abs(),
                );
                if commit {
                    if rect.w >= 4.0 || rect.h >= 4.0 {
                        let ids: Vec<u16> = self
                            .viz_state
                            .dolby_object_hits
                            .iter()
                            .filter(|hit| rect.contains(hit.x, hit.y))
                            .map(|hit| hit.id)
                            .collect();
                        crate::dolby_binaural::toggle_dolby_channels(&ids);
                    }
                    self.viz_state.dolby_marquee = None;
                } else {
                    self.viz_state.dolby_marquee = Some(rect);
                }
            }
            ActiveDrag::DolbyHead { last_x, last_y } => {
                let (yaw, pitch) = crate::dolby_binaural::dolby_head_orientation();
                let next_yaw = yaw + (x - last_x) * 0.75;
                let next_pitch = pitch - (y - last_y) * 0.55;
                crate::dolby_binaural::set_dolby_head_orientation(next_yaw, next_pitch);
                if !commit {
                    self.active_drag = Some(ActiveDrag::DolbyHead {
                        last_x: x,
                        last_y: y,
                    });
                }
            }
            ActiveDrag::FieldTextSelect => self.field_edit.drag_to(x),
            ActiveDrag::SearchTextSelect => {
                let idx = self.search_hit_test_x(x);
                self.search_cursor = idx;
                if commit && self.search_sel_anchor == Some(self.search_cursor) {
                    self.search_sel_anchor = None;
                }
            }
        }
    }

    /// Handles `F11` and `Alt+Enter` fullscreen shortcuts cleanly.
    /// - If fullscreen is active -> exits fullscreen.
    /// - Otherwise, if no blocking modal is open and Lyrics overlay or Visualizer is active -> enters fullscreen.
    /// - Returns `true` when fullscreen state changed.
    pub fn toggle_fullscreen_from_shortcut(&mut self) -> bool {
        if self.is_window_fullscreen {
            return self.set_fullscreen_mode(false);
        }
        if self.center_prompt_open()
            || self.artist_picker_modal.is_some()
            || self.update_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.transfer_modal.is_some()
            || self.listen_together.modal_open
            || self.ne_inbox.open
            || self.ne_inbox.create_playlist_open
        {
            return false;
        }
        self.set_fullscreen_mode(true)
    }

    pub fn handle_global_hotkey(&mut self, slot: GlobalHotkeySlot) -> bool {
        if !self.settings.global_hotkeys_enabled
            || self.recording_global_hotkey.is_some()
            || !self.settings.is_global_hotkey_slot_enabled(slot)
        {
            return false;
        }
        match slot {
            GlobalHotkeySlot::PlayPause => self.execute_action(UiAction::TogglePlayPause),
            GlobalHotkeySlot::NextTrack => self.execute_action(UiAction::NextTrack),
            GlobalHotkeySlot::PrevTrack => self.execute_action(UiAction::PrevTrack),
            GlobalHotkeySlot::RestartTrack => self.execute_action(UiAction::RestartCurrentTrack),
            GlobalHotkeySlot::VolumeUp => self.execute_action(UiAction::AdjustVolumeStep(0.05)),
            GlobalHotkeySlot::VolumeDown => self.execute_action(UiAction::AdjustVolumeStep(-0.05)),
            GlobalHotkeySlot::ToggleMute => self.execute_action(UiAction::ToggleMute),
            GlobalHotkeySlot::LikeCurrentTrack => self.execute_action(UiAction::LikeCurrentTrack),
            GlobalHotkeySlot::ToggleWindow => self.execute_action(UiAction::ToggleMainWindowVisibility),
            GlobalHotkeySlot::ToggleDesktopLyrics => self.execute_action(UiAction::ToggleDesktopLyrics),
            GlobalHotkeySlot::ToggleDesktopLyricsLock => self.execute_action(UiAction::ToggleDesktopLyricsLocked),
            GlobalHotkeySlot::ToggleMinimalMode => self.execute_action(UiAction::ToggleMinimalMode),
            GlobalHotkeySlot::ToggleLyricsOverlay => self.execute_action(UiAction::ToggleLyricsOverlay),
        }
        true
    }

    pub fn handle_global_hotkey_record_key(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
    ) -> bool {
        let Some(slot) = self.recording_global_hotkey else {
            return false;
        };
        // Esc cancels recording and restores active hotkeys
        if vk == 0x1B {
            self.recording_global_hotkey = None;
            if self.wake_hwnd != 0 {
                Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
            }
            return true;
        }
        // Bare Backspace / Delete unbinds just this slot
        if (vk == 0x08 || vk == 0x2E) && !ctrl && !alt && !shift && !win {
            self.settings
                .set_global_hotkey_for(slot, GlobalHotkeyBinding::unbound());
            self.global_hotkey_conflicts[slot.index()] = false;
            self.global_hotkey_fallback_active[slot.index()] = false;
            self.recording_global_hotkey = None;
            if self.wake_hwnd != 0 {
                self.save_settings();
                Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
            }
            return true;
        }
        // Ignore pure modifier presses until the target key is struck
        if GlobalHotkeyBinding::is_modifier_vk(vk) {
            return true;
        }
        let Some(binding) = GlobalHotkeyBinding::from_capture(vk, ctrl, alt, shift, win) else {
            self.set_banner(
                "请与 Ctrl、Alt 或 Shift 组合使用".to_string(),
                true,
            );
            return true;
        };
        // Avoid self-conflict if another slot already held this exact key combo
        for other in GlobalHotkeySlot::ALL {
            if other != slot && self.settings.global_hotkey_for(other) == binding {
                self.settings
                    .set_global_hotkey_for(other, GlobalHotkeyBinding::unbound());
                self.global_hotkey_conflicts[other.index()] = false;
                self.global_hotkey_fallback_active[other.index()] = false;
            }
        }
        self.settings.set_global_hotkey_for(slot, binding);
        self.recording_global_hotkey = None;
        if self.wake_hwnd != 0 {
            self.save_settings();
            Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
        }
        true
    }

    /// Unified layered `Esc` dismissal priority:
    /// 1. Modals, context menu, and floating popovers
    /// 2. Inline search / filter / NAS text editors
    /// 3. Borderless fullscreen (exits fullscreen FIRST while leaving Lyrics overlay open!)
    /// 4. Lyrics overlay (pressing `Esc` again closes Lyrics)
    /// 5. Sidebar edit mode / Minimal Mode subpage back / Cover Flow / Settings docked overview
    /// 6. The keyboard focus ring
    pub fn handle_escape_key(&mut self) -> bool {
        if self.route == PageRoute::Settings && self.settings_nav.lyrics_font_language_picker_open {
            self.execute_action(UiAction::ToggleLyricsLanguageFontPicker);
            return true;
        }
        if self.recording_global_hotkey.is_some() {
            self.recording_global_hotkey = None;
            if self.wake_hwnd != 0 {
                Self::post_win_msg(self.wake_hwnd, WM_APP_SYNC_GLOBAL_HOTKEYS);
            }
            return true;
        }
        if self.qr_zoom_open {
            self.execute_action(UiAction::CloseQrZoomModal);
            return true;
        }
        if self.close_prompt_open {
            self.execute_action(UiAction::ClosePromptCancel);
            return true;
        }
        if self.route == PageRoute::Visualizer
            && !self.show_lyrics_overlay
            && !self.show_settings_overlay
            && self.viz_state.close_menu()
        {
            return true;
        }
        if self.native_am_login.open {
            self.execute_action(UiAction::NativeAmLoginCancel);
            return true;
        }
        if self.metadata_editor.is_some() {
            self.execute_action(UiAction::CloseMetadataEditor);
            return true;
        }
        if self.local_playlist_dialog_input('\u{1b}') {
            return true;
        }
        if self.local_folder_modal.is_some() {
            self.execute_action(UiAction::CloseLocalFolderPickerModal);
            return true;
        }
        if self.local_more_menu_open {
            self.execute_action(UiAction::CloseLocalMoreMenu);
            return true;
        }
        if self.local_batch.playlist_menu_open {
            self.execute_action(UiAction::LocalBatchClosePlaylistMenu);
            return true;
        }
        if self.route == PageRoute::LocalMusic && self.local_batch.active {
            self.execute_action(UiAction::ExitLocalBatchMode);
            return true;
        }
        if self.artist_picker_modal.is_some() {
            self.execute_action(UiAction::CloseArtistPicker);
            return true;
        }
        if let Some(cm) = &self.context_menu {
            if cm.has_floating_submenu() {
                self.leave_context_submenu();
                return true;
            }
            self.execute_action(UiAction::CloseContextMenu);
            return true;
        }
        if self.show_output_device_popover {
            self.execute_action(UiAction::CloseOutputDevicePopover);
            return true;
        }
        if self.whats_new_modal.is_some() {
            self.execute_action(UiAction::DismissWhatsNewModal);
            return true;
        }
        if self.update_modal.is_some() {
            self.execute_action(UiAction::CloseUpdateModal);
            return true;
        }
        if self.transfer_modal.is_some() {
            if self.transfer_modal.as_ref().is_some_and(|tm| tm.running) {
                self.execute_action(UiAction::MinimizePlaylistTransferModal);
            } else {
                self.execute_action(UiAction::ClosePlaylistTransferModal);
            }
            return true;
        }
        if self.ne_inbox.create_playlist_open {
            self.execute_action(UiAction::CloseNetEaseCreatePlaylist);
            return true;
        }
        if self.ne_inbox.open {
            if self.ne_inbox.active_thread.is_some() {
                self.execute_action(UiAction::NetEaseInboxBackToList);
            } else {
                self.execute_action(UiAction::CloseNetEaseInbox);
            }
            return true;
        }
        if self.listen_together.modal_open {
            self.execute_action(UiAction::CloseListenTogetherModal);
            return true;
        }
        if self.comments_modal.open {
            if self.comments_modal.dropdown_open {
                self.execute_action(UiAction::Comments(CommentsModalAction::CloseDropdown));
            } else {
                self.execute_action(UiAction::Comments(CommentsModalAction::Close));
            }
            return true;
        }
        if self.show_settings_overlay && !self.settings_window_view {
            return self.settings_overlay_escape();
        }
        if self.show_sidebar_footer_popover {
            self.show_sidebar_footer_popover = false;
            return true;
        }
        if self.narrow_sidebar_overlay_open
            && !self.show_lyrics_overlay
            && !self.bili_video_stage.open
        {
            self.search_focused = false;
            self.execute_action(UiAction::CloseNarrowSidebarOverlay);
            return true;
        }
        if self.show_queue_popover || self.show_more_popover {
            if self.show_more_popover && self.more_popover_artist_submenu_open {
                self.more_popover_artist_submenu_open = false;
                return true;
            }
            self.show_queue_popover = false;
            self.show_more_popover = false;
            self.more_popover_artist_submenu_open = false;
            return true;
        }
        if self.network_proxy_editor.is_some() {
            self.network_proxy_editor = None;
            return true;
        }
        if self.narrow_sidebar_overlay_open && !self.show_lyrics_overlay {
            self.execute_action(UiAction::CloseNarrowSidebarOverlay);
            return true;
        }
        if self.sidebar_edit_mode && !self.show_lyrics_overlay && !self.minimal_mode {
            self.execute_action(UiAction::ToggleSidebarEdit);
            return true;
        }
        // The first Esc empties a search field, the next one leaves it.
        if self.search_focused {
            if !self.search_query.is_empty() {
                self.execute_action(UiAction::ClearSearch);
                return true;
            }
            self.search_focused = false;
            self.search_sel_anchor = None;
            return true;
        }
        if self.route == PageRoute::LocalMusic && self.local_filter_focused {
            if !self.local_filter_query.is_empty() {
                self.execute_action(UiAction::ClearLocalFilter);
                return true;
            }
            self.local_filter_focused = false;
            return true;
        }
        if self.cancel_plugin_input() {
            return true;
        }
        if self.has_nas_editor_focus() {
            self.blur_nas_editor();
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.confirm.is_some() {
            self.bili_video_stage.confirm = None;
            return true;
        }
        if self.bili_video_stage.open
            && self.bili_video_stage.active_popover == Some(BiliVideoPopover::DanmakuSettings)
            && self.bili_video_stage.dm_block_focused
        {
            self.bili_video_stage.dm_block_focused = false;
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.active_popover.is_some() {
            self.bili_video_stage.active_popover = None;
            self.bili_video_stage.dm_block_focused = false;
            return true;
        }
        if self.bili_video_stage.open && self.bili_video_stage.danmaku_focused {
            self.bili_video_stage.danmaku_focused = false;
            return true;
        }
        if self.is_window_fullscreen {
            let _ = self.set_fullscreen_mode(false);
            return true;
        }
        if self.bili_video_stage.open {
            self.close_bili_video_stage_ex(true);
            return true;
        }
        if self.show_lyrics_overlay {
            self.show_lyrics_overlay = false;
            self.sync_fullscreen_eligibility();
            self.update_viz_subscription();
            return true;
        }
        if self.sidebar_edit_mode && !self.minimal_mode {
            self.execute_action(UiAction::ToggleSidebarEdit);
            return true;
        }
        if self.minimal_mode && self.minimal_nav_stack.len() > 1 {
            self.execute_action(UiAction::MinimalNavigateBack);
            return true;
        }
        if self.route == PageRoute::LibAlbums && self.albums_cover_flow {
            self.albums_cover_flow = false;
            return true;
        }
        if self.route == PageRoute::LibPlaylists && self.playlists_cover_flow {
            self.playlists_cover_flow = false;
            return true;
        }
        if self.route == PageRoute::Settings && self.settings_nav.active_detail.is_some() {
            self.execute_action(UiAction::CloseSettingsDetail);
            return true;
        }
        if self.route == PageRoute::Settings && self.settings_nav.active_subpage.is_some() {
            self.execute_action(UiAction::SettingsNavigateRoot);
            return true;
        }
        self.key_focus.hide()
    }

    pub(in crate::app_ui) fn apply_lyrics_source_pref(&mut self, pref: lyrics::LyricsSourcePref) {
        self.lyrics_view.source_pref = pref;
        self.set_lyrics_offset(0.0);
        self.attach_current_lyrics(None);
        self.lyrics_view.invalidate_layout_cache();
        let lbl = pref.label();
        if !self.smtc.title.is_empty() {
            let key = lyrics::make_lyrics_cache_key(
                self.smtc.adam_id.as_deref(),
                &self.smtc.title,
                &self.smtc.artist,
            );
            self.current_lyrics_key = key.clone();
            self.dispatch_lyrics_fetch(
                key,
                self.smtc.adam_id.clone(),
                self.smtc.title.clone(),
                self.smtc.artist.clone(),
                self.smtc.album.clone(),
                self.smtc.duration_sec,
                true,
            );
        }
        self.set_banner(format!("歌词来源：{lbl}"), false);
    }

    pub fn handle_lyrics_action(&mut self, act: LyricsHitAction) {
        match act {
            LyricsHitAction::CloseLyrics => {
                self.show_lyrics_overlay = false;
                self.sync_fullscreen_eligibility();
                self.update_viz_subscription();
            }
            LyricsHitAction::ToggleFullscreen => {
                self.execute_action(UiAction::ToggleFullscreen);
            }
            LyricsHitAction::WinMinimize => {
                self.execute_action(UiAction::WindowMinimize);
            }
            LyricsHitAction::WinToggleMaximize => {
                self.execute_action(UiAction::WindowToggleMaximize);
            }
            LyricsHitAction::WinClose => {
                self.execute_action(UiAction::WindowClose);
            }
            LyricsHitAction::SeekToSec(sec) => {
                let acoustic_lat = self.lyrics_view.current_acoustic_latency_sec();
                let margin = lyrics_click_seek_margin_sec(acoustic_lat);
                let mut target = (sec.max(0.0) + margin).max(0.0);
                if self.smtc.duration_sec > 0.5 {
                    target = target.min((self.smtc.duration_sec - 0.05).max(0.0));
                }
                self.lyrics_view.clear_end_latch();
                self.smtc.position_sec = target;
                self.playhead_anchor_sec = target;
                self.playhead_anchor_inst = Instant::now();
                self.control_player("seek", Some(target));
            }
            LyricsHitAction::ScrubProgressBar(bar) => {
                self.lyrics_view.clear_end_latch();
                let ratio = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                self.execute_action(UiAction::SeekRatio(ratio));
            }
            LyricsHitAction::ScrubVolumeBar(bar) => {
                let ratio = ((self.mouse_pos.0 - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) as f64;
                self.execute_action(UiAction::SetVolumeRatio(ratio));
            }
            LyricsHitAction::TogglePlayPause => {
                self.lyrics_view.clear_end_latch();
                self.execute_action(UiAction::TogglePlayPause);
            }
            LyricsHitAction::PrevTrack => {
                self.execute_action(UiAction::PrevTrack);
            }
            LyricsHitAction::NextTrack => {
                self.execute_action(UiAction::NextTrack);
            }
            LyricsHitAction::ToggleShuffle => {
                self.execute_action(UiAction::ToggleShuffleMode);
            }
            LyricsHitAction::ToggleRepeat => {
                self.execute_action(UiAction::ToggleRepeatMode);
            }
            LyricsHitAction::CycleLyricsSource => {
                let next = self.lyrics_view.source_pref.next();
                self.apply_lyrics_source_pref(next);
            }
            LyricsHitAction::NudgeLyricsOffset(delta) => {
                let next = ((self.lyrics_view.sync_offset_sec + delta) * 10.0)
                    .round()
                    .clamp(-50.0, 50.0)
                    / 10.0;
                self.set_lyrics_offset(next);
            }
            LyricsHitAction::ResetLyricsOffset => {
                self.set_lyrics_offset(0.0);
            }
            LyricsHitAction::ToggleTranslation => {
                if self.lyrics_view.toggle_translation_from_button() {
                    self.settings.lyrics_show_translation = self.lyrics_view.show_translation;
                    if self.wake_hwnd != 0 {
                        self.save_settings();
                    }
                }
            }
            LyricsHitAction::OpenTranslationMenu(anchor) => {
                if matches!(
                    self.context_menu.as_ref().map(|m| &m.target),
                    Some(ContextMenuTarget::LyricsTranslate)
                ) {
                    self.context_menu = None;
                } else {
                    self.context_menu = Some(ContextMenuState::new(
                        anchor,
                        ContextMenuTarget::LyricsTranslate,
                        true,
                    ));
                    self.context_submenu_open_spring.snap(0.0);
                    Self::trigger_open_spring(
                        &mut self.context_menu_open_spring,
                        self.settings.reduce_motion,
                    );
                }
            }
            LyricsHitAction::ToggleImmersiveMode => {
                self.execute_action(UiAction::ToggleLyricsImmersiveMode);
            }
            LyricsHitAction::OpenMoreMenu(anchor) => {
                if self.context_menu.is_some() {
                    self.context_menu = None;
                } else {
                    self.context_menu = Some(ContextMenuState::new(
                        anchor,
                        ContextMenuTarget::NowPlaying,
                        true,
                    ));
                    self.context_submenu_open_spring.snap(0.0);
                    Self::trigger_open_spring(
                        &mut self.context_menu_open_spring,
                        self.settings.reduce_motion,
                    );
                }
            }
            LyricsHitAction::ToggleLikeCurrentTrack => {
                self.execute_action(UiAction::LikeCurrentTrack);
            }
            LyricsHitAction::OpenListenTogether => {
                self.execute_action(UiAction::OpenListenTogetherModal);
            }
            LyricsHitAction::GoToArtist => {
                let mut artists =
                    backends::split_artist_names(&self.smtc.artist, Some(&self.smtc.title));
                if artists.len() >= 2 {
                    self.execute_action(UiAction::OpenArtistPicker {
                        artists,
                        source_title: self.smtc.title.clone(),
                    });
                } else if let Some(artist) = artists.pop() {
                    self.execute_action(UiAction::GoToArtistExact(artist));
                }
            }
            LyricsHitAction::ImportLocalLyrics => {
                self.spawn_pick_local_lyrics_dialog();
            }
            LyricsHitAction::ToggleLyricsVisible => {
                if !self.lyrics_view.lyrics_available() {
                    // Nothing to show or hide for this song: say so, and keep lyrics on for the next.
                    self.lyrics_view.show_queue = false;
                    self.lyrics_view.show_lyrics = true;
                    self.set_banner("暂无歌词".to_string(), false);
                } else if self.lyrics_view.show_queue {
                    self.lyrics_view.show_queue = false;
                    self.lyrics_view.show_lyrics = true;
                } else {
                    self.lyrics_view.show_lyrics = !self.lyrics_view.show_lyrics;
                }
            }
            LyricsHitAction::ToggleLyricsQueue => {
                self.lyrics_view.show_queue = !self.lyrics_view.show_queue;
                if self.lyrics_view.show_queue {
                    let q = self.active_queue_tracks();
                    let cur_idx = self
                        .smtc
                        .adam_id
                        .as_deref()
                        .and_then(|aid| q.iter().position(|t| t.effective_adam_id() == aid))
                        .or_else(|| {
                            if self.smtc.title.is_empty() {
                                None
                            } else {
                                q.iter().position(|t| {
                                    t.name.eq_ignore_ascii_case(&self.smtc.title)
                                        && (self.smtc.artist.is_empty()
                                            || t.artist_name.eq_ignore_ascii_case(&self.smtc.artist))
                                })
                            }
                        })
                        .unwrap_or(0);
                    let vis_h = if self.lyrics_view.queue_column_rect.h > 80.0 {
                        self.lyrics_view.queue_column_rect.h - 48.0
                    } else {
                        420.0
                    };
                    let row_h = LyricsViewState::QUEUE_ROW_STRIDE;
                    let max_est = ((q.len() as f32) * row_h - vis_h).max(0.0);
                    self.lyrics_view.set_queue_tracks(q);
                    self.lyrics_queue_sync_epoch = self.lyrics_queue_version;
                    self.last_lyrics_queue_sig = self.compute_queue_sig();
                    self.lyrics_view.queue_max_scroll_y = max_est;
                    let init_q = ((cur_idx as f32) * row_h - vis_h * 0.30).clamp(0.0, max_est);
                    self.lyrics_view.queue_scroll_y = init_q;
                    self.lyrics_view.queue_scroll_target_y = init_q;
                    self.lyrics_view.queue_scroll_vel_y = 0.0;
                }
            }
            LyricsHitAction::JumpLyricsQueueIndex(idx) => {
                self.execute_action(UiAction::JumpQueueIndex(idx));
            }
            LyricsHitAction::OpenComments => {
                self.execute_action(UiAction::OpenCommentsModal);
            }
            LyricsHitAction::Swallow => {}
        }
    }

    pub(in crate::app_ui) fn spawn_sta_file_dialog<F>(&self, task: F)
    where
        F: FnOnce(mpsc::Sender<AsyncMsg>, usize) + Send + 'static,
    {
        if self.wake_hwnd == 0 {
            return;
        }
        if FILE_DIALOG_OPEN
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_err()
        {
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        let spawn_res = std::thread::Builder::new()
            .name("am-file-dialog".to_string())
            .spawn(move || {
                struct DialogOpenGuard;
                impl Drop for DialogOpenGuard {
                    fn drop(&mut self) {
                        FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
                    }
                }
                let _open_guard = DialogOpenGuard;
                let _com = StaComGuard::init();
                let _modal = crate::watchdog::enter_modal_pause();
                task(tx, hwnd);
                restore_foreground_window_best_effort(hwnd);
                Self::post_ui_wake(hwnd);
            });
        if let Err(e) = spawn_res {
            FILE_DIALOG_OPEN.store(false, std::sync::atomic::Ordering::Release);
            crate::logger::error("ui", &format!("Failed to spawn STA file dialog thread: {e}"));
        }
    }

    fn lyrics_import_song(&self) -> LyricsImportSong {
        LyricsImportSong {
            title: self.smtc.title.clone(),
            artist: self.smtc.artist.clone(),
            key: self.current_lyrics_key.clone(),
        }
    }

    pub(in crate::app_ui) fn is_lyrics_song_current(&self, song: &LyricsImportSong) -> bool {
        song.title.is_empty()
            || (song.title == self.smtc.title && song.artist == self.smtc.artist)
    }

    pub(in crate::app_ui) fn spawn_pick_local_lyrics_dialog(&self) {
        let song = self.lyrics_import_song();
        self.spawn_sta_file_dialog(move |tx, _hwnd| {
            if let Some(path) = pick_local_lyrics_file_dialog() {
                let _ = tx.send(AsyncMsg::LocalLyricsFilePicked { path, song });
            }
        });
    }

    pub(in crate::app_ui) fn spawn_pick_custom_bg_dialog(&self) {
        self.spawn_sta_file_dialog(|tx, _hwnd| {
            if let Some(path) = pick_custom_bg_file_dialog() {
                let _ = tx.send(AsyncMsg::CustomBgFilePicked(path));
            }
        });
    }

    pub fn import_lyrics_from_path(&mut self, path: &std::path::Path) -> bool {
        let song = self.lyrics_import_song();
        self.import_lyrics_for_song(path, song)
    }

    /// The song may have changed since the file dialog was opened.
    pub(in crate::app_ui) fn import_lyrics_for_song(
        &mut self,
        path: &std::path::Path,
        song: LyricsImportSong,
    ) -> bool {
        if path.as_os_str().is_empty() {
            return false;
        }
        let path_owned = path.to_path_buf();
        let LyricsImportSong { title, artist, key } = song.clone();
        let sources = self.settings.local_sources.clone();
        let lyrics_dirs = self.settings.lyrics_library_dirs.clone();
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let (res, indexed_opt) = tokio::task::spawn_blocking(move || {
                let bytes = match fs::read(&path_owned) {
                    Ok(b) => b,
                    Err(_) => return (Err("无法读取歌词文件".to_string()), None),
                };
                let txt = lyrics::decode_sidecar_lyrics_bytes(&bytes);
                let parsed = match lyrics::parse_any_lyrics_file(&txt) {
                    Some(p) => p,
                    None => return (Err("不支持的歌词格式".to_string()), None),
                };
                let library_copy = (!title.trim().is_empty())
                    .then(|| {
                        lyrics::persist_imported_lyrics_to_library(&title, &artist, &path_owned)
                    })
                    .flatten();
                let copied = library_copy.is_some();
                lyrics::save_manual_lyrics(&key, &parsed, library_copy);
                let idx_cnt =
                    copied.then(|| lyrics::refresh_lyrics_library_index(&sources, &lyrics_dirs));
                (Ok(parsed), idx_cnt)
            })
            .await
            .unwrap_or_else(|_| (Err("无法读取歌词文件".to_string()), None));
            let _ = tx.send(AsyncMsg::LocalLyricsFileParsed { song, res });
            if let Some(cnt) = indexed_opt {
                let _ = tx.send(AsyncMsg::LyricsLibraryIndexed {
                    count: cnt,
                    refetch_playing: false,
                });
            }
            Self::post_ui_wake(hwnd);
        });
        true
    }

    pub(in crate::app_ui) fn handle_viz_action(&mut self, act: VizHitAction) {
        self.viz_state.apply_local_action(&act);
        match act {
            VizHitAction::SelectStyle(st) => {
                self.settings.viz_default_style = st;
                self.immersive_viz_hud_alpha = 1.0;
                self.last_mouse_move_at = Instant::now();
                self.save_settings();
            }
            VizHitAction::ToggleKiaiDetectorMode => {
                self.settings.kiai_detector_mode = crate::audio_viz::get_kiai_detector_mode();
                self.immersive_viz_hud_alpha = 1.0;
                self.last_mouse_move_at = Instant::now();
                self.save_settings();
            }
            VizHitAction::ToggleKiaiSensitivity => {
                self.settings.kiai_sensitivity = crate::audio_viz::get_kiai_sensitivity();
                self.immersive_viz_hud_alpha = 1.0;
                self.last_mouse_move_at = Instant::now();
                self.save_settings();
            }
            VizHitAction::ToggleOsuTriAudioLink => {
                self.settings.osu_tri_audiolink = self.viz_state.osu_tri_audiolink();
                self.immersive_viz_hud_alpha = 1.0;
                self.last_mouse_move_at = Instant::now();
                self.save_settings();
            }
            VizHitAction::InspectorReset => {
                audio_viz::trigger_inspector_reset();
            }
            VizHitAction::InspectorTogglePause => {
                let next = !audio_viz::is_inspector_paused();
                audio_viz::set_inspector_paused(next);
            }
            VizHitAction::InspectorToggleAutoReset => {
                let next = !audio_viz::is_auto_reset_silence();
                audio_viz::set_auto_reset_silence(next);
            }
            VizHitAction::SwitchQualityTier(q, lossless, atmos) => {
                let mut next = self.audio_prefs.clone();
                next.streaming_audio_quality = q;
                next.lossless_enabled = lossless;
                next.dolby_atmos_setting = atmos;
                self.save_audio_prefs_async(next);
                audio_viz::trigger_inspector_reset();
            }
            VizHitAction::CycleOutputDevice => {
                if self.devices.len() > 1 {
                    let cur_idx = self
                        .devices
                        .iter()
                        .position(|d| d.id == self.settings.preferred_output_device_id)
                        .or_else(|| self.devices.iter().position(|d| d.is_default))
                        .unwrap_or(0);
                    let next_id = self.devices[(cur_idx + 1) % self.devices.len()].id.clone();
                    self.execute_action(UiAction::SelectOutputDevice(next_id));
                }
            }
            VizHitAction::ToggleMenu
            | VizHitAction::KeepMenu
            | VizHitAction::CloseMenu
            | VizHitAction::CycleCurvedStageBg
            | VizHitAction::CycleWmpAlchemyPreset
            | VizHitAction::CycleCloudyBackdropPreset
            | VizHitAction::CycleAudioLinkDemo
            | VizHitAction::SelectAudioLinkDemo(_)
            | VizHitAction::ToggleReactorSubStyle
            | VizHitAction::ToggleSoundstageColorMode => {}
        }
    }
}
