//! Bottom buttons of the dialogs: where they go and which one Enter presses.
use super::*;

const GAP: f32 = 10.0;
const ROW_GAP: f32 = 8.0;
/// Space between the label of a button and its ends, both sides together.
const LABEL_PAD: f32 = 34.0;

/// Places buttons on the bottom edge of a dialog, in reading order and with the default one last.
/// They share a row as long as every label fits, `lead` putting the first one at the left edge.
/// Otherwise the default button gets a row of its own above the others.
pub(in crate::app_ui) fn layout_dialog_buttons(
    widths: &[f32],
    x: f32,
    w: f32,
    bottom: f32,
    h: f32,
    lead: bool,
) -> Vec<RectF> {
    let Some((&default_w, others)) = widths.split_last() else {
        return Vec::new();
    };
    let gaps = |n: usize| GAP * n.saturating_sub(1) as f32;
    let right = x + w;
    if widths.iter().sum::<f32>() + gaps(widths.len()) <= w {
        let mut rects = vec![RectF::default(); widths.len()];
        let mut end = right;
        for (i, &bw) in widths.iter().enumerate().rev() {
            let bx = if lead && i == 0 { x } else { end - bw };
            rects[i] = RectF::new(bx, bottom - h, bw, h);
            end = bx - GAP;
        }
        return rects;
    }
    if others.is_empty() {
        return vec![RectF::new(right - default_w.min(w), bottom - h, default_w.min(w), h)];
    }
    let share = (w - gaps(others.len())) / others.len() as f32;
    let mut rects: Vec<RectF> = if others.iter().all(|&bw| bw <= share) {
        let at = |i: usize| x + i as f32 * (share + GAP);
        (0..others.len()).map(|i| RectF::new(at(i), bottom - h, share, h)).collect()
    } else {
        let row = |i: usize| bottom - h - (others.len() - 1 - i) as f32 * (h + ROW_GAP);
        (0..others.len()).map(|i| RectF::new(x, row(i), w, h)).collect()
    };
    let top = rects.iter().map(|r| r.y).fold(bottom, f32::min);
    rects.push(RectF::new(x, top - ROW_GAP - h, w, h));
    rects
}

/// Height of the rows that `layout_dialog_buttons` makes of these buttons.
pub(in crate::app_ui) fn dialog_buttons_height(widths: &[f32], w: f32, h: f32) -> f32 {
    let rects = layout_dialog_buttons(widths, 0.0, w, 0.0, h, false);
    -rects.iter().map(|r| r.y).fold(0.0, f32::min)
}

/// Width a button needs for its label in the current language.
pub(in crate::app_ui) fn dialog_button_width(
    r: &mut D2DRenderer,
    label: &str,
    size: f32,
    weight: u16,
    min: f32,
) -> f32 {
    let text = i18n::translate_ui_text(label);
    (r.measure_single_line_text_width(&text, size, weight) + LABEL_PAD).ceil().max(min)
}

impl AppUi {
    /// The button Enter presses in the topmost dialog. `None` where a choice has to be made.
    fn dialog_default_action(&self) -> Option<UiAction> {
        if self.close_prompt_open {
            return Some(UiAction::ClosePromptChoose(CloseWindowAction::MinimizeToTray));
        }
        if self.local_folder_modal.is_some() {
            return Some(UiAction::ConfirmLocalFolderPickerModal);
        }
        if self.whats_new_modal.is_some() {
            return Some(UiAction::DismissWhatsNewModal);
        }
        if let Some(update) = &self.update_modal {
            return (!update.downloading).then_some(UiAction::StartAutoUpdateNow);
        }
        if let Some(transfer) = &self.transfer_modal {
            return Some(if transfer.running {
                UiAction::MinimizePlaylistTransferModal
            } else if transfer.done {
                UiAction::ClosePlaylistTransferModal
            } else {
                UiAction::StartPlaylistTransfer
            });
        }
        None
    }

    /// Typed text while a dialog of buttons is open. Only Space still reaches the player.
    pub(in crate::app_ui) fn dialog_char_input(&mut self, ch: char) -> bool {
        let open = self.close_prompt_open
            || self.local_folder_modal.is_some()
            || self.artist_picker_modal.is_some()
            || self.whats_new_modal.is_some()
            || self.update_modal.is_some()
            || self.transfer_modal.is_some();
        // A dialog that comes up by itself must not take the Enter of a search being typed.
        let typing = self.text_input_active();
        if !open || (ch == ' ' && !typing) {
            return false;
        }
        if ch == '\r' && !typing {
            if let Some(action) = self.dialog_default_action() {
                self.execute_action(action);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_buttons_never_overlap_or_leave_the_dialog() {
        for widths in [vec![80.0], vec![80.0, 130.0], vec![150.0, 140.0, 120.0], vec![190.0, 160.0, 130.0]] {
            for w in [200.0, 216.0, 330.0, 470.0, 600.0] {
                let rects = layout_dialog_buttons(&widths, 20.0, w, 500.0, 34.0, true);
                assert_eq!(rects.len(), widths.len());
                for (i, a) in rects.iter().enumerate() {
                    assert!(a.x >= 20.0 - 0.01 && a.right() <= 20.0 + w + 0.01, "{widths:?} {w} {a:?}");
                    assert!(a.bottom() <= 500.0);
                    for b in &rects[i + 1..] {
                        let apart = a.right() <= b.x + 0.01
                            || b.right() <= a.x + 0.01
                            || a.bottom() <= b.y
                            || b.bottom() <= a.y;
                        assert!(apart, "{widths:?} {w}: {a:?} {b:?}");
                    }
                }
                let top = rects.iter().map(|r| r.y).fold(500.0, f32::min);
                assert_eq!(dialog_buttons_height(&widths, w, 34.0), 500.0 - top);
            }
        }
        let row = layout_dialog_buttons(&[80.0, 100.0, 130.0], 0.0, 500.0, 40.0, 34.0, true);
        assert_eq!((row[0].x, row[2].right()), (0.0, 500.0));
        assert!(row[1].right() + GAP == row[2].x);
    }

    #[test]
    fn enter_presses_the_default_button_and_nothing_reaches_the_page() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("dialog_enter");
        let mut ui = AppUi::new(0);
        ui.whats_new_modal = Some(WhatsNewModalState {
            version: "1".into(),
            summary_lines: vec!["a".into()],
            sections: Vec::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
        });
        assert!(ui.on_char_input('l') && !ui.show_lyrics_overlay);
        assert!(ui.whats_new_modal.is_some());
        assert!(ui.on_char_input('\r') && ui.whats_new_modal.is_none());

        ui.settings.close_window_action = CloseWindowAction::Ask;
        ui.request_close_window_from_wm_close();
        assert!(ui.close_prompt_open);
        ui.search_focused = true;
        assert!(ui.on_char_input('x') && ui.search_query.is_empty());
        assert!(ui.on_char_input('\r') && ui.close_prompt_open, "Enter belonged to the search");
        ui.search_focused = false;
        assert!(ui.on_char_input('\r') && !ui.close_prompt_open);
    }
}
