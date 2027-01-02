use super::settings_nav::{SettingsDetailPage as Detail, SettingsSectionId as Section};
use super::settings_widgets::{
    RowKind, SettingsToggleId, SETTINGS_DEPENDENT_ROW_H as DEP_H, SETTINGS_NOTE_ROW_H as NOTE_H,
    SETTINGS_ROW_H as ROW_H,
};
use super::*;

/// Space between two groups of rows.
const GROUP_GAP: f32 = 22.0;
/// Width of the segmented controls at the right end of a row; long translations use all of it.
const SEG_W: f32 = 340.0;

fn link_color() -> Color {
    if Theme::is_light() {
        Color::rgb(0, 113, 227)
    } else {
        Color::rgb(10, 132, 255)
    }
}

fn state_label(on: bool) -> &'static str {
    if on {
        "开启"
    } else {
        "关闭"
    }
}

/// Hands out the rows of a card from the top.
fn row_cursor(cx: f32, mut y: f32, cw: f32) -> impl FnMut(f32) -> RectF {
    move |h| {
        let row = RectF::new(cx, y, cw, h);
        y += h;
        row
    }
}

fn group_height(header: &str, card_h: f32, footer_h: f32) -> f32 {
    let header_h = if header.is_empty() { 0.0 } else { 27.0 };
    let footer_h = if footer_h > 0.0 { footer_h + 6.0 } else { 0.0 };
    header_h + card_h + footer_h + GROUP_GAP
}

fn on_screen(y: f32, h: f32, view_h: f32) -> bool {
    settings_widgets::near_view(y, h, view_h)
}

/// Account part of a source: name and state, buttons, and the sign-in code while one is shown.
struct AccountCard {
    title: &'static str,
    badge: Option<(String, bool)>,
    status: String,
    status_color: Color,
    detail: Option<(String, Color)>,
    buttons: Vec<(&'static str, Option<Color>, UiAction)>,
    qr: Option<AccountQr>,
}

struct AccountQr {
    title: &'static str,
    status: String,
    status_color: Color,
    note: &'static str,
    code: QrImage,
    refresh: UiAction,
    close: UiAction,
}

enum QrImage {
    Modules(usize, Vec<bool>),
    Artwork(Option<String>),
}

/// Colour sample in front of a name on a button: its radius, and where the name starts behind it.
const SWATCH_R: f32 = 6.5;
const SWATCH_LABEL_X: f32 = SWATCH_R * 2.0 + 6.0;
const PRESET_GAP: f32 = 8.0;
const PRESET_ROW_STEP: f32 = 28.0 + PRESET_GAP;

/// Centres a colour sample and the name behind it on `button` as one group. Returns the middle of
/// the sample and the place of the name.
fn swatch_and_label(button: RectF, name_w: f32) -> (f32, RectF) {
    let name_w = name_w.min(button.w - 12.0 - SWATCH_LABEL_X).max(1.0);
    let x = button.x + (button.w - SWATCH_LABEL_X - name_w) * 0.5;
    (x + SWATCH_R, RectF::new(x + SWATCH_LABEL_X, button.y, name_w + 1.0, button.h))
}

impl AppUi {
    pub(in crate::app_ui) fn draw_settings_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let cw = w.min(700.0);
        let trans_t = self.settings_nav.subpage_trans_spring.value.clamp(0.0, 1.0);
        let slide_dx = if trans_t >= 0.998 || self.settings.reduce_motion {
            0.0
        } else {
            (1.0 - trans_t) * 20.0 * self.settings_nav.subpage_trans_dir
        };
        let cx = x0 + ((w - cw) * 0.5).max(0.0) + slide_dx;
        let view_h = if self.settings_window_view && self.settings_locating {
            f32::MAX
        } else {
            r.logical_height()
        };
        self.token_box_rect = RectF::default();
        self.nas_editor.field_rects = [RectF::default(); 3];
        self.custom_source_ui.dl_custom_quality_box_rect = RectF::default();
        self.apple_park_preview_rect = RectF::default();

        if let Some(subpage) = self.settings_nav.active_subpage {
            self.draw_settings_subpage(r, subpage, cx, y, cw, view_h)
        } else {
            self.draw_settings_home(r, cx, y, cw, view_h)
        }
    }

    fn draw_settings_home(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        if y + 40.0 >= -40.0 && y <= view_h + 40.0 {
            r.draw_text(
                "设置",
                RectF::new(cx + 4.0, y, cw - 8.0, 36.0),
                24.0,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
        }
        y += 42.0;
        y = self.draw_settings_home_backend_card(r, cx, y, cw, view_h);
        y = self.draw_settings_home_category_grid(r, cx, y, cw, view_h);
        y + 12.0
    }

    fn draw_settings_subpage(
        &mut self,
        r: &mut D2DRenderer,
        subpage: Section,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let detail = self.settings_nav.active_detail;
        if !self.settings_window_view {
            y = self.draw_settings_subpage_header(r, subpage, cx, y, cw, view_h);
        } else if subpage == Section::Sources && detail.is_none() {
            y = self.draw_settings_home_backend_card(r, cx, y, cw, view_h);
        }
        let draw = match (detail, subpage) {
            (Some(Detail::Hotkeys), _) => Self::draw_settings_hotkeys,
            (Some(Detail::Proxy), _) => Self::draw_settings_proxy,
            (Some(Detail::BiliPlayback), _) => Self::draw_settings_bili_playback,
            (Some(Detail::Diagnostics), _) => Self::draw_settings_diagnostics,
            (Some(Detail::CustomSources), _) => Self::draw_custom_sources_section,
            (Some(Detail::SpatialAudio), _) => Self::draw_settings_spatial_audio,
            (Some(Detail::CustomColors), _) => Self::draw_settings_custom_colors,
            (Some(Detail::AppBackground), _) => Self::draw_settings_app_background,
            (Some(Detail::Material), _) => Self::draw_settings_material,
            (Some(Detail::Typography), _) => Self::draw_settings_typography,
            (Some(Detail::Motion), _) => Self::draw_settings_lyrics_motion,
            (Some(Detail::QualityBadge), _) => Self::draw_settings_quality_badge,
            (Some(Detail::DesktopLyrics), _) => Self::draw_settings_desktop_lyrics,
            (Some(Detail::Cache), _) => Self::draw_settings_cache,
            (Some(Detail::RefreshRates), _) => Self::draw_settings_refresh_rates,
            (Some(Detail::Plugins), _) => Self::draw_settings_subpage_plugins,
            (Some(Detail::Supporters), _) => Self::draw_settings_supporters,
            (None, Section::General) => Self::draw_settings_subpage_general,
            (None, Section::Sources) => Self::draw_settings_subpage_sources,
            (None, Section::Audio) => Self::draw_settings_subpage_audio,
            (None, Section::Library) => Self::draw_settings_subpage_library,
            (None, Section::Appearance) => Self::draw_settings_subpage_appearance,
            (None, Section::Lyrics) => Self::draw_settings_subpage_lyrics,
            (None, Section::Advanced) => Self::draw_settings_subpage_advanced,
            (None, Section::About) => Self::draw_settings_subpage_about,
        };
        draw(self, r, cx, y, cw, view_h)
    }

    fn draw_settings_subpage_general(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let h = 54.0 * 2.0;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            let languages: [(&str, bool, UiAction); 6] = std::array::from_fn(|index| {
                let language = AppLanguage::ALL[index];
                (
                    if language == AppLanguage::Auto {
                        "跟随系统"
                    } else {
                        language.autonym()
                    },
                    self.settings.language == language,
                    UiAction::SetAppLanguage(language),
                )
            });
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::First,
                "界面语言",
                560.0,
                languages,
            );
            let close = self.settings.close_window_action;
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "关闭主窗口",
                SEG_W,
                [
                    ("每次询问", CloseWindowAction::Ask),
                    ("最小化到托盘", CloseWindowAction::MinimizeToTray),
                    ("直接退出", CloseWindowAction::Exit),
                ]
                .map(|(label, v)| (label, close == v, UiAction::SetCloseWindowAction(v))),
            );
        }
        y += group_height("", h, 0.0);

        let auto_check = self.settings.auto_check_updates;
        let update_channel = self.settings.update_channel;
        let h = ROW_H + 54.0 + if auto_check { DEP_H } else { 0.0 };
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::UpdaterAutoCheck,
                "启动时自动检查更新",
                "",
                auto_check,
                UiAction::ToggleAutoCheckUpdates,
            );
            if auto_check {
                self.draw_settings_toggle_row(
                    r,
                    next(DEP_H),
                    RowKind::Dependent,
                    SettingsToggleId::UpdaterAutoDownload,
                    "自动下载更新，下次启动时安装",
                    "",
                    self.settings.auto_download_silent_install,
                    UiAction::ToggleAutoDownloadSilentInstall,
                );
            }
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "更新通道",
                260.0,
                [
                    ("稳定版", updater::UpdateChannel::Stable),
                    ("抢鲜体验", updater::UpdateChannel::Prerelease),
                ]
                .map(|(label, ch)| (label, update_channel == ch, UiAction::SetUpdateChannel(ch))),
            );
        }
        y += group_height("", h, 0.0);

        let h = ROW_H * 2.0;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            self.draw_settings_entry_row(
                r,
                next(ROW_H),
                RowKind::First,
                Detail::Hotkeys,
                state_label(self.settings.global_hotkeys_enabled),
            );
            let proxy = match (
                self.settings.playback_proxy_enabled,
                self.settings.update_proxy_enabled,
            ) {
                (false, false) => "未使用",
                (true, false) => "仅播放",
                (false, true) => "仅更新",
                (true, true) => "播放和更新",
            };
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::Proxy, proxy);
        }
        y + group_height("", h, 0.0)
    }

    fn draw_settings_hotkeys(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let on = self.settings.global_hotkeys_enabled;
        let top_h = NOTE_H;
        let mut cy = Self::draw_settings_card(r, cx, y, cw, "", top_h);
        self.draw_settings_toggle_row(
            r,
            RectF::new(cx, cy, cw, NOTE_H),
            RowKind::First,
            SettingsToggleId::AudioGlobalHotkeys,
            "全局媒体快捷键",
            "在其他应用中也可控制播放",
            on,
            UiAction::ToggleGlobalHotkeys,
        );
        cy = y + top_h + GROUP_GAP;
        if !on {
            return cy;
        }

        let ca_mask = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT;
        let cas_mask = HOTKEY_MOD_CONTROL | HOTKEY_MOD_ALT | HOTKEY_MOD_SHIFT;
        let layer = if self.global_hotkey_editor_layer == cas_mask {
            cas_mask
        } else {
            ca_mask
        };
        let selected = self.selected_global_hotkey;
        let recording = self.recording_global_hotkey;
        let top_guard = self.settings_top_guard_y();
        let accent = Theme::accent();

        // 1. Interactive 4-row Visual Keyboard + Modifier Layer Segmented Switcher
        let kb_pad_x = 12.0f32;
        let kb_pad_y = 12.0f32;
        let key_h = 40.0f32;
        let key_gap = 4.0f32;
        let seg_gap_top = 12.0f32;
        let seg_h = 28.0f32;
        let kb_card_h = kb_pad_y * 2.0 + key_h * 4.0 + key_gap * 3.0 + seg_gap_top + seg_h;
        let kb_card_r = RectF::new(cx, cy, cw, kb_card_h);
        r.fill_rounded_rect(kb_card_r, 14.0, Theme::card_surface());
        r.stroke_rounded_rect_inset(kb_card_r, 14.0, Theme::card_border(), 1.0);

        // Build lookup for keys bound on the currently viewed modifier layer
        let mut layer_bindings: Vec<(u16, GlobalHotkeySlot, bool)> = Vec::new();
        for slot in GlobalHotkeySlot::ALL {
            let b = self.settings.global_hotkey_for(slot);
            if b.is_bound() && b.modifiers == layer {
                layer_bindings.push((b.vk, slot, self.settings.is_global_hotkey_slot_enabled(slot)));
            }
        }

        // Exact 4-row layout matching reference visual keyboard: (label, weight, vk_or_mod)
        // `vk == 0` marks non-bindable visual keys (Win/Menu/Fn); modifier bit in negative range handled via `mod_mask`.
        #[derive(Clone, Copy)]
        struct VKey {
            label: &'static str,
            w: f32,
            vk: u16,
            mod_bit: u32,
        }
        const fn k(label: &'static str, w: f32, vk: u16) -> VKey {
            VKey { label, w, vk, mod_bit: 0 }
        }
        const fn km(label: &'static str, w: f32, mod_bit: u32) -> VKey {
            VKey { label, w, vk: 0, mod_bit }
        }
        let rows: [&[VKey]; 4] = [
            &[
                k("Tab", 1.45, 0x09), k("Q", 1.0, b'Q' as u16), k("W", 1.0, b'W' as u16),
                k("E", 1.0, b'E' as u16), k("R", 1.0, b'R' as u16), k("T", 1.0, b'T' as u16),
                k("Y", 1.0, b'Y' as u16), k("U", 1.0, b'U' as u16), k("I", 1.0, b'I' as u16),
                k("O", 1.0, b'O' as u16), k("P", 1.0, b'P' as u16), k("[", 1.0, 0xDB),
                k("]", 1.0, 0xDD), k("\\", 1.45, 0xDC),
            ],
            &[
                k("Caps", 1.75, 0), k("A", 1.0, b'A' as u16), k("S", 1.0, b'S' as u16),
                k("D", 1.0, b'D' as u16), k("F", 1.0, b'F' as u16), k("G", 1.0, b'G' as u16),
                k("H", 1.0, b'H' as u16), k("J", 1.0, b'J' as u16), k("K", 1.0, b'K' as u16),
                k("L", 1.0, b'L' as u16), k(";", 1.0, 0xBA), k("'", 1.0, 0xDE),
                k("Enter", 2.15, 0x0D),
            ],
            &[
                km("Shift", 2.15, HOTKEY_MOD_SHIFT), k("Z", 1.0, b'Z' as u16), k("X", 1.0, b'X' as u16),
                k("C", 1.0, b'C' as u16), k("V", 1.0, b'V' as u16), k("B", 1.0, b'B' as u16),
                k("N", 1.0, b'N' as u16), k("M", 1.0, b'M' as u16), k(",", 1.0, 0xBC),
                k(".", 1.0, 0xBE), k("/", 1.0, 0xBF), k("Fn", 0.92, 0),
                k("↑", 0.98, 0x26), k("Del", 0.92, 0x2E),
            ],
            &[
                km("Ctrl", 1.32, HOTKEY_MOD_CONTROL), km("Win", 1.15, HOTKEY_MOD_WIN),
                km("Alt", 1.15, HOTKEY_MOD_ALT), k("Space", 5.55, 0x20),
                km("Alt", 1.10, HOTKEY_MOD_ALT), k("Menu", 0.98, 0),
                k("←", 0.95, 0x25), k("↓", 0.95, 0x28), k("→", 0.95, 0x27),
            ],
        ];

        let avail_w = (cw - kb_pad_x * 2.0).max(200.0);
        for (ri, row_keys) in rows.iter().enumerate() {
            let total_weight: f32 = row_keys.iter().map(|kk| kk.w).sum();
            let total_gaps = key_gap * (row_keys.len().saturating_sub(1) as f32);
            let unit_w = ((avail_w - total_gaps) / total_weight).max(12.0);
            let ky = cy + kb_pad_y + (ri as f32) * (key_h + key_gap);
            let mut kx = cx + kb_pad_x;
            for (ki, key) in row_keys.iter().enumerate() {
                let kw = if ki + 1 == row_keys.len() {
                    (cx + cw - kb_pad_x - kx).max(16.0)
                } else {
                    unit_w * key.w
                };
                let kr = RectF::new(kx, ky, kw, key_h);
                let bound = if key.vk != 0 {
                    layer_bindings.iter().find(|(bvk, _, _)| *bvk == key.vk).copied()
                } else {
                    None
                };
                let is_mod_active = key.mod_bit != 0 && (layer & key.mod_bit) != 0;
                let is_selected_key = bound.is_some_and(|(_, s, _)| s == selected);
                let is_hov = self.mouse_pos.1 >= top_guard && kr.contains(self.mouse_pos.0, self.mouse_pos.1);

                let (bg, border, fg, sub_fg) = if let Some((_, _slot, slot_on)) = bound {
                    if is_selected_key {
                        let fill = if is_light {
                            accent.with_alpha(0.18)
                        } else {
                            Color::rgba(204, 186, 152, 0.34)
                        };
                        (
                            fill,
                            if is_light { accent } else { Color::rgba(255, 255, 255, 0.90) },
                            Theme::text_primary(),
                            Theme::text_primary().with_alpha(0.88),
                        )
                    } else if !slot_on {
                        let fill = if is_light {
                            Color::rgba(190, 145, 70, 0.14)
                        } else {
                            Color::rgba(148, 112, 48, 0.28)
                        };
                        (
                            fill,
                            Color::rgba(196, 152, 74, if is_light { 0.40 } else { 0.34 }),
                            if is_light { Color::rgb(138, 96, 28) } else { Color::rgba(235, 200, 128, 0.85) },
                            if is_light { Color::rgb(138, 96, 28) } else { Color::rgba(235, 200, 128, 0.72) },
                        )
                    } else {
                        let fill = if is_light {
                            Color::rgba(120, 120, 130, if is_hov { 0.22 } else { 0.16 })
                        } else {
                            Color::rgba(214, 198, 166, if is_hov { 0.34 } else { 0.25 })
                        };
                        (
                            fill,
                            Theme::ink(if is_hov { 0.28 } else { 0.16 }),
                            Theme::text_primary(),
                            Theme::text_primary().with_alpha(0.80),
                        )
                    }
                } else if is_mod_active {
                    (
                        Theme::ink(if is_light { 0.14 } else { 0.20 }),
                        Theme::ink(0.18),
                        Theme::text_primary(),
                        Theme::text_muted(),
                    )
                } else {
                    (
                        Theme::ink(if is_hov && key.vk != 0 { 0.10 } else if is_light { 0.045 } else { 0.055 }),
                        Theme::ink(if is_hov && key.vk != 0 { 0.20 } else { 0.09 }),
                        if key.vk != 0 { Theme::text_primary().with_alpha(0.86) } else { Theme::text_muted() },
                        Theme::text_muted(),
                    )
                };

                r.fill_rounded_rect(kr, 7.0, bg);
                if !is_light || is_selected_key || bound.is_some() {
                    r.stroke_rounded_rect_inset(kr, 7.0, border, if is_selected_key { 1.6 } else { 0.8 });
                }

                if let Some((_, slot, _)) = bound {
                    let top_r = RectF::new(kr.x + 1.0, kr.y + 4.0, kr.w - 2.0, 16.0);
                    let bot_r = RectF::new(kr.x + 1.0, kr.y + 20.0, kr.w - 2.0, 15.0);
                    r.draw_text(key.label, top_r, 11.2, 600, fg, TextAlign::Center, true, false);
                    r.draw_text(slot.short_label(), bot_r, 9.2, 500, sub_fg, TextAlign::Center, true, false);
                } else {
                    r.draw_text(key.label, kr, 11.2, 500, fg, TextAlign::Center, true, false);
                }

                if key.vk != 0 {
                    let action = if let Some(rec_slot) = recording {
                        UiAction::BindGlobalHotkeyFromKey {
                            slot: rec_slot,
                            modifiers: layer,
                            vk: key.vk,
                        }
                    } else if let Some((_, bound_slot, _)) = bound {
                        if bound_slot == selected {
                            UiAction::StartRecordGlobalHotkey(bound_slot)
                        } else {
                            UiAction::SelectGlobalHotkeySlot(bound_slot)
                        }
                    } else {
                        UiAction::BindGlobalHotkeyFromKey {
                            slot: selected,
                            modifiers: layer,
                            vk: key.vk,
                        }
                    };
                    self.hit_regions.push(HitRegion { rect: kr, action });
                }
                kx += kw + key_gap;
            }
        }

        // Modifier Layer Segmented Control (`Ctrl + Alt` | `Ctrl + Alt + Shift`)
        let seg_y = cy + kb_pad_y + key_h * 4.0 + key_gap * 3.0 + seg_gap_top;
        let seg_w = 248.0f32.min((cw - 24.0).max(180.0));
        let seg_r = RectF::new(cx + (cw - seg_w) * 0.5, seg_y, seg_w, seg_h);
        r.fill_rounded_rect(seg_r, seg_h * 0.5, Theme::ink(0.08));
        let half_w = seg_w * 0.5;
        for (i, (mask, lbl)) in [(ca_mask, "Ctrl + Alt"), (cas_mask, "Ctrl + Alt + Shift")].iter().enumerate() {
            let item_r = RectF::new(seg_r.x + (i as f32) * half_w + 2.0, seg_r.y + 2.0, half_w - 4.0, seg_h - 4.0);
            let active = layer == *mask;
            if active {
                r.fill_rounded_rect(
                    item_r,
                    (seg_h - 4.0) * 0.5,
                    if is_light { Color::rgb(255, 255, 255) } else { Theme::ink(0.20) },
                );
            }
            r.draw_text(
                lbl,
                item_r,
                11.0,
                if active { 600 } else { 500 },
                if active { Theme::text_primary() } else { Theme::text_muted() },
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: item_r,
                action: UiAction::SetGlobalHotkeyEditorLayer(*mask),
            });
        }
        cy += kb_card_h + GROUP_GAP;

        // 2. Selected Shortcut Inspector Bar
        let sel_h = 52.0f32;
        let sel_r = RectF::new(cx, cy, cw, sel_h);
        r.fill_rounded_rect(sel_r, 12.0, Theme::card_surface());
        r.stroke_rounded_rect_inset(sel_r, 12.0, Theme::card_border(), 1.0);

        let sel_binding = self.settings.global_hotkey_for(selected);
        let sel_enabled = self.settings.is_global_hotkey_slot_enabled(selected);
        let sel_recording = recording == Some(selected);
        let sel_lbl_txt = i18n::translate_ui_text(selected.label());
        let sel_lbl_w = r.measure_single_line_text_width(&sel_lbl_txt, 13.0, 600).clamp(64.0, 148.0);
        r.draw_text(
            selected.label(),
            RectF::new(cx + 16.0, cy, sel_lbl_w + 4.0, sel_h),
            13.0,
            600,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        let chip_start_x = cx + 26.0 + sel_lbl_w;
        if sel_recording {
            r.draw_text(
                "按下组合键…",
                RectF::new(chip_start_x, cy, 140.0, sel_h),
                12.0,
                500,
                accent,
                TextAlign::Left,
                true,
                false,
            );
        } else if !sel_binding.is_bound() {
            r.draw_text(
                "未设置",
                RectF::new(chip_start_x, cy, 120.0, sel_h),
                12.0,
                400,
                Theme::text_muted(),
                TextAlign::Left,
                true,
                false,
            );
        } else {
            let parts = sel_binding.display_parts();
            let mut px = chip_start_x;
            for part in &parts {
                let pw = (r.measure_single_line_text_width(part, 11.2, 500) + 14.0).max(26.0);
                let pr = RectF::new(px, cy + (sel_h - 24.0) * 0.5, pw, 24.0);
                r.fill_rounded_rect(pr, 6.0, Theme::ink(if is_light { 0.08 } else { 0.13 }));
                if !is_light {
                    r.stroke_rounded_rect_inset(pr, 6.0, Theme::ink(0.14), 0.75);
                }
                r.draw_mono_text(
                    part,
                    pr,
                    11.2,
                    500,
                    if sel_enabled { Theme::text_primary() } else { Theme::text_muted() },
                    TextAlign::Center,
                    true,
                );
                px += pw + 5.0;
            }
        }

        // Right-side controls: Clear (when bound) + Record/Cancel + Per-slot Enable Toggle
        let toggle_row = RectF::new(cx + cw - 72.0, cy, 72.0, sel_h);
        self.draw_ipad_switch(
            r,
            toggle_row,
            SettingsToggleId::AudioGlobalHotkeySlot,
            sel_enabled,
            0.0,
        );
        self.hit_regions.push(HitRegion {
            rect: RectF::new(cx + cw - 66.0, cy + 8.0, 56.0, sel_h - 16.0),
            action: UiAction::ToggleGlobalHotkeySlotEnabled(selected),
        });

        let rec_lbl = if sel_recording { "取消录制" } else { "重新录制" };
        let rec_w = Self::settings_button_width(r, rec_lbl);
        let rec_r = RectF::new(cx + cw - 74.0 - rec_w, cy + (sel_h - 28.0) * 0.5, rec_w, 28.0);
        self.draw_ipad_pill_btn(
            r,
            rec_r,
            rec_lbl,
            if sel_recording { Some(accent) } else { None },
            false,
            Some(UiAction::StartRecordGlobalHotkey(selected)),
        );

        if sel_binding.is_bound() && !sel_recording {
            let clr_w = Self::settings_button_width(r, "清除");
            let clr_r = RectF::new(rec_r.x - 8.0 - clr_w, cy + (sel_h - 28.0) * 0.5, clr_w, 28.0);
            self.draw_ipad_pill_btn(
                r,
                clr_r,
                "清除",
                None,
                false,
                Some(UiAction::ClearGlobalHotkey(selected)),
            );
        }
        cy += sel_h + GROUP_GAP;

        // 3. Two-column "全部快捷键" Grid + Footer Reset Row
        r.draw_text(
            "全部快捷键",
            RectF::new(cx + 6.0, cy, cw - 12.0, 22.0),
            12.2,
            600,
            Theme::text_muted(),
            TextAlign::Left,
            true,
            false,
        );
        cy += 26.0;

        let cols = 2usize;
        let gutter = 10.0f32;
        let cell_w = ((cw - gutter) / (cols as f32)).max(160.0);
        let cell_h = 42.0f32;
        let row_gap = 6.0f32;
        let row_count = GlobalHotkeySlot::ALL.len().div_ceil(cols);
        for (idx, &slot) in GlobalHotkeySlot::ALL.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let cell_x = cx + (col as f32) * (cell_w + gutter);
            let cell_y = cy + (row as f32) * (cell_h + row_gap);
            let cell_r = RectF::new(cell_x, cell_y, cell_w, cell_h);

            let is_sel = slot == selected;
            let is_hov = self.mouse_pos.1 >= top_guard && cell_r.contains(self.mouse_pos.0, self.mouse_pos.1);
            let slot_on = self.settings.is_global_hotkey_slot_enabled(slot);
            let has_conflict = self.global_hotkey_conflicts[slot.index()];
            let is_compat = !has_conflict && self.global_hotkey_fallback_active[slot.index()];
            let binding = self.settings.global_hotkey_for(slot);

            let cell_bg = if is_sel {
                if is_light {
                    Color::rgba(0, 0, 0, 0.09)
                } else {
                    Color::rgba(255, 255, 255, 0.14)
                }
            } else if is_hov {
                Theme::ink(0.065)
            } else {
                Color::rgba(0, 0, 0, 0.0)
            };
            if cell_bg.a > 0.001 {
                r.fill_rounded_rect(cell_r, 9.0, cell_bg);
            }
            if is_sel && !is_light {
                r.stroke_rounded_rect_inset(cell_r, 9.0, Theme::ink(0.18), 0.9);
            }

            let label_txt = i18n::translate_ui_text(slot.label());
            let mut label_w = r.measure_single_line_text_width(&label_txt, 12.2, if is_sel { 600 } else { 500 });
            let max_lbl_w = (cell_w * 0.52).max(76.0);
            if label_w > max_lbl_w {
                label_w = max_lbl_w;
            }
            r.draw_text(
                slot.label(),
                RectF::new(cell_x + 12.0, cell_y, label_w + 4.0, cell_h),
                12.2,
                if is_sel { 600 } else { 500 },
                if slot_on { Theme::text_primary() } else { Theme::text_muted() },
                TextAlign::Left,
                true,
                false,
            );

            // Status marker next to label (`⊘` muted, amber dot conflict, green dot compat)
            let badge_x = cell_x + 18.0 + label_w;
            let badge_cy = cell_y + cell_h * 0.5;
            if !slot_on {
                r.stroke_circle(badge_x + 5.0, badge_cy, 5.2, Theme::text_muted(), 1.15);
                r.draw_line(
                    badge_x + 1.5,
                    badge_cy + 3.5,
                    badge_x + 8.5,
                    badge_cy - 3.5,
                    Theme::text_muted(),
                    1.15,
                );
            } else if has_conflict {
                r.fill_circle(badge_x + 4.0, badge_cy, 3.6, Theme::signal_amber());
            } else if is_compat {
                r.fill_circle(badge_x + 4.0, badge_cy, 3.6, Theme::signal_green());
            }

            // Right-aligned keycap chips
            if recording == Some(slot) {
                r.draw_text(
                    "录制中…",
                    RectF::new(cell_r.right() - 82.0, cell_y, 70.0, cell_h),
                    11.2,
                    500,
                    accent,
                    TextAlign::Right,
                    true,
                    false,
                );
            } else if !binding.is_bound() {
                r.draw_text(
                    "未设置",
                    RectF::new(cell_r.right() - 74.0, cell_y, 62.0, cell_h),
                    11.2,
                    400,
                    Theme::text_muted(),
                    TextAlign::Right,
                    true,
                    false,
                );
            } else {
                let parts = binding.display_parts();
                let mut chip_widths: Vec<f32> = Vec::with_capacity(parts.len());
                let mut total_w = 0.0f32;
                for p in &parts {
                    let w = (r.measure_single_line_text_width(p, 10.6, 500) + 10.0).max(20.0);
                    chip_widths.push(w);
                    total_w += w;
                }
                total_w += 3.0 * (parts.len().saturating_sub(1) as f32);
                let mut px = cell_r.right() - 10.0 - total_w;
                for (p, pw) in parts.iter().zip(chip_widths.iter()) {
                    let pr = RectF::new(px, cell_y + (cell_h - 21.0) * 0.5, *pw, 21.0);
                    let chip_bg = if is_light && is_sel {
                        Color::rgba(255, 255, 255, 0.76)
                    } else {
                        Theme::ink(if is_light { 0.08 } else { 0.12 })
                    };
                    r.fill_rounded_rect(pr, 5.0, chip_bg);
                    if !is_light {
                        r.stroke_rounded_rect_inset(pr, 5.0, Theme::ink(0.14), 0.6);
                    }
                    r.draw_mono_text(
                        p,
                        pr,
                        10.6,
                        500,
                        if slot_on { Theme::text_primary() } else { Theme::text_muted() },
                        TextAlign::Center,
                        true,
                    );
                    px += *pw + 3.0;
                }
            }

            let action = if is_sel {
                UiAction::StartRecordGlobalHotkey(slot)
            } else {
                UiAction::SelectGlobalHotkeySlot(slot)
            };
            self.hit_regions.push(HitRegion {
                rect: cell_r,
                action,
            });
        }
        cy += (row_count as f32) * (cell_h + row_gap) + 8.0;

        // Status hint + Reset footer row
        let any_conflict = self.global_hotkey_conflicts.iter().any(|&c| c);
        let any_compat = !any_conflict && self.global_hotkey_fallback_active.iter().any(|&c| c);
        if any_conflict || any_compat {
            let hint_txt = if any_conflict {
                "部分快捷键已被其他程序占用，请更换"
            } else {
                "部分快捷键以兼容模式生效"
            };
            r.draw_text(
                hint_txt,
                RectF::new(cx + 6.0, cy, cw - 12.0, 22.0),
                11.4,
                500,
                if any_conflict { Theme::signal_amber() } else { Theme::signal_green() },
                TextAlign::Left,
                true,
                false,
            );
            cy += 24.0;
        }

        Self::draw_ipad_divider(r, cx, cw, cy);
        cy += 6.0;
        r.draw_text(
            "恢复默认快捷键",
            RectF::new(cx + 6.0, cy, (cw - 120.0).max(120.0), 34.0),
            12.5,
            500,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let rst_w = Self::settings_button_width(r, "恢复");
        self.draw_ipad_pill_btn(
            r,
            RectF::new(cx + cw - 6.0 - rst_w, cy + 3.0, rst_w, 28.0),
            "恢复",
            None,
            false,
            Some(UiAction::ResetGlobalHotkeys),
        );
        cy + 44.0
    }

    /// The row's value; empty while it is being edited, as the field is then drawn over it.
    fn proxy_row_value(&self, target: NetworkProxyTarget, saved: &str) -> String {
        if self.network_proxy_editor.as_ref().is_some_and(|(t, _)| *t == target) {
            String::new()
        } else if saved.is_empty() {
            "HTTP 或 HTTPS 地址".to_string()
        } else {
            saved.to_string()
        }
    }

    fn draw_proxy_editor(&mut self, r: &mut D2DRenderer, row: RectF, target: NetworkProxyTarget) {
        if !self.network_proxy_editor.as_ref().is_some_and(|(t, _)| *t == target) {
            return;
        }
        let w = (row.w * 0.48).min(300.0);
        let field = RectF::new(row.right() - 18.0 - w, row.y + 8.0, w, row.h - 16.0);
        self.draw_settings_field_box(r, field, true);
        self.draw_focused_text_field(
            r,
            TextFieldId::Proxy(target),
            field.inset(9.0, 0.0),
            FieldTextStyle {
                size: 13.0,
                weight: 400,
                color: Theme::text_primary(),
                accent: Theme::accent(),
                mono: false,
            },
        );
    }

    fn draw_settings_proxy(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let h = (ROW_H + DEP_H) * 2.0;
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
        self.draw_settings_toggle_row(
            r,
            next(ROW_H),
            RowKind::First,
            SettingsToggleId::PlaybackProxy,
            "播放代理服务器",
            "",
            self.settings.playback_proxy_enabled,
            UiAction::TogglePlaybackProxy,
        );
        self.draw_proxy_address_row(
            r,
            next(DEP_H),
            "播放代理地址",
            NetworkProxyTarget::Playback,
        );
        self.draw_settings_toggle_row(
            r,
            next(ROW_H),
            RowKind::Next,
            SettingsToggleId::UpdateProxy,
            "检查更新使用代理",
            "",
            self.settings.update_proxy_enabled,
            UiAction::ToggleUpdateProxy,
        );
        self.draw_proxy_address_row(
            r,
            next(DEP_H),
            "更新代理地址",
            NetworkProxyTarget::Updates,
        );
        let footer = "播放代理用于在线音乐，更新代理用于检查和下载更新。";
        let footer_h = Self::settings_footer_height(r, footer, cw);
        Self::draw_ipad_section_footer(r, cx, y + h, cw, footer, footer_h);
        y + group_height("", h, footer_h)
    }

    /// Stays reachable while the switch above it is off, because turning that on needs an address.
    fn draw_proxy_address_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        title: &str,
        target: NetworkProxyTarget,
    ) {
        if self.mouse_pos.1 >= self.settings_top_guard_y()
            && row.contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            r.fill_rounded_rect(row.inset(4.0, 4.0), 12.0, Theme::row_hover());
        }
        Self::draw_settings_row(r, row, RowKind::Dependent, title);
        let saved = match target {
            NetworkProxyTarget::Playback => &self.settings.playback_proxy_url,
            NetworkProxyTarget::Updates => &self.settings.update_proxy_url,
        };
        let value = self.proxy_row_value(target, saved);
        let w = (row.w * 0.48).min(300.0);
        r.draw_text(
            &value,
            RectF::new(row.right() - 18.0 - w, row.y, w, row.h),
            13.0,
            400,
            if saved.is_empty() {
                Self::settings_note_color()
            } else {
                link_color()
            },
            TextAlign::Right,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: row,
            action: UiAction::FocusNetworkProxyUrl(target),
        });
        self.draw_proxy_editor(r, row, target);
    }

    fn account_buttons_layout(
        r: &mut D2DRenderer,
        cw: f32,
        buttons: &[(&'static str, Option<Color>, UiAction)],
    ) -> (Vec<RectF>, f32) {
        let max_w = (cw - 36.0).max(200.0);
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let rects = buttons
            .iter()
            .map(|(label, ..)| {
                let w = Self::settings_button_width(r, label).min(max_w);
                if x > 0.0 && x + w > max_w {
                    x = 0.0;
                    y += 36.0;
                }
                let rect = RectF::new(x, y, w, 28.0);
                x += w + 8.0;
                rect
            })
            .collect();
        (rects, y + 28.0)
    }

    fn inline_qr_side(cw: f32) -> f32 {
        (cw - 218.0).clamp(156.0, 212.0)
    }

    fn draw_qr_plate(r: &mut D2DRenderer, qr_box: RectF, radius: f32, code: &QrImage, _overlap: f32) {
        r.fill_rounded_rect(qr_box, radius, Color::rgb(255, 255, 255));
        match code {
            QrImage::Modules(width, modules) if *width > 0 && modules.len() == width * width => {
                // Enforce ISO 18004 4-module quiet zone around the QR matrix and merge horizontal
                // dark runs with tiny vertical seam guard (+0.08 DIP) so enlarged QR codes have
                // zero subpixel hairlines without bloating bar widths.
                let w = *width;
                let cell = qr_box.w / (w as f32 + 8.0);
                let quiet = cell * 4.0;
                let ink = Color::rgb(12, 14, 18);
                for y in 0..w {
                    let row = &modules[y * w..(y + 1) * w];
                    let ry = qr_box.y + quiet + y as f32 * cell;
                    let rh = cell + 0.08;
                    let mut x = 0;
                    while x < w {
                        if !row[x] {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < w && row[x] {
                            x += 1;
                        }
                        let rx = qr_box.x + quiet + start as f32 * cell;
                        let rw = (x - start) as f32 * cell + 0.06;
                        r.fill_rect(RectF::new(rx, ry, rw, rh), ink);
                    }
                }
            }
            QrImage::Artwork(Some(key)) => {
                let inset = (qr_box.w * 0.045).clamp(8.0, 18.0);
                let _ = r.draw_rounded_artwork(key, true, qr_box.inset(inset, inset), 6.0, 1.0);
            }
            _ => {}
        }
    }

    pub(in crate::app_ui) fn draw_qr_zoom_modal(&mut self, r: &mut D2DRenderer, win_rect: RectF) {
        let Some(qr) = self.settings_account_card().and_then(|c| c.qr) else {
            self.qr_zoom_open = false;
            return;
        };
        let is_light = Theme::is_light();
        r.fill_rect(win_rect, Theme::scrim(0.72));
        self.hit_regions.push(HitRegion {
            rect: win_rect,
            action: UiAction::CloseQrZoomModal,
        });

        let qr_side = (win_rect.w - 112.0)
            .min(win_rect.h - 230.0)
            .clamp(220.0, 400.0);
        let mw = qr_side + 56.0;
        let mh = (24.0 + 28.0 + 14.0 + qr_side + 16.0 + 24.0 + 20.0 + 16.0 + 30.0 + 24.0)
            .min((win_rect.h - 28.0).max(320.0));
        let modal = RectF::new(
            win_rect.center_x() - mw * 0.5,
            win_rect.center_y() - mh * 0.5,
            mw,
            mh,
        );
        let card_bg = if is_light {
            Color::rgb(248, 248, 250)
        } else {
            Color::rgb(30, 32, 38)
        };
        let rim = if is_light {
            Color::rgba(0, 0, 0, 0.08)
        } else {
            Color::rgba(255, 255, 255, 0.12)
        };
        r.fill_rounded_rect(modal, 24.0, card_bg);
        r.stroke_rounded_rect(modal, 24.0, rim, 1.0);
        self.hit_regions.push(HitRegion {
            rect: modal,
            action: UiAction::SwallowClick,
        });

        r.draw_text(
            &i18n::ui_label(qr.title),
            RectF::new(modal.x + 24.0, modal.y + 24.0, modal.w - 48.0, 28.0),
            17.0,
            600,
            Theme::text_primary(),
            TextAlign::Center,
            true,
            false,
        );
        let qr_box = RectF::new(
            modal.center_x() - qr_side * 0.5,
            modal.y + 66.0,
            qr_side,
            qr_side,
        );
        Self::draw_qr_plate(r, qr_box, 16.0, &qr.code, 0.04);
        self.hit_regions.push(HitRegion {
            rect: qr_box,
            action: UiAction::CloseQrZoomModal,
        });

        let status_y = qr_box.bottom() + 16.0;
        r.draw_text(
            &i18n::ui_label(&qr.status),
            RectF::new(modal.x + 24.0, status_y, modal.w - 48.0, 24.0),
            13.5,
            500,
            qr.status_color,
            TextAlign::Center,
            true,
            false,
        );
        r.draw_text(
            &i18n::ui_label("点击空白处或按 Esc 关闭"),
            RectF::new(modal.x + 24.0, status_y + 24.0, modal.w - 48.0, 20.0),
            11.5,
            400,
            Self::settings_note_color(),
            TextAlign::Center,
            true,
            false,
        );

        let btn_y = (status_y + 56.0).min(modal.bottom() - 50.0);
        let refresh_w = Self::settings_button_width(r, "刷新二维码");
        let close_w = Self::settings_button_width(r, "关闭");
        let total_w = refresh_w + 10.0 + close_w;
        let bx = modal.center_x() - total_w * 0.5;
        self.draw_ipad_pill_btn(
            r,
            RectF::new(bx, btn_y, refresh_w, 30.0),
            "刷新二维码",
            None,
            false,
            Some(qr.refresh),
        );
        self.draw_ipad_pill_btn(
            r,
            RectF::new(bx + refresh_w + 10.0, btn_y, close_w, 30.0),
            "关闭",
            None,
            false,
            Some(UiAction::CloseQrZoomModal),
        );
    }

    fn account_card_height(r: &mut D2DRenderer, cw: f32, card: &AccountCard) -> f32 {
        let detail_h = if card.detail.is_some() { 20.0 } else { 0.0 };
        let buttons_h = Self::account_buttons_layout(r, cw, &card.buttons).1 + 22.0;
        let qr_h = if card.qr.is_some() {
            Self::inline_qr_side(cw) + 46.0
        } else {
            0.0
        };
        NOTE_H + detail_h + buttons_h + qr_h
    }

    fn draw_account_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        card: AccountCard,
    ) {
        let is_light = Theme::is_light();
        r.draw_text(
            &i18n::ui_label(card.title),
            RectF::new(cx + 18.0, y + 9.0, cw - 36.0, 20.0),
            14.5,
            400,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let mut x = cx + 18.0;
        if let Some((label, strong)) = card.badge {
            let w = r.measure_single_line_text_width(&i18n::ui_label(&label), 10.8, 600);
            let pill = RectF::new(x, y + 31.0, (w + 18.0).clamp(52.0, 150.0), 19.0);
            let gold = if is_light {
                Color::rgb(154, 96, 0)
            } else {
                Color::rgb(252, 214, 124)
            };
            r.fill_rounded_rect(
                pill,
                9.5,
                if strong {
                    gold.with_alpha(0.16)
                } else {
                    Theme::control_fill()
                },
            );
            r.draw_text(
                &i18n::ui_label(&label),
                pill,
                10.8,
                600,
                if strong { gold } else { Self::settings_note_color() },
                TextAlign::Center,
                true,
                false,
            );
            x = pill.right() + 8.0;
        }
        r.draw_text(
            &i18n::ui_label(&card.status),
            RectF::new(x, y + 31.0, (cx + cw - 18.0 - x).max(120.0), 19.0),
            12.2,
            400,
            card.status_color,
            TextAlign::Left,
            true,
            false,
        );
        let mut by = y + NOTE_H;
        if let Some((text, color)) = card.detail {
            r.draw_text(
                &text,
                RectF::new(cx + 18.0, by - 6.0, cw - 36.0, 18.0),
                11.6,
                400,
                color,
                TextAlign::Left,
                true,
                false,
            );
            by += 20.0;
        }
        let (rects, buttons_h) = Self::account_buttons_layout(r, cw, &card.buttons);
        for (rect, (label, accent, action)) in rects.into_iter().zip(card.buttons) {
            let destructive = matches!(action, UiAction::AskBefore(_));
            self.draw_ipad_pill_btn(
                r,
                RectF::new(cx + 18.0 + rect.x, by + 6.0 + rect.y, rect.w, rect.h),
                label,
                accent,
                destructive,
                Some(action),
            );
        }
        let Some(qr) = card.qr else { return };
        let qy = by + buttons_h + 22.0;
        Self::draw_ipad_divider(r, cx, cw, qy);
        let qr_side = Self::inline_qr_side(cw);
        let qr_box = RectF::new(cx + 22.0, qy + 12.0, qr_side, qr_side);
        let qr_hit = RectF::new(qr_box.x, qr_box.y, qr_box.w, qr_box.h + 24.0);
        let qr_hov = qr_hit.contains(self.mouse_pos.0, self.mouse_pos.1);
        if qr_hov {
            r.stroke_rounded_rect(
                qr_box.inset(-3.0, -3.0),
                15.0,
                Theme::accent().with_alpha(0.55),
                1.5,
            );
        }
        Self::draw_qr_plate(r, qr_box, 12.0, &qr.code, 0.05);
        r.draw_text(
            &i18n::ui_label("点击二维码查看大图"),
            RectF::new(qr_box.x, qr_box.bottom() + 6.0, qr_box.w, 18.0),
            11.2,
            if qr_hov { 600 } else { 400 },
            if qr_hov {
                Theme::text_primary()
            } else {
                Self::settings_note_color()
            },
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: qr_hit,
            action: UiAction::OpenQrZoomModal,
        });
        let ix = qr_box.right() + 18.0;
        let iw = (cx + cw - 18.0 - ix).max(160.0);
        let text_y = qy + 12.0 + (qr_side - 150.0).max(0.0) * 0.5;
        r.draw_text(
            &i18n::ui_label(qr.title),
            RectF::new(ix, text_y + 6.0, iw, 22.0),
            14.5,
            600,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &i18n::ui_label(&qr.status),
            RectF::new(ix, text_y + 34.0, iw, 22.0),
            12.8,
            500,
            qr.status_color,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            &i18n::ui_label(qr.note),
            RectF::new(ix, text_y + 62.0, iw, 36.0),
            11.6,
            400,
            Self::settings_note_color(),
            TextAlign::Left,
            false,
            true,
        );
        let mut bx = ix;
        for (label, action) in [("刷新二维码", qr.refresh), ("收起", qr.close)] {
            let w = Self::settings_button_width(r, label);
            self.draw_ipad_pill_btn(
                r,
                RectF::new(bx, text_y + 108.0, w, 28.0),
                label,
                None,
                false,
                Some(action),
            );
            bx += w + 8.0;
        }
    }

    pub(in crate::app_ui) fn has_active_account_qr(&self) -> bool {
        match self.settings.playback_backend {
            PlaybackBackend::NetEase => self.netease_qr.is_some(),
            PlaybackBackend::QQMusic => self.qq_qr_session.is_some(),
            PlaybackBackend::KuGou => self.kugou_qr.is_some(),
            PlaybackBackend::Bilibili => self.bili_qr.is_some(),
            _ => false,
        }
    }

    /// The account of the source in use, or `None` for sources without one of their own.
    fn settings_account_card(&self) -> Option<AccountCard> {
        let backend = self.settings.playback_backend;
        let primary = Some(backend.accent_color());
        let muted = Self::settings_note_color();
        let status_color = |ok: bool| if ok { Theme::signal_green() } else { muted };
        let ask = |action: UiAction| UiAction::AskBefore(Box::new(action));
        match backend {
            PlaybackBackend::AppleMusicWeb => {
                let account = self.native_am_login.current_account();
                let logged_in = account.is_some();
                let badge = account.and_then(|a| {
                    a.subscription_active
                        .map(|active| (if active { "订阅有效" } else { "未订阅" }.to_owned(), active))
                });
                let status = account
                    .map(native_am_login::account_status_text)
                    .unwrap_or_else(|| "未登录 Apple ID".to_string());
                let mut buttons = vec![(
                    if logged_in { "登录其他账号" } else { "登录 Apple ID" },
                    primary,
                    UiAction::StartWebAmLogin,
                )];
                if logged_in {
                    buttons.push(("退出登录", None, UiAction::NativeAmLogout));
                }
                Some(AccountCard {
                    title: "Apple ID 账号",
                    badge,
                    status,
                    status_color: status_color(logged_in),
                    detail: Some((
                        "应用内原生登录；密码与验证码仅保存在内存中，不会写入设置"
                            .to_string(),
                        muted,
                    )),
                    buttons,
                    qr: None,
                })
            }
            PlaybackBackend::NetEase => {
                let account = &self.netease_account;
                let mut buttons = vec![
                    ("扫码登录", primary, UiAction::StartNetEaseQrLogin),
                    ("粘贴 Cookie", None, UiAction::PasteNetEaseCookie),
                    ("刷新歌单列表", None, UiAction::RefreshPlaylistsManual),
                    (
                        "清除歌单缓存",
                        None,
                        UiAction::ClearSourcePlaylistCacheAndRefresh,
                    ),
                    (
                        "一起听",
                        self.listen_together.in_room.then(|| backend.accent_color()),
                        UiAction::OpenListenTogetherModal,
                    ),
                    ("打开网页版", None, UiAction::OpenWebNetEase),
                ];
                if account.logged_in || !self.settings.netease_cookie.is_empty() {
                    buttons.push(("退出登录", None, ask(UiAction::ClearNetEaseAuth)));
                }
                let vip = account.vip_label.trim();
                Some(AccountCard {
                    title: "账号",
                    badge: account.logged_in.then(|| {
                        let label = match (vip.is_empty(), account.is_vip) {
                            (false, _) => vip,
                            (true, true) => "黑胶 VIP",
                            (true, false) => "普通用户",
                        };
                        (label.to_string(), account.is_vip)
                    }),
                    status: account.message.clone(),
                    status_color: status_color(account.logged_in),
                    detail: None,
                    buttons,
                    qr: self.netease_qr.as_ref().map(|qr| AccountQr {
                        title: "使用网易云音乐 App 扫码",
                        status: qr.status_text.clone(),
                        status_color: match qr.status_code {
                            802 => Theme::signal_green(),
                            800 => Theme::accent(),
                            _ => Theme::signal_amber(),
                        },
                        note: "",
                        code: QrImage::Modules(qr.qr_width, qr.qr_modules.clone()),
                        refresh: UiAction::StartNetEaseQrLogin,
                        close: UiAction::CancelNetEaseQrLogin,
                    }),
                })
            }
            PlaybackBackend::QQMusic => {
                let mut buttons = vec![
                    (
                        "QQ 扫码登录",
                        primary,
                        UiAction::StartQQQrLogin(qq_api::QQQrLoginMode::QQ),
                    ),
                    (
                        "微信扫码登录",
                        Some(Color::rgb(7, 193, 96)),
                        UiAction::StartQQQrLogin(qq_api::QQQrLoginMode::WeChat),
                    ),
                    ("粘贴 Cookie", None, UiAction::PasteQQCookie),
                    ("打开网页版", None, UiAction::OpenWebQQMusic),
                ];
                if self.qq_account.logged_in || !self.settings.qq_cookie.is_empty() {
                    buttons.push(("退出登录", None, ask(UiAction::ClearQQAuth)));
                }
                Some(AccountCard {
                    title: "账号",
                    badge: None,
                    status: self.qq_account.message.clone(),
                    status_color: status_color(self.qq_account.logged_in),
                    detail: None,
                    buttons,
                    qr: self.qq_qr_session.as_ref().map(|sess| AccountQr {
                        title: match sess.mode {
                            qq_api::QQQrLoginMode::QQ => "使用手机 QQ 扫码",
                            qq_api::QQQrLoginMode::WeChat => "使用微信扫码",
                        },
                        status: sess.status_text.clone(),
                        status_color: match sess.status {
                            qq_api::QQQrStatus::Scanned | qq_api::QQQrStatus::Confirmed => {
                                Theme::signal_green()
                            }
                            qq_api::QQQrStatus::Expired | qq_api::QQQrStatus::Error => {
                                Theme::accent()
                            }
                            qq_api::QQQrStatus::Waiting => Theme::signal_amber(),
                        },
                        note: "",
                        code: QrImage::Artwork(self.qq_qr_art_key.clone()),
                        refresh: UiAction::StartQQQrLogin(sess.mode),
                        close: UiAction::CancelQQQrLogin,
                    }),
                })
            }
            PlaybackBackend::KuGou => {
                let account = &self.kugou_account;
                let mut buttons = vec![
                    (
                        "扫码登录",
                        primary,
                        UiAction::StartKuGouQrLogin(kugou_api::KuGouQrLoginMode::Standard),
                    ),
                    (
                        "概念版扫码",
                        None,
                        UiAction::StartKuGouQrLogin(kugou_api::KuGouQrLoginMode::Concept),
                    ),
                    ("粘贴 Cookie", None, UiAction::PasteKuGouCookie),
                    ("验证账号", None, UiAction::VerifyKuGouAccount),
                    ("打开网页版", None, UiAction::OpenWebKuGou),
                ];
                if account.logged_in || !self.settings.kugou_cookie.is_empty() {
                    buttons.push(("退出登录", None, ask(UiAction::ClearKuGouAuth)));
                }
                Some(AccountCard {
                    title: "账号",
                    badge: (account.logged_in
                        && account.is_vip
                        && !account.vip_label.trim().is_empty())
                    .then(|| (account.vip_label.trim().to_string(), true)),
                    status: account.message.clone(),
                    status_color: status_color(account.logged_in),
                    detail: None,
                    buttons,
                    qr: self.kugou_qr.as_ref().map(|qr| AccountQr {
                        title: match self.kugou_qr_mode {
                            kugou_api::KuGouQrLoginMode::Standard => "使用酷狗音乐 App 扫码",
                            kugou_api::KuGouQrLoginMode::Concept => "使用酷狗概念版 App 扫码",
                        },
                        status: qr.status_text.clone(),
                        status_color: match qr.status_code {
                            2 | 4 => Theme::signal_green(),
                            0 => Theme::accent(),
                            _ => Theme::signal_amber(),
                        },
                        note: "",
                        code: QrImage::Modules(qr.qr_width, qr.qr_modules.clone()),
                        refresh: UiAction::StartKuGouQrLogin(self.kugou_qr_mode),
                        close: UiAction::CancelKuGouQrLogin,
                    }),
                })
            }
            PlaybackBackend::Bilibili => {
                let account = &self.bili_account;
                let mut buttons = vec![
                    ("扫码登录", primary, UiAction::StartBiliQrLogin),
                    ("粘贴 Cookie", None, UiAction::PasteBiliCookie),
                    ("验证账号", None, UiAction::VerifyBiliAccount),
                    ("打开网页版", None, UiAction::OpenWebBilibili),
                ];
                if account.logged_in || !self.settings.bili_cookie.is_empty() {
                    buttons.push(("退出登录", None, ask(UiAction::ClearBiliAuth)));
                }
                Some(AccountCard {
                    title: "账号（可选）",
                    badge: None,
                    status: account.message.clone(),
                    status_color: status_color(account.logged_in),
                    detail: None,
                    buttons,
                    qr: self.bili_qr.as_ref().map(|qr| AccountQr {
                        title: "使用哔哩哔哩 App 扫码",
                        status: qr.status_text.clone(),
                        status_color: match qr.status_code {
                            86090 | 0 => Theme::signal_green(),
                            86038 | -1 => Theme::accent(),
                            _ => Theme::signal_amber(),
                        },
                        note: "大会员可播放无损和杜比音频。",
                        code: QrImage::Modules(qr.qr_width, qr.qr_modules.clone()),
                        refresh: UiAction::StartBiliQrLogin,
                        close: UiAction::CancelBiliQrLogin,
                    }),
                })
            }
            PlaybackBackend::Spotify => Some(self.spotify_account_card(primary, muted)),
            _ => None,
        }
    }

    fn spotify_account_card(&self, primary: Option<Color>, muted: Color) -> AccountCard {
        let status = &self.spotify_status;
        let acct = self.spotify_account.as_ref();
        let logged_in = acct.is_some_and(|a| a.logged_in) || status.logged_in;
        let is_premium = acct
            .map(|a| a.is_premium)
            .unwrap_or(self.settings.spotify_is_premium);
        let has_tok = !self.settings.spotify_token.trim().is_empty()
            || status.token_captured
            || spotify_api::has_saved_session();
        let badge = match (logged_in, is_premium, status.running) {
            (true, true, _) => "Premium",
            (true, false, _) => "Free",
            (false, _, true) => "运行中",
            _ => "未登录",
        };
        let mut summary_parts: Vec<String> = Vec::new();
        let sp_name = self.settings.spotify_display_name.trim();
        let sp_uid = self.settings.spotify_user_id.trim();
        if !sp_name.is_empty() {
            if !sp_uid.is_empty() && sp_uid != sp_name {
                summary_parts.push(format!("已登录：{sp_name} ({sp_uid})"));
            } else {
                summary_parts.push(format!("已登录：{sp_name}"));
            }
        } else if !sp_uid.is_empty() {
            summary_parts.push(format!("已登录：{sp_uid}"));
        } else if let Some(a) = acct {
            if !a.message.trim().is_empty() {
                summary_parts.push(a.message.trim().to_string());
            }
        }
        if let Some(ref dev) = self.spotify_status.device_name {
            if !dev.trim().is_empty() {
                // Only the quality at its end means something to the listener.
                let quality = dev.rsplit(" · ").next().unwrap_or(dev);
                summary_parts.push(format!("音质：{quality}"));
            }
        }
        summary_parts.push(if has_tok {
            "已同步登录状态".to_string()
        } else {
            "未同步登录状态".to_string()
        });
        let top_status = summary_parts.join(" · ");
        let last_error = status
            .last_error
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty());
        let detail = if let Some(err) = last_error {
            err.to_string()
        } else if !status.status_text.trim().is_empty() {
            status.status_text.clone()
        } else if status.running {
            "Spotify 正在运行".to_string()
        } else {
            "Spotify 未启动，请先登录".to_string()
        };
        let mut buttons = vec![
            ("登录", primary, UiAction::StartSpotifyLogin),
            (
                if status.window_visible {
                    "隐藏网页窗口"
                } else {
                    "显示网页窗口"
                },
                None,
                UiAction::ToggleSpotifyWindow,
            ),
            ("同步登录状态", None, UiAction::SyncSpotifyToken),
            ("粘贴 sp_dc 或令牌", None, UiAction::PasteSpotifyToken),
            ("验证账号", None, UiAction::VerifySpotifyAccount),
            ("停止", None, UiAction::ShutdownSpotify),
        ];
        if logged_in || has_tok {
            buttons.push((
                "退出登录",
                None,
                UiAction::AskBefore(Box::new(UiAction::LogoutSpotify)),
            ));
        }
        AccountCard {
            title: "账号",
            badge: Some((badge.to_string(), logged_in && is_premium)),
            status: top_status,
            status_color: if logged_in {
                Theme::signal_green()
            } else if status.running {
                Theme::signal_amber()
            } else {
                muted
            },
            detail: Some((
                detail,
                if last_error.is_some() {
                    Theme::signal_amber()
                } else {
                    muted
                },
            )),
            buttons,
            qr: None,
        }
    }

    fn draw_settings_subpage_sources(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let backend = self.settings.playback_backend;
        let connected = self.active_backend_connection_status().0;
        // The account card below offers the same sign-in where playing works without an account.
        let guests = matches!(
            backend,
            PlaybackBackend::NetEase
                | PlaybackBackend::QQMusic
                | PlaybackBackend::KuGou
                | PlaybackBackend::Bilibili
        );
        if !connected && !guests {
            y = self.draw_backend_onboarding_guide_card(r, cx, y, cw, view_h);
        }

        if let Some(card) = self.settings_account_card() {
            let account_h = Self::account_card_height(r, cw, &card);
            let quality_h = match backend {
                PlaybackBackend::NetEase | PlaybackBackend::QQMusic => 122.0,
                _ => 54.0,
            };
            let dl_quality_h = Self::source_download_quality_row_height(backend);
            let scrobble_h = if backend == PlaybackBackend::NetEase {
                ROW_H
            } else {
                0.0
            };
            let (header, footer) = match backend {
                PlaybackBackend::AppleMusicWeb => (
                    "Apple ID 原生登录",
                    "会话保存在本机原生账号目录；媒体令牌仅保存在内存中；无损/高解析度播放已由纯 Rust 引擎接入。",
                ),
                PlaybackBackend::NetEase => ("网易云音乐", ""),
                PlaybackBackend::QQMusic => (
                    "QQ 音乐",
                    "建议扫码登录。手动粘贴的 Cookie 需包含 qm_keyst。",
                ),
                PlaybackBackend::KuGou => (
                    "酷狗音乐",
                    "未登录时可播放免费歌曲，VIP 歌曲仅可试听。",
                ),
                PlaybackBackend::Bilibili => ("B 站", ""),
                _ => ("Spotify", "需要 Microsoft Edge 或 Chrome。"),
            };
            let footer_h = if footer.is_empty() {
                0.0
            } else {
                Self::settings_footer_height(r, footer, cw)
            };
            let h = account_h + quality_h + dl_quality_h + scrobble_h;
            let group_h = group_height(header, h, footer_h);
            if on_screen(y, group_h, view_h) {
                let cy = Self::draw_settings_card(r, cx, y, cw, header, h);
                self.draw_account_card(r, cx, cy, cw, card);
                let mut next = row_cursor(cx, cy + account_h, cw);
                if quality_h > 0.0 {
                    self.draw_source_quality_row(r, next(quality_h));
                }
                if dl_quality_h > 0.0 {
                    self.draw_source_download_quality_row(r, next(dl_quality_h), backend);
                }
                if scrobble_h > 0.0 {
                    self.draw_settings_toggle_row(
                        r,
                        next(ROW_H),
                        RowKind::Next,
                        SettingsToggleId::BackendNetEaseScrobble,
                        "上报听歌记录",
                        "",
                        self.settings.netease_scrobble,
                        UiAction::ToggleNetEaseScrobble,
                    );
                }
                if footer_h > 0.0 {
                    Self::draw_ipad_section_footer(r, cx, cy + h, cw, footer, footer_h);
                }
            }
            y += group_h;
        }

        if backend == PlaybackBackend::ExternalSmtc {
            let group_h = group_height("外置 SMTC", 52.0, 0.0);
            if on_screen(y, group_h, view_h) {
                let cy = Self::draw_settings_card(r, cx, y, cw, "外置 SMTC", 52.0);
                let live = self.smtc.active && !self.smtc.title.is_empty();
                let text = if live {
                    let app = if self.smtc.app_id.is_empty() {
                        i18n::translate_ui_text("系统媒体")
                    } else {
                        self.smtc.app_id.as_str().into()
                    };
                    format!("{} — {}（{}）", self.smtc.title, self.smtc.artist, app)
                } else {
                    i18n::translate_ui_text("未检测到正在播放的应用").into_owned()
                };
                r.draw_text_raw(
                    &text,
                    RectF::new(cx + 18.0, cy, cw - 36.0, 52.0),
                    13.0,
                    400,
                    if live {
                        Theme::signal_green()
                    } else {
                        Self::settings_note_color()
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            y += group_h;
        }

        if backend.is_apple_music() {
            y = self.draw_apple_music_account(r, cx, y, cw, view_h);
        }

        let mut entries: Vec<(Detail, String)> = Vec::with_capacity(2);
        if backend == PlaybackBackend::Bilibili {
            entries.push((Detail::BiliPlayback, String::new()));
        }
        if backend == PlaybackBackend::AppleMusicNative {
            entries.push((
                Detail::Diagnostics,
                self.settings_diagnostics_state().0.to_string(),
            ));
        }
        let imported = self.custom_source_ui.registry.sources.len();
        entries.push((
            Detail::CustomSources,
            if imported == 0 {
                "未添加".to_string()
            } else {
                format!("{imported} 个音源")
            },
        ));
        let h = ROW_H * entries.len() as f32;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            for (i, (page, state)) in entries.into_iter().enumerate() {
                let kind = if i == 0 { RowKind::First } else { RowKind::Next };
                self.draw_settings_entry_row(r, next(ROW_H), kind, page, &state);
            }
        }
        y += group_height("", h, 0.0);

        if !connected {
            y = self.draw_backend_faq_card(r, cx, y, cw, view_h);
        }
        y
    }

    fn draw_source_quality_row(&mut self, r: &mut D2DRenderer, row: RectF) {
        let s = &self.settings;
        let kind = RowKind::Next;
        match s.playback_backend {
            PlaybackBackend::NetEase => {
                let cur = s.netease_quality;
                let items = NetEaseQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetNetEaseQuality(q)));
                self.draw_two_line_quality_row(r, row, items);
            }
            PlaybackBackend::QQMusic => {
                let cur = s.qq_quality;
                let items = QQQuality::ALL.map(|q| (q.label(), cur == q, UiAction::SetQQQuality(q)));
                self.draw_two_line_quality_row(r, row, items);
            }
            PlaybackBackend::KuGou => {
                let cur = s.kugou_quality;
                let items =
                    KuGouQuality::ALL.map(|q| (q.label(), cur == q, UiAction::SetKuGouQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "音质", 440.0, items);
            }
            PlaybackBackend::Bilibili => {
                let cur = s.bili_quality;
                let items = BilibiliQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetBiliQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "音质", 460.0, items);
            }
            PlaybackBackend::Spotify => {
                let cur = s.spotify_quality;
                let items = SpotifyQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetSpotifyQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "音质", 300.0, items);
            }
            PlaybackBackend::AppleMusicWeb => {
                let lossless = self.audio_prefs.lossless_enabled;
                let quality = self.audio_prefs.streaming_audio_quality;
                self.draw_settings_segmented_row(
                    r,
                    row,
                    kind,
                    "音频质量",
                    380.0,
                    [
                        ("Hi-Res 24/192", lossless && quality == 20, true, 20),
                        ("无损 24/48", lossless && quality == 15, true, 15),
                        ("高质量 AAC", !lossless, false, 10),
                    ]
                    .map(|(label, on, lossless, quality)| {
                        (label, on, UiAction::SetStreamingQuality { lossless, quality })
                    }),
                );
            }
            _ => {}
        }
    }

    /// Eight tiers in two lines of four below the title.
    fn draw_two_line_quality_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        items: [(&'static str, bool, UiAction); 8],
    ) {
        self.draw_two_line_quality_row_titled(r, row, "音质", items);
    }

    fn draw_two_line_quality_row_titled(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        row_title: &'static str,
        items: [(&'static str, bool, UiAction); 8],
    ) {
        let title = RectF { h: 40.0, ..row };
        let x = Self::draw_settings_row(r, title, RowKind::Next, row_title);
        let left = Self::settings_row_label_right(r, x, RowKind::Next, row_title) + 16.0;
        r.draw_text(
            "无对应规格时自动降级",
            RectF::new(left, title.y, (row.right() - 18.0 - left).max(60.0), title.h),
            11.6,
            400,
            Self::settings_note_color(),
            TextAlign::Right,
            true,
            true,
        );
        let mut items = items.into_iter();
        for line in 0..2 {
            let four: [_; 4] = std::array::from_fn(|_| items.next().expect("eight tiers"));
            let seg = RectF::new(row.x + 18.0, row.y + 38.0 + line as f32 * 38.0, row.w - 36.0, 32.0);
            self.draw_ipad_segmented(r, seg, four, 11.6, false);
        }
    }

    pub(in crate::app_ui) fn source_download_quality_row_height(backend: PlaybackBackend) -> f32 {
        match backend {
            PlaybackBackend::NetEase | PlaybackBackend::QQMusic => 122.0,
            PlaybackBackend::AppleMusicNative
            | PlaybackBackend::AppleMusicWeb
            | PlaybackBackend::KuGou
            | PlaybackBackend::Bilibili
            | PlaybackBackend::Spotify
            | PlaybackBackend::CustomSource => 54.0,
            _ => 0.0,
        }
    }

    pub(in crate::app_ui) fn draw_source_download_quality_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        backend: PlaybackBackend,
    ) {
        let s = &self.settings;
        let kind = RowKind::Next;
        match backend {
            PlaybackBackend::NetEase => {
                let cur = s.download_netease_quality;
                let items = NetEaseQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadNetEaseQuality(q)));
                self.draw_two_line_quality_row_titled(r, row, "下载音质", items);
            }
            PlaybackBackend::QQMusic => {
                let cur = s.download_qq_quality;
                let items = QQQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadQQQuality(q)));
                self.draw_two_line_quality_row_titled(r, row, "下载音质", items);
            }
            PlaybackBackend::KuGou => {
                let cur = s.download_kugou_quality;
                let items = KuGouQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadKuGouQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "下载音质", 440.0, items);
            }
            PlaybackBackend::Bilibili => {
                let cur = s.download_bili_quality;
                let items = BilibiliQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadBiliQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "下载音质", 460.0, items);
            }
            PlaybackBackend::Spotify => {
                let cur = s.download_spotify_quality;
                let items = SpotifyQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadSpotifyQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "下载音质", 300.0, items);
            }
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                let cur = s.download_apple_music_quality;
                let items = crate::backends::AppleMusicDownloadQuality::ALL
                    .map(|q| (q.label(), cur == q, UiAction::SetDownloadAppleMusicQuality(q)));
                self.draw_settings_segmented_row(r, row, kind, "下载音质", 380.0, items);
            }
            PlaybackBackend::CustomSource => {
                let cur = s.download_custom_source_quality.clone();
                let quals = self
                    .custom_source_ui
                    .registry
                    .active_source()
                    .map(|src| src.meta.aggregate_catalog_qualities())
                    .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
                let mut shown = quals;
                if !cur.trim().is_empty()
                    && !shown.iter().any(|x| x.eq_ignore_ascii_case(cur.trim()))
                {
                    shown.push(cur.trim().to_string());
                }
                let q_labels: Vec<(String, bool, UiAction)> = shown
                    .into_iter()
                    .take(4)
                    .map(|q| {
                        let lbl = self
                            .custom_source_ui
                            .registry
                            .active_source()
                            .map(|src| src.meta.quality_display_label(&q))
                            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&q));
                        let sel = cur.eq_ignore_ascii_case(&q);
                        (lbl, sel, UiAction::SetDownloadCustomSourceQuality(q))
                    })
                    .collect();
                let items: Vec<(&str, bool, UiAction)> = q_labels
                    .iter()
                    .map(|(l, s, a)| (l.as_str(), *s, a.clone()))
                    .collect();
                match items.len() {
                    1 => self.draw_settings_segmented_row(
                        r, row, kind, "下载音质", 200.0, [items[0].clone()],
                    ),
                    2 => self.draw_settings_segmented_row(
                        r, row, kind, "下载音质", 280.0, [items[0].clone(), items[1].clone()],
                    ),
                    3 => self.draw_settings_segmented_row(
                        r,
                        row,
                        kind,
                        "下载音质",
                        350.0,
                        [items[0].clone(), items[1].clone(), items[2].clone()],
                    ),
                    4 => self.draw_settings_segmented_row(
                        r,
                        row,
                        kind,
                        "下载音质",
                        420.0,
                        [
                            items[0].clone(),
                            items[1].clone(),
                            items[2].clone(),
                            items[3].clone(),
                        ],
                    ),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(in crate::app_ui) fn effective_download_quality_settings_backend(&self) -> PlaybackBackend {
        let pick = self
            .download_quality_settings_backend
            .unwrap_or(self.settings.playback_backend);
        match pick {
            PlaybackBackend::AppleMusicNative | PlaybackBackend::AppleMusicWeb => {
                PlaybackBackend::AppleMusicNative
            }
            PlaybackBackend::NetEase
            | PlaybackBackend::QQMusic
            | PlaybackBackend::KuGou
            | PlaybackBackend::Bilibili
            | PlaybackBackend::Spotify
            | PlaybackBackend::CustomSource => pick,
            _ => PlaybackBackend::AppleMusicNative,
        }
    }

    /// Per-platform download quality selector card (Settings > Library and Custom Source Home).
    pub(in crate::app_ui) fn draw_download_quality_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        const PLATFORMS_ROW1: [PlaybackBackend; 4] = [
            PlaybackBackend::AppleMusicNative,
            PlaybackBackend::NetEase,
            PlaybackBackend::QQMusic,
            PlaybackBackend::KuGou,
        ];
        const PLATFORMS_ROW2: [PlaybackBackend; 3] = [
            PlaybackBackend::Bilibili,
            PlaybackBackend::Spotify,
            PlaybackBackend::CustomSource,
        ];
        let selected = self.effective_download_quality_settings_backend();
        let tabs_h = 86.0f32;
        let is_two_line = matches!(selected, PlaybackBackend::NetEase | PlaybackBackend::QQMusic);
        let q_h = if selected == PlaybackBackend::CustomSource {
            self.custom_source_download_quality_height()
        } else if is_two_line {
            104.0
        } else {
            52.0
        };
        let h = tabs_h + q_h;
        let total = group_height("下载音质", h, 0.0);
        if on_screen(y, total, view_h) {
            let cy = Self::draw_settings_card(r, cx, y, cw, "下载音质", h);
            let row1 = PLATFORMS_ROW1.map(|be| {
                (
                    be.display_name(),
                    selected == be,
                    UiAction::SetDownloadQualitySettingsBackend(be),
                )
            });
            let row2 = PLATFORMS_ROW2.map(|be| {
                (
                    be.display_name(),
                    selected == be,
                    UiAction::SetDownloadQualitySettingsBackend(be),
                )
            });
            self.draw_ipad_segmented(
                r,
                RectF::new(cx + 18.0, cy + 10.0, cw - 36.0, 30.0),
                row1,
                11.6,
                false,
            );
            self.draw_ipad_segmented(
                r,
                RectF::new(cx + 18.0, cy + 46.0, cw - 36.0, 30.0),
                row2,
                11.6,
                false,
            );
            let qy = cy + tabs_h;
            Self::draw_ipad_divider(r, cx, cw, qy);
            let s = &self.settings;
            match selected {
                PlaybackBackend::NetEase => {
                    let cur = s.download_netease_quality;
                    let mut items = NetEaseQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadNetEaseQuality(q)))
                        .into_iter();
                    for line in 0..2 {
                        let four: [_; 4] = std::array::from_fn(|_| items.next().expect("8 tiers"));
                        self.draw_ipad_segmented(
                            r,
                            RectF::new(cx + 18.0, qy + 10.0 + line as f32 * 38.0, cw - 36.0, 32.0),
                            four,
                            11.6,
                            false,
                        );
                    }
                    r.draw_text(
                        "无对应规格时自动降级",
                        RectF::new(cx + 18.0, qy + 84.0, cw - 36.0, 16.0),
                        11.2,
                        400,
                        Self::settings_note_color(),
                        TextAlign::Right,
                        true,
                        false,
                    );
                }
                PlaybackBackend::QQMusic => {
                    let cur = s.download_qq_quality;
                    let mut items = QQQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadQQQuality(q)))
                        .into_iter();
                    for line in 0..2 {
                        let four: [_; 4] = std::array::from_fn(|_| items.next().expect("8 tiers"));
                        self.draw_ipad_segmented(
                            r,
                            RectF::new(cx + 18.0, qy + 10.0 + line as f32 * 38.0, cw - 36.0, 32.0),
                            four,
                            11.6,
                            false,
                        );
                    }
                    r.draw_text(
                        "无对应规格时自动降级",
                        RectF::new(cx + 18.0, qy + 84.0, cw - 36.0, 16.0),
                        11.2,
                        400,
                        Self::settings_note_color(),
                        TextAlign::Right,
                        true,
                        false,
                    );
                }
                PlaybackBackend::KuGou => {
                    let cur = s.download_kugou_quality;
                    let items = KuGouQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadKuGouQuality(q)));
                    self.draw_ipad_segmented(
                        r,
                        RectF::new(cx + 18.0, qy + 10.0, cw - 36.0, 32.0),
                        items,
                        11.6,
                        false,
                    );
                }
                PlaybackBackend::Bilibili => {
                    let cur = s.download_bili_quality;
                    let items = BilibiliQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadBiliQuality(q)));
                    self.draw_ipad_segmented(
                        r,
                        RectF::new(cx + 18.0, qy + 10.0, cw - 36.0, 32.0),
                        items,
                        11.6,
                        false,
                    );
                }
                PlaybackBackend::Spotify => {
                    let cur = s.download_spotify_quality;
                    let items = SpotifyQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadSpotifyQuality(q)));
                    self.draw_ipad_segmented(
                        r,
                        RectF::new(cx + 18.0, qy + 10.0, cw - 36.0, 32.0),
                        items,
                        11.6,
                        false,
                    );
                }
                PlaybackBackend::CustomSource => {
                    self.draw_custom_source_download_quality_body(r, cx, qy, cw);
                }
                _ => {
                    let cur = s.download_apple_music_quality;
                    let items = crate::backends::AppleMusicDownloadQuality::ALL
                        .map(|q| (q.label(), cur == q, UiAction::SetDownloadAppleMusicQuality(q)));
                    self.draw_ipad_segmented(
                        r,
                        RectF::new(cx + 18.0, qy + 10.0, cw - 36.0, 32.0),
                        items,
                        11.6,
                        false,
                    );
                }
            }
        }
        y + total
    }

    fn draw_apple_music_account(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let muted_50 = Self::settings_note_color();
        let muted_56 = muted_50;
        let is_web = self.settings.playback_backend == PlaybackBackend::AppleMusicWeb;
        let header = "账号与地区";
        let message_h = if self.auth_result.is_some() { 24.0 } else { 0.0 };
        let h = if is_web {
            NOTE_H + 54.0 + NOTE_H + message_h
        } else {
            NOTE_H + 54.0 + NOTE_H + 48.0 + message_h
        };
        let group_h = group_height(header, h, 0.0);
        if !on_screen(y, group_h, view_h) {
            return y + group_h;
        }
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
        let off_desc = if self.official_account.signed_in {
            let mut parts = vec![i18n::translate_ui_text("已读取登录").into_owned()];
            parts.extend(self.official_account.display_name.clone());
            if let Some(ref sf) = self.official_account.storefront {
                let region = crate::am_native::storefront::region_from_storefront(sf);
                if !region.is_empty() {
                    parts.push(
                        i18n::translate_ui_text(&format!("{} 区", region.to_uppercase())).into_owned(),
                    );
                }
            }
            if self.official_account.subscription_active {
                parts.push(i18n::translate_ui_text("订阅有效").into_owned());
            }
            parts.join(" · ")
        } else {
            i18n::translate_ui_text("未在 Apple Music 应用中检测到登录账号").into_owned()
        };
        self.draw_settings_button_row(
            r,
            next(NOTE_H),
            RowKind::First,
            "Apple Music 应用账号",
            &off_desc,
            [("同步账号", Some(UiAction::SyncOfficialClientAccount))],
        );
        let cur = self.settings.storefront.clone();
        let regions = [
            ("cn", "CN"),
            ("hk", "HK"),
            ("tw", "TW"),
            ("jp", "JP"),
            ("kr", "KR"),
            ("us", "US"),
            ("gb", "GB"),
            ("sg", "SG"),
            ("tr", "TR"),
        ]
        .map(|(code, label)| (label, cur == code, UiAction::SetStorefront(code.to_string())));
        self.draw_settings_segmented_row(r, next(54.0), RowKind::Next, "内容地区", 420.0, regions);
        let box_row = if is_web {
            let note_row = next(NOTE_H);
            r.draw_text(
                "资料库授权由应用内 Apple ID 原生登录管理，无需粘贴 Media-User-Token",
                RectF::new(cx + 18.0, note_row.y, cw - 36.0, note_row.h),
                11.8,
                400,
                muted_50,
                TextAlign::Left,
                true,
                true,
            );
            note_row
        } else {
        let token_row = next(NOTE_H);
        let native_token_managed = self.settings.playback_backend
            == PlaybackBackend::AppleMusicNative
            && runtime_ctx::native_media_token().is_some();
        if !self.has_am_user_token() {
            self.draw_settings_button_row(
                r,
                token_row,
                RowKind::Next,
                "个人资料库授权",
                "未配置",
                [
                    ("打开网页版", Some(UiAction::OpenWebAppleMusic)),
                    ("粘贴", Some(UiAction::PasteUserToken)),
                ],
            );
        } else if native_token_managed {
            self.draw_settings_button_row(
                r,
                token_row,
                RowKind::Next,
                "个人资料库授权",
                "已配置",
                [
                    ("打开网页版", Some(UiAction::OpenWebAppleMusic)),
                    ("验证", Some(UiAction::VerifyUserToken)),
                ],
            );
        } else {
            self.draw_settings_button_row(
                r,
                token_row,
                RowKind::Next,
                "个人资料库授权",
                "已配置",
                [
                    ("打开网页版", Some(UiAction::OpenWebAppleMusic)),
                    ("粘贴", Some(UiAction::PasteUserToken)),
                    ("验证", Some(UiAction::VerifyUserToken)),
                    (
                        "清除",
                        Some(UiAction::AskBefore(Box::new(UiAction::ClearUserToken))),
                    ),
                ],
            );
        }
        let box_row = next(48.0);
        let tbox = RectF::new(cx + 18.0, box_row.y, cw - 36.0, 36.0);
        if native_token_managed {
            self.token_box_rect = RectF::default();
        } else {
            self.token_box_rect = tbox;
        }
        let tbox_hov = !native_token_managed
            && self.mouse_pos.1 >= self.settings_top_guard_y()
            && tbox.contains(self.mouse_pos.0, self.mouse_pos.1);
        if !self.has_am_user_token() {
            r.draw_mono_text(
                "按 Ctrl+V 粘贴 Media-User-Token 或 Cookie",
                tbox.inset(2.0, 0.0),
                11.8,
                400,
                if self.token_box_focused || tbox_hov {
                    Theme::text_primary()
                } else {
                    muted_50
                },
                TextAlign::Left,
                true,
            );
        } else {
            let saved = i18n::translate_ui_text("已保存");
            let effective_token = self.am_user_token();
            let masked = am_api::mask_user_token_preview(&effective_token);
            let dot_x = tbox.x + 8.0;
            r.fill_circle(dot_x, tbox.center_y(), 3.0, Theme::signal_green());
            r.draw_text(
                &saved,
                RectF::new(dot_x + 10.0, tbox.y, 70.0, tbox.h),
                12.2,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_mono_text(
                &masked,
                RectF::new(tbox.x + 96.0, tbox.y, (tbox.w - 98.0).max(60.0), tbox.h),
                11.8,
                500,
                Theme::text_primary(),
                TextAlign::Right,
                true,
            );
        }
        if !native_token_managed {
            self.hit_regions.push(HitRegion {
                rect: tbox,
                action: UiAction::FocusTokenBox,
            });
        }
        box_row
        };
        if let Some(ref ar) = self.auth_result {
            r.draw_text(
                &ar.message,
                RectF::new(cx + 18.0, box_row.bottom() - 4.0, cw - 36.0, 18.0),
                11.6,
                400,
                if ar.user_token_ok {
                    Theme::signal_green()
                } else {
                    muted_56
                },
                TextAlign::Left,
                true,
                false,
            );
        }
        y + group_h
    }

    fn draw_settings_bili_playback(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let h = 54.0 * 2.0 + ROW_H * 3.0;
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
        let cdn = self.settings.bili_cdn_pref;
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::First,
            "CDN 节点",
            480.0,
            BilibiliCdnPref::ALL.map(|p| (p.label(), cdn == p, UiAction::SetBiliCdnPref(p))),
        );
        for (id, title, on, action) in [
            (
                SettingsToggleId::BackendBiliPreferDolby,
                "优先使用杜比音轨",
                self.settings.bili_prefer_dolby,
                UiAction::ToggleBiliPreferDolby,
            ),
            (
                SettingsToggleId::BackendBiliSyncHistory,
                "同步观看历史",
                self.settings.bili_report_history,
                UiAction::ToggleBiliReportHistory,
            ),
            (
                SettingsToggleId::BackendBiliVideoHwAccel,
                "视频硬件加速",
                self.settings.bili_video_hw_accel,
                UiAction::ToggleBiliVideoHwAccel,
            ),
        ] {
            self.draw_settings_toggle_row(r, next(ROW_H), RowKind::Next, id, title, "", on, action);
        }
        let codec = self.settings.bili_video_codec_pref;
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::Next,
            "视频编码",
            420.0,
            bilibili_api::BiliVideoCodecPref::ALL
                .map(|p| (p.label(), codec == p, UiAction::SetBiliVideoCodecPref(p))),
        );
        Self::draw_ipad_section_footer(
            r,
            cx,
            y + h,
            cw,
            "不支持硬件解码时自动使用软件解码。",
            20.0,
        );
        let mut y = y + group_height("", h, 20.0);

        // Card 2: Bilibili SponsorBlock ("空降助手")
        let is_light = Theme::is_light();
        let sb_on = self.settings.bili_sponsorblock_enabled;
        let chip_h = 26.0f32;
        let chip_gap_x = 8.0f32;
        let chip_gap_y = 8.0f32;
        let chip_start_x = cx + 42.0;
        let chip_max_x = (cx + cw - 18.0).max(chip_start_x + 120.0);
        let mut chip_layouts: Vec<(crate::bili_sponsorblock::SponsorBlockCategory, String, f32, f32, f32)> =
            Vec::with_capacity(crate::bili_sponsorblock::SponsorBlockCategory::ALL.len());
        let mut chip_row_h = 0.0f32;
        if sb_on {
            let mut cur_x = chip_start_x;
            let mut cur_y_rel = 10.0f32;
            for cat in crate::bili_sponsorblock::SponsorBlockCategory::ALL {
                let lbl = i18n::ui_label(cat.label()).into_owned();
                let w = (r.measure_single_line_text_width(&lbl, 11.8, 500) + 30.0)
                    .clamp(62.0, (chip_max_x - chip_start_x).max(62.0));
                if cur_x > chip_start_x && cur_x + w > chip_max_x {
                    cur_x = chip_start_x;
                    cur_y_rel += chip_h + chip_gap_y;
                }
                chip_layouts.push((cat, lbl, cur_x, cur_y_rel, w));
                cur_x += w + chip_gap_x;
            }
            chip_row_h = cur_y_rel + chip_h + 12.0;
        }
        let sb_card_h = NOTE_H + if sb_on { DEP_H + chip_row_h } else { 0.0 };
        let mut sb_next = row_cursor(
            cx,
            Self::draw_settings_card(r, cx, y, cw, "", sb_card_h),
            cw,
        );
        self.draw_settings_toggle_row(
            r,
            sb_next(NOTE_H),
            RowKind::First,
            SettingsToggleId::BackendBiliSkip,
            "空降助手",
            "自动跳过广告与片头",
            sb_on,
            UiAction::ToggleBiliSponsorBlock,
        );
        if sb_on {
            self.draw_settings_toggle_row(
                r,
                sb_next(DEP_H),
                RowKind::Dependent,
                SettingsToggleId::BackendBiliSkipAuto,
                "自动跳过",
                "",
                self.settings.bili_sponsorblock_auto_skip,
                UiAction::ToggleBiliSponsorBlockAutoSkip,
            );
            let chips_row = sb_next(chip_row_h);
            Self::draw_ipad_divider(r, chips_row.x + 24.0, chips_row.w - 24.0, chips_row.y);
            for (cat, lbl, x_pos, y_rel, w) in chip_layouts {
                let chip_r = RectF::new(x_pos, chips_row.y + y_rel, w, chip_h);
                let active = self.settings.bili_sponsorblock_category_enabled(cat);
                let hov = self.mouse_pos.1 >= self.settings_top_guard_y()
                    && chip_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                let col = cat.bar_color();
                let bg = if active {
                    col.with_alpha(if hov {
                        if is_light { 0.22 } else { 0.30 }
                    } else if is_light {
                        0.14
                    } else {
                        0.22
                    })
                } else if hov {
                    Theme::ink(if is_light { 0.09 } else { 0.12 })
                } else {
                    Theme::ink(if is_light { 0.05 } else { 0.07 })
                };
                let border = if active {
                    col.with_alpha(if is_light { 0.55 } else { 0.60 })
                } else {
                    Theme::separator()
                };
                r.fill_rounded_rect(chip_r, chip_h * 0.5, bg);
                r.stroke_rounded_rect(chip_r.inset(0.5, 0.5), chip_h * 0.5 - 0.5, border, 1.0);
                r.fill_circle(
                    chip_r.x + 11.0,
                    chip_r.center_y(),
                    3.2,
                    if active { col } else { col.with_alpha(0.45) },
                );
                r.draw_text_raw(
                    &lbl,
                    RectF::new(chip_r.x + 18.0, chip_r.y, (chip_r.w - 24.0).max(24.0), chip_r.h),
                    11.8,
                    if active { 600 } else { 400 },
                    if active {
                        Theme::text_primary()
                    } else {
                        Theme::text_secondary()
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: chip_r,
                    action: UiAction::ToggleBiliSponsorBlockCategory(cat),
                });
            }
        }
        y += group_height("", sb_card_h, 0.0);

        // Card 3: Danmaku Blocklist ("弹幕屏蔽词") + Cloud Sync ("同步云端")
        let dm_card_h = NOTE_H + ROW_H;
        let mut dm_next = row_cursor(
            cx,
            Self::draw_settings_card(r, cx, y, cw, "", dm_card_h),
            cw,
        );
        let dm_count_sub = i18n::translate_ui_text(&format!(
            "{} 条规则",
            self.settings.bili_danmaku_blocklist.len()
        ))
        .into_owned();
        self.draw_settings_toggle_row(
            r,
            dm_next(NOTE_H),
            RowKind::First,
            SettingsToggleId::BackendBiliDanmakuBlocklist,
            "弹幕屏蔽词",
            &dm_count_sub,
            self.settings.bili_danmaku_blocklist_enabled,
            UiAction::ToggleBiliDanmakuBlocklist,
        );
        let sync_row = dm_next(ROW_H);
        Self::draw_ipad_divider(r, cx, cw, sync_row.y);
        let busy = self.bili_video_stage.dm_cloud_sync_busy;
        self.draw_ipad_action_link_row(
            r,
            sync_row,
            if busy { "同步中…" } else { "同步云端" },
            "",
            link_color(),
            false,
            (!busy).then_some(UiAction::SyncBiliDanmakuCloudFilters),
        );
        y + group_height("", dm_card_h, 0.0)
    }

    /// Short state of the playback diagnosis and the colour of its dot, if it needs attention.
    fn settings_diagnostics_state(&self) -> (&'static str, Option<Color>) {
        let has_mismatches = !self.recent_playback_mismatches.is_empty();
        let drm_unhealthy = self.drm_diag.checked && !self.drm_diag.healthy;
        let drm_redirect =
            self.drm_diag.checked && !self.drm_diag.hklm_redirections.is_empty();
        let amp_problem = self
            .amp_compat
            .as_ref()
            .is_some_and(|rep| !rep.installed || rep.is_outdated);
        let amp_ok = self
            .amp_compat
            .as_ref()
            .is_some_and(|rep| rep.installed && !rep.is_outdated);
        let drm_ok = self.drm_diag.checked
            && self.drm_diag.healthy
            && self.drm_diag.hklm_redirections.is_empty();
        let diag_summary = if has_mismatches {
            "有播放异常"
        } else if drm_unhealthy || drm_redirect || amp_problem {
            "发现异常"
        } else if drm_ok && amp_ok {
            "正常"
        } else {
            "检测中"
        };
        let diag_dot_col = if has_mismatches || drm_unhealthy {
            Some(Theme::accent())
        } else if drm_redirect || amp_problem {
            Some(Theme::signal_amber())
        } else {
            None
        };
        (diag_summary, diag_dot_col)
    }

    fn draw_settings_diagnostics(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let muted_56 = Self::settings_note_color();
        let muted_50 = muted_56;
        let muted_62 = muted_56;
        let muted_46 = muted_56;
        {
            let card_h = 104.0f32;
            let sec_h = 27.0 + card_h + 20.0;
            if settings_widgets::near_view(y, sec_h, view_h) {
                let cy = Self::draw_ipad_section_header(
                    r,
                    cx,
                    y,
                    cw,
                    "播放故障",
                );
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, false);

                r.draw_text(
                    "修复 Apple Music 播放",
                    RectF::new(cx + 18.0, cy, (cw - 280.0).max(150.0), 48.0),
                    14.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                let need_fix = self.drm_diag.checked
                    && (!self.drm_diag.healthy
                        || !self.drm_diag.hklm_redirections.is_empty());
                let repair_lbl = if self.drm_repair_running {
                    "修复中…"
                } else {
                    "修复"
                };
                let mut dx = cx + cw - 18.0;
                for (lbl, acc, act) in [
                    ("项目主页", None, UiAction::OpenDrmFixRepo),
                    ("重新检测", None, UiAction::CheckDrmHealth),
                    (
                        repair_lbl,
                        if need_fix { Some(Theme::accent()) } else { None },
                        UiAction::RunDrmRepair,
                    ),
                ] {
                    let bw = Self::settings_button_width(r, lbl);
                    dx -= bw;
                    let br = RectF::new(dx, cy + 10.0, bw, 28.0);
                    self.draw_ipad_pill_btn(r, br, lbl, acc, false, Some(act));
                    dx -= 6.0;
                }
                Self::draw_ipad_divider(r, cx, cw, cy + 48.0);

                let (sum_txt, sum_col) = if !self.drm_diag.checked {
                    ("正在检测…", muted_56)
                } else if !self.drm_diag.healthy {
                    (self.drm_diag.summary.as_str(), Theme::accent())
                } else if !self.drm_diag.hklm_redirections.is_empty() {
                    (self.drm_diag.summary.as_str(), Theme::signal_amber())
                } else {
                    (self.drm_diag.summary.as_str(), Theme::signal_green())
                };
                r.draw_text(
                    sum_txt,
                    RectF::new(cx + 18.0, cy + 56.0, cw - 36.0, 20.0),
                    12.2,
                    500,
                    sum_col,
                    TextAlign::Left,
                    true,
                    false,
                );
                let det_txt = if self.drm_diag.checked {
                    self.drm_diag.detail.as_str()
                } else {
                    "检查并修复授权文件的访问权限。修复前自动备份，需要管理员权限。"
                };
                let det_txt = i18n::translate_ui_text(det_txt);
                let det_size = Self::fitting_size(r, &det_txt, 11.4, 400, cw - 36.0, 10.0);
                r.draw_text(
                    &det_txt,
                    RectF::new(cx + 18.0, cy + 77.0, cw - 36.0, 18.0),
                    det_size,
                    400,
                    muted_46,
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            y += sec_h;
        }
        {
            let compat_opt = self.amp_compat.clone();
            let mismatch_cnt = self.recent_playback_mismatches.len();
            let has_mismatches = mismatch_cnt > 0;
            let has_extra_compat_note = compat_opt.as_ref().is_some_and(|rep| {
                rep.installed
                    && !rep.is_outdated
                    && !rep.live_verified
                    && rep
                                .live_probe_note
                                .as_deref()
                                .is_some_and(|n| !n.trim().is_empty())
            });
            let base_h: f32 = match &compat_opt {
                None => 84.0,
                Some(rep) if !rep.installed => 122.0,
                Some(rep) if rep.is_outdated => 146.0,
                Some(_) if has_extra_compat_note => 126.0,
                Some(_) => 104.0,
            };
            let err_box_h = self.recent_playback_mismatches.last().map_or(0.0, |latest| {
                78.0 + if latest.summary.trim().is_empty() { 0.0 } else { 32.0 }
                    + if latest.detail.trim().is_empty() { 0.0 } else { 48.0 }
                    + if mismatch_cnt > 1 { 20.0 } else { 0.0 }
            });
            let err_panel_h: f32 = if has_mismatches {
                10.0 + 34.0 + err_box_h + 14.0
            } else {
                0.0
            };
            let card_h = base_h + err_panel_h;
            let sec_h = 27.0 + card_h + 20.0;
            if settings_widgets::near_view(y, sec_h, view_h) {
                let cy = Self::draw_ipad_section_header(
                    r,
                    cx,
                    y,
                    cw,
                    "Apple Music 版本",
                );
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, false);
                if has_mismatches {
                    r.stroke_rounded_rect(
                        card,
                        16.0,
                        Theme::accent().with_alpha(0.36),
                        1.0,
                    );
                }

                // Header row right-side action pills
                let show_upgrade_btn = compat_opt
                    .as_ref()
                    .is_some_and(|rep| rep.is_outdated || !rep.installed);
                let verify_lbl = if self.amp_compat_checking {
                    "检测中…"
                } else {
                    "检测"
                };
                let mut rx = cx + cw - 18.0;
                let verify_w = 98.0f32;
                rx -= verify_w;
                let verify_rect = RectF::new(rx, cy + 10.0, verify_w, 28.0);
                self.draw_ipad_pill_btn(
                    r,
                    verify_rect,
                    verify_lbl,
                    None,
                    false,
                    if self.amp_compat_checking {
                        None
                    } else {
                        Some(UiAction::VerifyAmpCommandTable)
                    },
                );
                if show_upgrade_btn {
                    let upg_lbl =
                        if compat_opt.as_ref().is_some_and(|rep| !rep.installed) {
                            "安装 Apple Music"
                        } else {
                            "更新 Apple Music"
                        };
                    let upg_w = 136.0f32;
                    rx -= 6.0 + upg_w;
                    let upg_rect = RectF::new(rx, cy + 10.0, upg_w, 28.0);
                    // High-contrast warm amber-orange accent (>= 4.7:1 with white 600pt label)
                    self.draw_ipad_pill_btn(
                        r,
                        upg_rect,
                        upg_lbl,
                        Some(Color::rgb(188, 86, 6)),
                        false,
                        Some(UiAction::OpenAppleMusicStore),
                    );
                }
                let title_w = (rx - (cx + 18.0) - 10.0).max(140.0);
                r.draw_text(
                    "版本与兼容性",
                    RectF::new(cx + 18.0, cy, title_w, 48.0),
                    14.0,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                Self::draw_ipad_divider(r, cx, cw, cy + 48.0);

                // Status & Command Summary body
                match &compat_opt {
                    None => {
                        r.draw_text(
                            "正在检测…",
                            RectF::new(cx + 18.0, cy + 56.0, cw - 36.0, 20.0),
                            12.2,
                            500,
                            muted_56,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    Some(rep) if !rep.installed => {
                        r.draw_text(
                            "未安装 Apple Music",
                            RectF::new(cx + 18.0, cy + 56.0, cw - 36.0, 20.0),
                            12.4,
                            600,
                            Theme::signal_amber(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            "需要从 Microsoft Store 安装 Apple Music（1.1792 或更高版本）。",
                            RectF::new(cx + 18.0, cy + 78.0, cw - 36.0, 36.0),
                            11.5,
                            400,
                            muted_62,
                            TextAlign::Left,
                            false,
                            true,
                        );
                    }
                    Some(rep) if rep.is_outdated => {
                        let top_line = format!(
                            "{} · 版本较旧，已使用兼容模式",
                            rep.version_display()
                        );
                        r.draw_text(
                            &top_line,
                            RectF::new(cx + 18.0, cy + 56.0, cw - 36.0, 20.0),
                            12.4,
                            600,
                            Theme::signal_amber(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        r.draw_text(
                            "建议在 Microsoft Store 中将 Apple Music 更新至 1.1792 或更高版本。",
                            RectF::new(cx + 18.0, cy + 78.0, cw - 36.0, 36.0),
                            11.5,
                            400,
                            muted_62,
                            TextAlign::Left,
                            false,
                            true,
                        );
                        r.draw_text(
                            &rep.core_cmd_summary(),
                            RectF::new(cx + 18.0, cy + 118.0, cw - 36.0, 18.0),
                            11.2,
                            400,
                            muted_46,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                    Some(rep) => {
                        r.draw_text(
                            &rep.version_display(),
                            RectF::new(cx + 18.0, cy + 56.0, cw - 36.0, 20.0),
                            12.3,
                            500,
                            Theme::signal_green(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        let cmd_line = if rep.live_verified {
                            format!("{} · 已验证", rep.core_cmd_summary())
                        } else {
                            rep.core_cmd_summary()
                        };
                        r.draw_text(
                            &cmd_line,
                            RectF::new(cx + 18.0, cy + 78.0, cw - 36.0, 18.0),
                            11.4,
                            400,
                            muted_50,
                            TextAlign::Left,
                            true,
                            false,
                        );
                        if !rep.live_verified {
                            if let Some(note) = rep
                                .live_probe_note
                                .as_deref()
                                .filter(|n| !n.trim().is_empty())
                            {
                                r.draw_text(
                                    note,
                                    RectF::new(cx + 18.0, cy + 99.0, cw - 36.0, 18.0),
                                    11.2,
                                    400,
                                    muted_46,
                                    TextAlign::Left,
                                    true,
                                    false,
                                );
                            }
                        }
                    }
                }

                // Detailed Playback Mismatch Error Panel (attached inside card whenever mismatches exist)
                if let Some(latest) = self.recent_playback_mismatches.last().cloned() {
                    let div_y = cy + base_h;
                    Self::draw_ipad_divider(r, cx, cw, div_y);
                    let py = div_y + 10.0;

                    let mut ex = cx + cw - 18.0;
                    let clr_w = 100.0f32;
                    ex -= clr_w;
                    self.draw_ipad_pill_btn(
                        r,
                        RectF::new(ex, py, clr_w, 26.0),
                        "清除记录",
                        None,
                        true,
                        Some(UiAction::ClearPlaybackMismatchErrors),
                    );
                    let log_w = 118.0f32;
                    ex -= 6.0 + log_w;
                    self.draw_ipad_pill_btn(
                        r,
                        RectF::new(ex, py, log_w, 26.0),
                        "打开日志目录",
                        None,
                        false,
                        Some(UiAction::OpenLogsFolder),
                    );

                    // Error sub-header with crisp red indicator dot
                    r.fill_circle(cx + 23.0, py + 13.0, 4.2, Theme::accent());
                    let total_cnt =
                        mismatch_cnt.max(self.playback_mismatch_unread_count as usize);
                    let hdr_txt = format!(
                        "播放异常（{}）· {}",
                        total_cnt, latest.timestamp_display
                    );
                    r.draw_text(
                        &hdr_txt,
                        RectF::new(
                            cx + 34.0,
                            py,
                            (ex - (cx + 34.0) - 8.0).max(120.0),
                            26.0,
                        ),
                        12.8,
                        600,
                        if is_light {
                            Color::rgb(200, 20, 44)
                        } else {
                            Color::rgb(255, 105, 97)
                        },
                        TextAlign::Left,
                        true,
                        false,
                    );

                    let box_rect = RectF::new(cx + 18.0, py + 34.0, cw - 36.0, err_box_h);
                    r.fill_rounded_rect(box_rect, 10.0, Theme::accent().with_alpha(0.085));
                    r.stroke_rounded_rect(
                        box_rect,
                        10.0,
                        Theme::accent().with_alpha(0.26),
                        1.0,
                    );

                    let ix = box_rect.x + 12.0;
                    let iw = (box_rect.w - 24.0).max(120.0);
                    let mut iy = box_rect.y + 10.0;

                    let cmd_txt = if latest.err_code != 0 {
                        format!(
                            "指令：{}（{}）· 错误代码：{}",
                            latest.command_name, latest.command_id, latest.err_code
                        )
                    } else {
                        format!(
                            "指令：{}（{}）",
                            latest.command_name, latest.command_id
                        )
                    };
                    r.draw_text(
                        &cmd_txt,
                        RectF::new(ix, iy, iw, 18.0),
                        11.6,
                        500,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    iy += 20.0;

                    let exp_txt = format!(
                        "所选歌曲：{}",
                        Self::format_track_id_pair(
                            &latest.expected_title,
                            &latest.expected_adam_id
                        )
                    );
                    r.draw_text(
                        &exp_txt,
                        RectF::new(ix, iy, iw, 18.0),
                        11.4,
                        400,
                        Theme::ink(0.78),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    iy += 20.0;

                    let act_txt = format!(
                        "实际播放：{}",
                        Self::format_track_id_pair(
                            &latest.actual_title,
                            &latest.actual_adam_id
                        )
                    );
                    r.draw_text(
                        &act_txt,
                        RectF::new(ix, iy, iw, 18.0),
                        11.4,
                        400,
                        Theme::ink(0.78),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    iy += 22.0;

                    if !latest.summary.trim().is_empty() {
                        r.draw_text(
                            &latest.summary,
                            RectF::new(ix, iy, iw, 30.0),
                            11.8,
                            500,
                            if is_light {
                                Color::rgb(184, 24, 46)
                            } else {
                                Color::rgb(255, 168, 162)
                            },
                            TextAlign::Left,
                            false,
                            true,
                        );
                        iy += 32.0;
                    }

                    if !latest.detail.trim().is_empty() {
                        r.draw_text(
                            &latest.detail,
                            RectF::new(ix, iy, iw, 46.0),
                            11.1,
                            400,
                            muted_56,
                            TextAlign::Left,
                            false,
                            true,
                        );
                        iy += 48.0;
                    }

                    if mismatch_cnt > 1 {
                        let hist_txt = format!(
                            "最近 {} 条异常，完整记录见日志。",
                            mismatch_cnt
                        );
                        r.draw_text(
                            &hist_txt,
                            RectF::new(ix, iy, iw, 18.0),
                            10.8,
                            400,
                            muted_46,
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                }
            }
            y += sec_h;
        }
        y
    }

    fn draw_settings_subpage_audio(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let backend = self.settings.playback_backend;
        let bitperfect = backend.uses_native_stream_player();
        // Shown in full, so that an error or the summary after a track is never cut off.
        let status = if bitperfect {
            self.local_bitperfect_status_summary().0
        } else {
            String::new()
        };
        let status_h = if status.is_empty() {
            0.0
        } else {
            r.measure_wrapped_text_height(&status, (cw - 36.0).max(80.0), 11.6, 400)
                .ceil()
                + 12.0
        };
        let h = ROW_H * 2.0 + if bitperfect { NOTE_H + status_h } else { 0.0 };
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            let device_row = next(ROW_H);
            self.output_device_popover_anchor = device_row;
            let device = self.output_device_row_display_value();
            self.draw_ipad_value_row(
                r,
                device_row,
                "音频输出设备",
                &device,
                Some(if self.show_output_device_popover {
                    SfIcon::ChevronDown
                } else {
                    SfIcon::ChevronRight
                }),
                Some(UiAction::ToggleOutputDevicePopover),
            );
            if bitperfect {
                self.draw_settings_toggle_row(
                    r,
                    next(NOTE_H),
                    RowKind::Next,
                    SettingsToggleId::AudioLocalBitPerfect,
                    "无损直通",
                    "播放期间其他程序无法发声。",
                    self.settings.local_bitperfect_enabled,
                    UiAction::ToggleLocalBitPerfect,
                );
                if status_h > 0.0 {
                    let row = next(status_h);
                    r.draw_text(
                        &status,
                        RectF::new(cx + 18.0, row.y - 2.0, (cw - 36.0).max(80.0), row.h - 6.0),
                        11.6,
                        400,
                        Self::settings_note_color(),
                        TextAlign::Left,
                        false,
                        true,
                    );
                }
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::AudioSmtcPublish,
                "系统媒体控制发布 (SMTC)",
                "",
                self.settings.smtc_publish_enabled,
                UiAction::ToggleSmtcPublish,
            );
        }
        y += group_height("", h, 0.0);

        if backend == PlaybackBackend::AppleMusicNative {
            y = self.draw_apple_music_playback(r, cx, y, cw, view_h);
        }

        if on_screen(y, ROW_H, view_h) {
            let top = Self::draw_settings_card(r, cx, y, cw, "", ROW_H);
            self.draw_settings_entry_row(
                r,
                RectF::new(cx, top, cw, ROW_H),
                RowKind::First,
                Detail::SpatialAudio,
                state_label(self.settings.web_am_dolby_binaural),
            );
        }
        y + group_height("", ROW_H, 0.0)
    }

    fn draw_apple_music_playback(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let exclusive = self.settings.am_exclusive_enabled;
        let connected = self.agent_status.connected;
        let atmos = self.audio_prefs.dolby_atmos_setting;
        // Never reliable, so it is only offered while a value other than 自动 is stored.
        let show_atmos = atmos != 10;
        let h = 54.0
            + 54.0
            + 54.0
            + if connected { DEP_H } else { 0.0 }
            + NOTE_H
            + if exclusive { NOTE_H + DEP_H } else { 0.0 }
            + ROW_H * 2.0
            + if show_atmos { 54.0 } else { 0.0 };
        let header = "Apple Music";
        let group_h = group_height(header, h, 20.0);
        if !on_screen(y, group_h, view_h) {
            return y + group_h;
        }
        let cy = Self::draw_settings_card(r, cx, y, cw, header, h);
        let mut next = row_cursor(cx, cy, cw);
        let lossless = self.audio_prefs.lossless_enabled;
        let quality = self.audio_prefs.streaming_audio_quality;
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::First,
            "音频质量",
            380.0,
            [
                ("Hi-Res 24/192", lossless && quality == 20, true, 20),
                ("无损 24/48", lossless && quality == 15, true, 15),
                ("高质量 AAC", !lossless, false, 10),
            ]
            .map(|(label, on, lossless, quality)| {
                (label, on, UiAction::SetStreamingQuality { lossless, quality })
            }),
        );
        self.draw_source_download_quality_row(r, next(54.0), PlaybackBackend::AppleMusicNative);
        let builtin = self.settings.use_builtin_service;
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::Next,
            "播放方式",
            SEG_W,
            [
                ("内置播放服务", builtin, UiAction::SetUseBuiltinService(true)),
                ("Apple Music 应用", !builtin, UiAction::SetUseBuiltinService(false)),
            ],
        );
        if connected {
            self.draw_settings_button_row(
                r,
                next(DEP_H),
                RowKind::Dependent,
                "内置服务已连接",
                "",
                [("断开连接", Some(UiAction::DisconnectBuiltinService))],
            );
        }
        let exclusive_state = if exclusive {
            self.am_exclusive_status_summary().0
        } else {
            String::new()
        };
        self.draw_settings_toggle_row(
            r,
            next(NOTE_H),
            RowKind::Next,
            SettingsToggleId::AudioAmExclusive,
            "WASAPI 独占输出 (绕过 SRC)",
            &exclusive_state,
            exclusive,
            UiAction::ToggleAmExclusiveMode,
        );
        if exclusive {
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Dependent,
                SettingsToggleId::AudioAmExclusiveResample,
                "允许兼容转换",
                "设备不支持原始格式时进行转换。",
                self.settings.am_exclusive_allow_resampling,
                UiAction::ToggleAmExclusiveAllowResampling,
            );
            let buffer = self.settings.am_exclusive_hardware_buffer_ms;
            self.draw_settings_segmented_row(
                r,
                next(DEP_H),
                RowKind::Dependent,
                "独占硬件缓冲区",
                300.0,
                [("10 ms", 10), ("20 ms", 20), ("30 ms", 30), ("50 ms", 50)].map(|(label, ms)| {
                    (label, buffer == ms, UiAction::SetAmExclusiveHardwareBufferMs(ms))
                }),
            );
        }
        self.draw_settings_toggle_row(
            r,
            next(ROW_H),
            RowKind::Next,
            SettingsToggleId::AudioSoundCheck,
            "音量平衡",
            "",
            self.audio_prefs.sound_check_enabled,
            UiAction::ToggleSoundCheck,
        );
        self.draw_settings_toggle_row(
            r,
            next(ROW_H),
            RowKind::Next,
            SettingsToggleId::AudioCrossfade,
            "歌曲交叉渐入渐出",
            "",
            self.audio_prefs.crossfade_songs_enabled,
            UiAction::ToggleCrossfade,
        );
        if show_atmos {
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "杜比全景声",
                280.0,
                [("自动", 10), ("始终开启", 20), ("关闭", 30)]
                    .map(|(label, v)| (label, atmos == v, UiAction::SetAtmosMode(v))),
            );
        }
        Self::draw_ipad_section_footer(
            r,
            cx,
            cy + h,
            cw,
            "更改音频质量后，从下一首开始生效。",
            20.0,
        );
        y + group_h
    }

    fn draw_settings_spatial_audio(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let on = self.settings.web_am_dolby_binaural;
        let status = if on {
            crate::native_player::dolby_status_text()
        } else {
            String::new()
        };
        let h = NOTE_H
            + if on { 58.0 } else { 0.0 }
            + if status.is_empty() { 0.0 } else { NOTE_H };
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
        self.draw_settings_toggle_row(
            r,
            next(NOTE_H),
            RowKind::First,
            SettingsToggleId::WebAmDolbyBinaural,
            "杜比全景声",
            "仅适用于 Apple Music 网页/内置：解码杜比全景声 (E-AC-3)，按下方模式输出。",
            on,
            UiAction::ToggleWebAmDolbyBinaural,
        );
        if on {
            let mode = if self.settings.web_am_dolby_headphone_spatial {
                3u8
            } else if self.settings.web_am_dolby_passthrough {
                2u8
            } else if self.settings.web_am_dolby_speaker_mode {
                1u8
            } else {
                0u8
            };
            self.draw_settings_segmented_row(
                r,
                next(58.0),
                RowKind::Dependent,
                "输出模式",
                (cw - 140.0).clamp(360.0, 480.0),
                [
                    ("双耳渲染", mode == 0, UiAction::SetDolbyOutputMode(0)),
                    ("7.1.4 扬声器", mode == 1, UiAction::SetDolbyOutputMode(1)),
                    ("杜比直通", mode == 2, UiAction::SetDolbyOutputMode(2)),
                    ("耳机空间直通", mode == 3, UiAction::SetDolbyOutputMode(3)),
                ],
            );
        }
        if !status.is_empty() {
            let rr = next(NOTE_H);
            r.draw_text(
                &status,
                RectF::new(rr.x, rr.y, rr.w, rr.h),
                11.5,
                500,
                Theme::TEXT_SECONDARY,
                TextAlign::Left,
                true,
                false,
            );
        }
        y + group_height("", h, 0.0)
    }

    fn draw_settings_subpage_library(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let total_sources = self.settings.local_sources.len();
        let editor_open = self.nas_editor.open;
        let editor_h = match (editor_open, self.nas_editor.test_result.is_some()) {
            (false, _) => 0.0,
            (true, false) => 220.0,
            (true, true) => 242.0,
        };
        let header = "音乐";
        let h = ROW_H * 2.0
            + NOTE_H * total_sources as f32
            + editor_h
            + NOTE_H;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let status = if self.local_scanning {
                "正在扫描…".to_string()
            } else {
                self.local_home_summary.clone()
            };
            let sources = std::mem::take(&mut self.settings.local_sources);
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let r0 = next(ROW_H);
            if on_screen(r0.y, r0.h, view_h) {
                self.draw_settings_button_row(
                    r,
                    r0,
                    RowKind::First,
                    "音乐文件夹",
                    "",
                    [
                        ("打开音频文件", Some(UiAction::PickLocalAudioFiles)),
                        ("添加音乐文件夹", Some(UiAction::PickLocalFolder)),
                    ],
                );
            }
            for source in sources
                .iter()
                .filter(|s| s.kind == LocalSourceKind::LocalFolder)
            {
                let rr = next(NOTE_H);
                if !on_screen(rr.y, rr.h, view_h) {
                    continue;
                }
                self.draw_library_location_row(
                    r,
                    rr,
                    &source.name,
                    &source.path_or_url,
                    UiAction::RemoveLocalSource(source.id.clone()),
                );
            }
            let r_net = next(ROW_H);
            if on_screen(r_net.y, r_net.h, view_h) {
                self.draw_settings_button_row(
                    r,
                    r_net,
                    RowKind::Next,
                    "网络位置",
                    "",
                    [("添加网络位置", Some(UiAction::ToggleNasEditor))],
                );
            }
            if editor_open {
                self.draw_nas_editor(r, next(editor_h));
            }
            for source in sources
                .iter()
                .filter(|s| s.kind != LocalSourceKind::LocalFolder)
            {
                let rr = next(NOTE_H);
                if !on_screen(rr.y, rr.h, view_h) {
                    continue;
                }
                self.draw_library_location_row(
                    r,
                    rr,
                    &format!("{} · {}", source.kind.label(), source.name),
                    &source.path_or_url,
                    UiAction::RemoveLocalSource(source.id.clone()),
                );
            }
            let r_scan = next(NOTE_H);
            if on_screen(r_scan.y, r_scan.h, view_h) {
                self.draw_settings_button_row(
                    r,
                    r_scan,
                    RowKind::Next,
                    "重新扫描",
                    &status,
                    [("扫描", Some(UiAction::RescanLocalLibrary))],
                );
            }
            self.settings.local_sources = sources;
        }
        y += group_height(header, h, 0.0);

        let dirs_len = self.settings.lyrics_library_dirs.len();
        let header = "歌词";
        let h = NOTE_H + NOTE_H * dirs_len as f32;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let dirs = std::mem::take(&mut self.settings.lyrics_library_dirs);
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            self.draw_settings_button_row(
                r,
                next(NOTE_H),
                RowKind::First,
                "歌词文件夹",
                &format!("{} 份歌词", self.local_lyrics_indexed_count),
                [("添加歌词文件夹", Some(UiAction::PickLyricsLibraryDir))],
            );
            for dir in &dirs {
                let rr = next(NOTE_H);
                if !on_screen(rr.y, rr.h, view_h) {
                    continue;
                }
                let leaf = std::path::Path::new(dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(dir);
                self.draw_library_location_row(
                    r,
                    rr,
                    leaf,
                    dir,
                    UiAction::RemoveLyricsLibraryDir(dir.clone()),
                );
            }
            self.settings.lyrics_library_dirs = dirs;
        }
        y += group_height(header, h, 0.0);

        let y = self.draw_downloads_section(r, cx, y, cw, view_h);
        let y = self.draw_download_quality_card(r, cx, y, cw, view_h);
        self.draw_download_tag_options_card(r, cx, y, cw, view_h)
    }

    /// A folder or server under the row that adds them. Names and paths are shown as they are.
    fn draw_library_location_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        name: &str,
        path: &str,
        remove: UiAction,
    ) {
        self.draw_settings_button_row(
            r,
            row,
            RowKind::Dependent,
            "",
            "",
            [("移除", Some(UiAction::AskBefore(Box::new(remove))))],
        );
        let x = row.x + 42.0;
        let w = (row.right() - 18.0 - Self::settings_button_width(r, "移除") - 12.0 - x).max(80.0);
        for (text, dy, size, color) in [
            (name, 9.0, 13.0, Theme::text_primary()),
            (path, 29.0, 11.4, Self::settings_note_color()),
        ] {
            r.draw_text_raw(
                text,
                RectF::new(x, row.y + dy, w, 19.0),
                size,
                400,
                color,
                TextAlign::Left,
                true,
                false,
            );
        }
    }

    fn draw_nas_editor(&mut self, r: &mut D2DRenderer, area: RectF) {
        let (cx, cw) = (area.x + 24.0, area.w - 24.0);
        let is_light = Theme::is_light();
        let be_accent = PlaybackBackend::Local.accent_color();
        let mut cur_y = area.y + 4.0;
        let nas_kinds: [(&str, bool, UiAction); 3] = [
            (
                "SMB / 共享",
                self.nas_editor.kind == LocalSourceKind::SmbShare,
                UiAction::SetNasEditorKind(LocalSourceKind::SmbShare),
            ),
            (
                "WebDAV",
                self.nas_editor.kind == LocalSourceKind::WebDav,
                UiAction::SetNasEditorKind(LocalSourceKind::WebDav),
            ),
            (
                "Subsonic / Navidrome",
                self.nas_editor.kind == LocalSourceKind::Subsonic,
                UiAction::SetNasEditorKind(LocalSourceKind::Subsonic),
            ),
        ];
        self.draw_ipad_segmented(
            r,
            RectF::new(cx + 18.0, cur_y, cw - 36.0, 32.0),
            nas_kinds,
            12.0,
            false,
        );
        cur_y += 42.0;

        let path_ph = match self.nas_editor.kind {
            LocalSourceKind::SmbShare | LocalSourceKind::LocalFolder => {
                "路径或共享地址，例如 \\\\192.168.1.10\\music 或 Z:\\Music"
            }
            LocalSourceKind::WebDav => {
                "WebDAV 服务器地址，例如 https://nas.local:5006/music"
            }
            LocalSourceKind::Subsonic => {
                "Subsonic / Navidrome 地址，例如 http://192.168.1.10:4533"
            }
        };
        let fields_spec: [(u8, &str, String, bool); 3] = [
            (0, path_ph, self.nas_editor.path_or_url.clone(), false),
            (
                1,
                "用户名（可选）",
                self.nas_editor.username.clone(),
                false,
            ),
            (
                2,
                "密码（可选）",
                self.nas_editor.password.clone(),
                true,
            ),
        ];
        for (f_idx, placeholder, val, is_secret) in fields_spec {
            let fr = RectF::new(cx + 18.0, cur_y, cw - 36.0, 34.0);
            self.nas_editor.field_rects[f_idx as usize] = fr;
            let focused = self.nas_editor.focused_field == Some(f_idx);
            let hov = self.mouse_pos.1 >= self.settings_top_guard_y()
                && fr.contains(self.mouse_pos.0, self.mouse_pos.1);
            self.draw_settings_field_box(r, fr, focused);
            if val.is_empty() || !focused {
                let shown = if val.is_empty() {
                    placeholder.to_string()
                } else if is_secret {
                    "•".repeat(val.chars().count().min(32))
                } else {
                    val.clone()
                };
                r.draw_mono_text(
                    &shown,
                    fr.inset(12.0, 0.0),
                    12.0,
                    if val.is_empty() { 400 } else { 500 },
                    if !val.is_empty() {
                        Theme::text_primary()
                    } else if focused || hov {
                        Theme::text_secondary()
                    } else if is_light {
                        Theme::text_muted()
                    } else {
                        Color::rgba(255, 255, 255, 0.44)
                    },
                    TextAlign::Left,
                    true,
                );
            }
            if focused {
                self.draw_focused_text_field(
                    r,
                    TextFieldId::Nas(f_idx),
                    fr.inset(12.0, 0.0),
                    FieldTextStyle {
                        size: 12.0,
                        weight: 500,
                        color: Theme::text_primary(),
                        accent: Theme::accent(),
                        mono: true,
                    },
                );
            }
            self.hit_regions.push(HitRegion {
                rect: fr,
                action: UiAction::FocusNasField(f_idx),
            });
            cur_y += 42.0;
        }

        // Action buttons for inline NAS form
        let test_lbl = if self.nas_editor.testing {
            "测试中…"
        } else {
            "测试连接"
        };
        let mut fx = cx + 18.0;
        for (lbl, acc, act) in [
            (test_lbl, None, UiAction::TestNasConnection),
            ("保存并扫描", Some(be_accent), UiAction::SaveNasSource),
            ("取消", None, UiAction::ToggleNasEditor),
        ] {
            let bw = Self::settings_button_width(r, lbl);
            let br = RectF::new(fx, cur_y + 2.0, bw, 28.0);
            self.draw_ipad_pill_btn(r, br, lbl, acc, false, Some(act));
            fx += bw + 8.0;
        }
        cur_y += 38.0;
        if let Some((ok, ref msg)) = self.nas_editor.test_result {
            r.draw_text(
                &i18n::ui_label(msg),
                RectF::new(cx + 18.0, cur_y, cw - 36.0, 18.0),
                11.8,
                500,
                if ok {
                    Theme::signal_green()
                } else {
                    Theme::accent()
                },
                TextAlign::Left,
                true,
                false,
            );
        }
    }

    /// Buttons per row: all in one if their names fit, otherwise equal rows.
    fn theme_preset_columns(r: &mut D2DRenderer, w: f32) -> usize {
        let need = THEME_PRESETS
            .iter()
            .map(|p| r.measure_single_line_text_width(&i18n::translate_ui_text(p.name), 11.6, 600))
            .fold(0.0f32, f32::max)
            + 12.0
            + SWATCH_LABEL_X;
        [THEME_PRESETS.len(), 3]
            .into_iter()
            .find(|&n| Self::theme_preset_width(w, n) >= need)
            .unwrap_or(2)
    }

    fn theme_preset_width(w: f32, cols: usize) -> f32 {
        ((w - PRESET_GAP * (cols as f32 - 1.0)) / cols as f32).max(58.0)
    }

    fn draw_settings_subpage_appearance(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let top_guard = self.settings_top_guard_y();
        let surface = self.surface_style();
        let preset_cols = Self::theme_preset_columns(r, cw - 36.0);
        let preset_rows = THEME_PRESETS.len().div_ceil(preset_cols);
        let presets_h = 98.0 + (preset_rows as f32 - 1.0) * PRESET_ROW_STEP;
        let h = 56.0 * 2.0 + presets_h + Self::theme_color_block_height(false, self.accent_rgb_expanded);
        if on_screen(y, h, view_h) {
            let top = Self::draw_settings_card(r, cx, y, cw, "", h);
            let mode = self.settings.theme_mode;
            Self::draw_settings_row(r, RectF::new(cx, top, cw, 56.0), RowKind::First, "外观模式");
            let seg_w = (cw - 178.0).clamp(248.0, 356.0);
            self.draw_ipad_segmented_icons(
                r,
                RectF::new(cx + cw - 18.0 - seg_w, top + 10.0, seg_w, 36.0),
                [
                    (SfIcon::Sun, "浅色", AppThemeMode::Light),
                    (SfIcon::Monitor, "跟随系统", AppThemeMode::System),
                    (SfIcon::Moon, "深色", AppThemeMode::Dark),
                ]
                .map(|(icon, label, v)| (Some(icon), label, mode == v, UiAction::SetThemeMode(v))),
                12.2,
                false,
            );
            let py = top + 56.0;
            Self::draw_settings_row(r, RectF::new(cx, py, cw, 56.0), RowKind::Next, "表面材质");
            self.draw_ipad_segmented_icons(
                r,
                RectF::new(cx + cw - 18.0 - seg_w, py + 10.0, seg_w, 36.0),
                [
                    (SfIcon::SparklesOutline, UiSurfaceStyle::LiquidGlass),
                    (SfIcon::Layers, UiSurfaceStyle::FrostedGlass),
                    (SfIcon::SquareBox, UiSurfaceStyle::Solid),
                ]
                .map(|(icon, v)| {
                    (Some(icon), v.label(), surface == v, UiAction::SetUiSurfaceStyle(v))
                }),
                12.2,
                false,
            );
            let py = py + 56.0;
            Self::draw_settings_row(
                r,
                RectF::new(cx, py, cw, 56.0),
                RowKind::Next,
                "主题预设",
            );
            let active_pal = *self.settings.theme_palette(is_light);
                let preset_w = Self::theme_preset_width(cw - 36.0, preset_cols);
            let preset_y = py + 56.0;
                for (idx, preset) in THEME_PRESETS.iter().enumerate() {
                    let pr = RectF::new(
                        cx + 18.0 + (idx % preset_cols) as f32 * (preset_w + PRESET_GAP),
                        preset_y + (idx / preset_cols) as f32 * PRESET_ROW_STEP,
                        preset_w,
                        28.0,
                    );
                    let pal_p = preset.palette_for(is_light);
                    let active = active_pal == pal_p;
                    let hov = self.mouse_pos.1 >= top_guard
                        && pr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.fill_rounded_rect(
                        pr,
                        9.0,
                        if active {
                            Theme::accent_soft()
                        } else if hov {
                            Theme::control_fill_hover()
                        } else {
                            Theme::control_fill()
                        },
                    );
                    if active || !is_light {
                        r.stroke_rounded_rect_inset(
                            pr,
                            9.0,
                            if active {
                                Theme::accent().with_alpha(0.65)
                            } else {
                                Theme::control_border()
                            },
                            if active { 1.2 } else { 1.0 },
                        );
                    }
                    let dot_rgb = pal_p.effective_rgb(ThemeColorRole::Accent, is_light);
                    let dot_bg = pal_p.effective_rgb(ThemeColorRole::Canvas, is_light);
                    let name = i18n::translate_ui_text(preset.name);
                    let room = pr.w - 12.0 - SWATCH_LABEL_X;
                    let size = Self::fitting_size(r, &name, 11.6, 600, room, 9.0);
                    let name_w = r.measure_single_line_text_width(&name, size, 600).ceil();
                    let (swatch_x, label) = swatch_and_label(pr, name_w);
                    let cy = pr.center_y();
                    // The accent on the background it comes with.
                    r.fill_circle(swatch_x, cy, SWATCH_R, Color::rgb(dot_bg[0], dot_bg[1], dot_bg[2]));
                    r.stroke_circle(swatch_x, cy, SWATCH_R - 0.5, Theme::ink(0.20), 1.0);
                    r.fill_circle(swatch_x, cy, 3.6, Color::rgb(dot_rgb[0], dot_rgb[1], dot_rgb[2]));
                    r.draw_text(
                        &name,
                        label,
                        size,
                        if active { 600 } else { 500 },
                        if active {
                            Theme::accent()
                        } else {
                            Theme::text_primary()
                        },
                        TextAlign::Left,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: pr,
                        action: UiAction::ApplyThemePreset(idx),
                    });
                }
            let py = py + presets_h;
            Self::draw_ipad_divider(r, cx, cw, py);
            self.draw_theme_color_picker_block(
                r,
                cx,
                py,
                cw,
                ThemeColorTarget::Accent,
                "强调色",
                ACCENT_SWATCHES,
                false,
                self.accent_rgb_expanded,
            );
        }
        y += group_height("", h, 0.0);

        let h = ROW_H * 3.0;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::First, Detail::CustomColors, "");
            let background = match self.settings.custom_bg_mode {
                CustomBgMode::Default => "默认",
                CustomBgMode::SolidColor if self.settings.custom_bg_gradient_enabled => "渐变",
                CustomBgMode::SolidColor => "纯色",
                CustomBgMode::CustomMedia => "图片",
            };
            self.draw_settings_entry_row(
                r,
                next(ROW_H),
                RowKind::Next,
                Detail::AppBackground,
                background,
            );
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::Material, "");
        }
        y + group_height("", h, 0.0)
    }

    fn draw_settings_custom_colors(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let top_guard = self.settings_top_guard_y();
        // The accent colour has its own row on the first level.
        let role = match self.active_theme_role {
            ThemeColorRole::Accent => ThemeColorRole::Canvas,
            role => role,
        };
        let (title, swatches) = match (role, is_light) {
            (ThemeColorRole::Surface, true) => ("表面", SURFACE_SWATCHES_LIGHT),
            (ThemeColorRole::Surface, false) => ("表面", SURFACE_SWATCHES_DARK),
            (ThemeColorRole::Text, true) => ("文字", TEXT_SWATCHES_LIGHT),
            (ThemeColorRole::Text, false) => ("文字", TEXT_SWATCHES_DARK),
            (_, true) => ("背景", CANVAS_SWATCHES_LIGHT),
            (_, false) => ("背景", CANVAS_SWATCHES_DARK),
        };
        let h = 54.0 + Self::theme_color_block_height(false, self.accent_rgb_expanded);
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::First,
            "颜色",
            280.0,
            [
                ("背景", ThemeColorRole::Canvas),
                ("表面", ThemeColorRole::Surface),
                ("文字", ThemeColorRole::Text),
            ]
            .map(|(label, v)| (label, role == v, UiAction::SetActiveThemeRole(v))),
        );
        let block = next(h - 54.0);
        Self::draw_ipad_divider(r, cx, cw, block.y);
        self.draw_theme_color_picker_block(
            r,
            cx,
            block.y,
            cw,
            ThemeColorTarget::from_role(role),
            title,
            swatches,
            false,
            self.accent_rgb_expanded,
        );
        y += group_height("", h, 0.0);

        let packs: Vec<(String, String)> = self
            .plugins_ui
            .plugins
            .iter()
            .filter(|p| crate::plugins::theme_and_presets::is_loadable_theme_plugin(p))
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let hints = if self.settings.active_theme_pack_id.is_some() {
            crate::plugins::theme_and_presets::check_palettes_contrast(
                &self.settings.custom_theme_dark,
                &self.settings.custom_theme_light,
            )
            .len()
        } else {
            0
        };
        let is_default = self.settings.is_default_theme_styling();
        let packs_h = if packs.is_empty() { 0.0 } else { DEP_H };
        let hint_h = if hints == 0 { 0.0 } else { DEP_H };
        let reset_h = if is_default { 0.0 } else { NOTE_H };
        let h = NOTE_H + packs_h + hint_h + reset_h;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            let current = if let Some(name) = &self.settings.active_theme_pack_name {
                name.clone()
            } else if is_default {
                "默认".to_string()
            } else {
                "自定义".to_string()
            };
            self.draw_settings_button_row(
                r,
                next(NOTE_H),
                RowKind::First,
                "主题包",
                &current,
                [
                    ("导入…", Some(UiAction::ImportThemePackFile)),
                    ("导出…", Some(UiAction::ExportThemePackFile)),
                ],
            );
            if !packs.is_empty() {
                let row = next(packs_h);
                let mut chip_x = cx + 42.0;
                let max_x = cx + cw - 18.0;
                for (pid, name) in packs {
                    let active = self.settings.active_theme_pack_id.as_deref() == Some(pid.as_str());
                    let w = (r.measure_single_line_text_width(&name, 11.4, 550).ceil() + 24.0)
                        .clamp(64.0, 176.0);
                    if chip_x + w > max_x {
                        break;
                    }
                    let chip = RectF::new(chip_x, row.y + 8.0, w, 26.0);
                    let hov = self.mouse_pos.1 >= top_guard
                        && chip.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.fill_rounded_rect(
                        chip,
                        13.0,
                        if active {
                            Theme::accent_soft()
                        } else if hov {
                            Theme::control_fill_hover()
                        } else {
                            Theme::control_fill()
                        },
                    );
                    r.draw_text_raw(
                        &name,
                        chip.inset(8.0, 0.0),
                        11.4,
                        if active { 600 } else { 500 },
                        Theme::text_primary(),
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: chip,
                        action: UiAction::ApplyDiscoveredThemePlugin(pid),
                    });
                    chip_x += w + 8.0;
                }
            }
            if hints > 0 {
                let row = next(hint_h);
                Self::draw_settings_row(
                    r,
                    row,
                    RowKind::Dependent,
                    &format!("{hints} 项对比度偏低"),
                );
            }
            if !is_default {
                self.draw_settings_button_row(
                    r,
                    next(NOTE_H),
                    RowKind::Next,
                    "恢复默认主题",
                    "同时重置表面材质和应用背景。",
                    [("恢复默认", Some(UiAction::ApplyDefaultThemePack))],
                );
            }
        }
        y + group_height("", h, 0.0)
    }

    fn draw_settings_app_background(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let ios_blue = link_color();
        let muted_50 = Self::settings_note_color();
        let top_guard = self.settings_top_guard_y();
        let mode = self.settings.custom_bg_mode;
        let gradient = self.settings.custom_bg_gradient_enabled;
        let h = 54.0
            + DEP_H
            + match mode {
                CustomBgMode::Default => 0.0,
                CustomBgMode::SolidColor => {
                    DEP_H * 2.0 + 76.0 + 126.0 + if gradient { 52.0 + DEP_H * 2.0 } else { 0.0 }
                }
                CustomBgMode::CustomMedia => 76.0 + DEP_H * 6.0,
            };
        let mut py = Self::draw_settings_card(r, cx, y, cw, "", h);
        self.draw_settings_segmented_row(
            r,
            RectF::new(cx, py, cw, 54.0),
            RowKind::First,
            "应用背景",
            SEG_W,
            [
                (if is_light { "默认浅色" } else { "默认深黑" }, CustomBgMode::Default),
                ("纯色 / 渐变", CustomBgMode::SolidColor),
                ("图片 / 矢量", CustomBgMode::CustomMedia),
            ]
            .map(|(label, v)| (label, mode == v, UiAction::SetCustomBgMode(v))),
        );
        py += 54.0;
        let dim = self.settings.custom_bg_dim.clamp(0.0, 0.85);
        let dim_dragging = matches!(self.active_drag, Some(ActiveDrag::CustomBgDim(_)));
        match mode {
            CustomBgMode::Default => {}
            CustomBgMode::SolidColor => {
                self.draw_settings_toggle_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    SettingsToggleId::AppearanceCustomBgGradient,
                    "渐变",
                    "",
                    gradient,
                    UiAction::ToggleCustomBgGradient,
                );
                py += DEP_H;
                // The colours belong to the kind of background chosen above, as the rows around them.
                let (row_x, row_w) = (cx, cw);
                let (cx, cw) = (cx + 24.0, cw - 24.0);
                Self::draw_ipad_divider(r, cx, cw, py);
                if self.settings.custom_bg_gradient_enabled {
                    // Stop selector (`起点色 | 中间色 | 终点色`) + Mid toggle pill (52px)
                    let has_mid = self.settings.custom_bg_gradient_mid_color.is_some();
                    let mid_label = if has_mid { "移除中间色" } else { "+ 中间色" };
                    let mid_btn_w = Self::settings_button_width(r, mid_label).max(78.0);
                    let mid_btn_r =
                        RectF::new(cx + cw - 18.0 - mid_btn_w, py + 11.0, mid_btn_w, 30.0);
                    let mid_hov = self.mouse_pos.1 >= top_guard
                        && mid_btn_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                    r.fill_rounded_rect(
                        mid_btn_r,
                        9.0,
                        if has_mid {
                            Theme::accent_soft()
                        } else if mid_hov {
                            Theme::control_fill_hover()
                        } else {
                            Theme::control_fill()
                        },
                    );
                    if has_mid || !is_light {
                        r.stroke_rounded_rect_inset(
                            mid_btn_r,
                            9.0,
                            if has_mid {
                                Theme::accent().with_alpha(0.50)
                            } else {
                                Theme::control_border()
                            },
                            1.0,
                        );
                    }
                    r.draw_text(
                        mid_label,
                        mid_btn_r,
                        11.2,
                        500,
                        if has_mid {
                            Theme::accent()
                        } else {
                            Theme::text_secondary()
                        },
                        TextAlign::Center,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: mid_btn_r,
                        action: UiAction::ToggleCustomBgGradientMid,
                    });

                    // Gradient preview bar + stop segmented selector
                    let prev_bar = RectF::new(cx + 18.0, py + 15.0, 64.0, 22.0);
                    let sc = Color::rgb(
                        self.settings.custom_bg_color[0],
                        self.settings.custom_bg_color[1],
                        self.settings.custom_bg_color[2],
                    );
                    let ec = Color::rgb(
                        self.settings.custom_bg_gradient_end_color[0],
                        self.settings.custom_bg_gradient_end_color[1],
                        self.settings.custom_bg_gradient_end_color[2],
                    );
                    if let Some([mr, mg, mb]) = self.settings.custom_bg_gradient_mid_color {
                        let mc = Color::rgb(mr, mg, mb);
                        let half_w = prev_bar.w * 0.5;
                        let left_clip = RectF::new(prev_bar.x, prev_bar.y, half_w + 0.5, prev_bar.h);
                        let right_clip = RectF::new(prev_bar.x + half_w, prev_bar.y, half_w + 0.5, prev_bar.h);
                        r.push_clip(left_clip);
                        r.fill_linear_gradient_rect(
                            prev_bar,
                            8.0,
                            prev_bar.x,
                            prev_bar.center_y(),
                            prev_bar.x + half_w,
                            prev_bar.center_y(),
                            sc,
                            mc,
                        );
                        r.pop_clip();
                        r.push_clip(right_clip);
                        r.fill_linear_gradient_rect(
                            prev_bar,
                            8.0,
                            prev_bar.x + half_w,
                            prev_bar.center_y(),
                            prev_bar.right(),
                            prev_bar.center_y(),
                            mc,
                            ec,
                        );
                        r.pop_clip();
                    } else {
                        r.fill_linear_gradient_rect(
                            prev_bar,
                            8.0,
                            prev_bar.x,
                            prev_bar.center_y(),
                            prev_bar.right(),
                            prev_bar.center_y(),
                            sc,
                            ec,
                        );
                    }
                    r.stroke_rounded_rect(prev_bar, 8.0, Theme::ink(0.24), 1.0);

                    let stop_seg_x = prev_bar.right() + 12.0;
                    let stop_seg_w = (mid_btn_r.x - 10.0 - stop_seg_x).clamp(160.0, 260.0);
                    self.draw_ipad_segmented(
                        r,
                        RectF::new(stop_seg_x, py + 10.0, stop_seg_w, 32.0),
                        [
                            (
                                CustomBgGradientStop::Start.label(),
                                self.active_custom_bg_stop == CustomBgGradientStop::Start,
                                UiAction::SetCustomBgGradientStop(
                                    CustomBgGradientStop::Start,
                                ),
                            ),
                            (
                                CustomBgGradientStop::Mid.label(),
                                self.active_custom_bg_stop == CustomBgGradientStop::Mid,
                                UiAction::SetCustomBgGradientStop(
                                    CustomBgGradientStop::Mid,
                                ),
                            ),
                            (
                                CustomBgGradientStop::End.label(),
                                self.active_custom_bg_stop == CustomBgGradientStop::End,
                                UiAction::SetCustomBgGradientStop(
                                    CustomBgGradientStop::End,
                                ),
                            ),
                        ],
                        11.4,
                        false,
                    );
                    py += 52.0;
                    Self::draw_ipad_divider(r, cx, cw, py);
                }

                let active_rgb = self.active_custom_bg_stop_rgb();
                let [cr, cg, cb] = active_rgb;
                let preview_col = Color::rgb(cr, cg, cb);
                let hex_str = format!("#{cr:02X}{cg:02X}{cb:02X}");

                // Swatches + live color preview pill & #RRGGBB readout (76px)
                let swatch_hdr = if self.settings.custom_bg_gradient_enabled {
                    match self.active_custom_bg_stop {
                        CustomBgGradientStop::Start => "起点色",
                        CustomBgGradientStop::Mid => "中间色",
                        CustomBgGradientStop::End => "终点色",
                    }
                } else {
                    "颜色"
                };
                r.draw_text(
                    &i18n::ui_label(swatch_hdr),
                    RectF::new(cx + 18.0, py + 9.0, 210.0, 22.0),
                    13.6,
                    500,
                    Theme::ink(0.86),
                    TextAlign::Left,
                    true,
                    false,
                );
                let pill_w = 104.0f32;
                let pill_r = RectF::new(cx + cw - 18.0 - pill_w, py + 8.0, pill_w, 24.0);
                r.fill_rounded_rect(pill_r, 12.0, Theme::control_fill());
                r.stroke_rounded_rect(pill_r, 12.0, Theme::control_border(), 1.0);
                r.fill_circle(pill_r.x + 13.0, pill_r.center_y(), 7.0, preview_col);
                r.stroke_rounded_rect(
                    RectF::new(pill_r.x + 6.0, pill_r.center_y() - 7.0, 14.0, 14.0),
                    7.0,
                    Theme::ink(0.36),
                    1.0,
                );
                r.draw_mono_text(
                    &hex_str,
                    RectF::new(pill_r.x + 24.0, pill_r.y, pill_r.w - 30.0, pill_r.h),
                    11.5,
                    600,
                    Theme::text_primary(),
                    TextAlign::Center,
                    true,
                );

                let sw_sz = 26.0f32;
                let sw_gap = 12.0f32;
                let sw_y = py + 41.0;
                let mut sx = cx + 18.0;
                for (rgb, _name) in CUSTOM_BG_SWATCHES {
                    let sr = RectF::new(sx, sw_y, sw_sz, sw_sz);
                    let selected = active_rgb == rgb;
                    let hov = self.mouse_pos.1 >= top_guard
                        && sr.contains(self.mouse_pos.0, self.mouse_pos.1);
                    let col = Color::rgb(rgb[0], rgb[1], rgb[2]);
                    if selected {
                        r.fill_circle(
                            sr.center_x(),
                            sr.center_y(),
                            sw_sz * 0.5 + 2.5,
                            Theme::ink(0.88),
                        );
                        r.fill_circle(
                            sr.center_x(),
                            sr.center_y(),
                            sw_sz * 0.5 + 0.5,
                            Theme::card_surface(),
                        );
                    }
                    let sw_pad = if selected { 1.5 } else { 0.0 };
                    r.fill_circle(
                        sr.center_x(),
                        sr.center_y(),
                        sw_sz * 0.5 - sw_pad,
                        col,
                    );
                    r.stroke_rounded_rect_inset(
                        sr.inset(sw_pad, sw_pad),
                        sw_sz * 0.5 - sw_pad,
                        if hov && !selected {
                            Theme::ink(0.65)
                        } else {
                            Theme::ink(0.22)
                        },
                        1.0,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: sr.inset(-3.0, -3.0),
                        action: UiAction::SetCustomBgColor(rgb),
                    });
                    sx += sw_sz + sw_gap;
                }
                py += 76.0;
                Self::draw_ipad_divider(r, cx, cw, py);

                // R / G / B sliders (3 * 40.0 + 6.0 = 126px)
                let rgb_specs: [(&str, u8, Color, bool, fn(RectF) -> UiAction); 3] = [
                    (
                        "R",
                        cr,
                        Color::rgb(255, 69, 58),
                        matches!(self.active_drag, Some(ActiveDrag::CustomBgRed(_))),
                        UiAction::ScrubCustomBgRed,
                    ),
                    (
                        "G",
                        cg,
                        Color::rgb(48, 209, 88),
                        matches!(self.active_drag, Some(ActiveDrag::CustomBgGreen(_))),
                        UiAction::ScrubCustomBgGreen,
                    ),
                    (
                        "B",
                        cb,
                        Color::rgb(10, 132, 255),
                        matches!(self.active_drag, Some(ActiveDrag::CustomBgBlue(_))),
                        UiAction::ScrubCustomBgBlue,
                    ),
                ];
                let mut ry = py + 3.0;
                for (lbl, val, tint, dragging, mk_act) in rgb_specs {
                    r.draw_mono_text(
                        lbl,
                        RectF::new(cx + 18.0, ry, 24.0, 40.0),
                        12.8,
                        700,
                        tint,
                        TextAlign::Left,
                        true,
                    );
                    let bar_x = cx + 48.0;
                    let bar_w = (cw - 114.0).max(100.0);
                    let bar = RectF::new(bar_x, ry + 18.0, bar_w, 4.0);
                    let hit = RectF::new(bar.x - 6.0, ry + 5.0, bar.w + 12.0, 30.0);
                    self.draw_ipad_slider_tinted(
                        r,
                        bar,
                        hit,
                        (val as f32) / 255.0,
                        dragging,
                        tint,
                        mk_act(bar),
                    );
                    r.draw_mono_text(
                        &format!("{val:>3}"),
                        RectF::new(cx + cw - 58.0, ry, 40.0, 40.0),
                        12.2,
                        500,
                        Theme::ink(0.72),
                        TextAlign::Right,
                        true,
                    );
                    ry += 40.0;
                }
                py += 126.0;
                Self::draw_ipad_divider(r, cx, cw, py);
                if gradient {
                    let angle = self.settings.custom_bg_gradient_angle_deg.rem_euclid(360.0);
                    self.draw_settings_segmented_row(
                        r,
                        RectF::new(row_x, py, row_w, DEP_H),
                        RowKind::Dependent,
                        "渐变角度",
                        300.0,
                        [("0°", 0.0), ("45°", 45.0), ("90°", 90.0), ("135°", 135.0), ("180°", 180.0)]
                            .map(|(label, deg): (&str, f32)| {
                                (
                                    label,
                                    (angle - deg).abs() < 1.5,
                                    UiAction::SetCustomBgGradientAngle(deg),
                                )
                            }),
                    );
                    py += DEP_H;
                    self.draw_settings_slider_row(
                        r,
                        RectF::new(row_x, py, row_w, DEP_H),
                        RowKind::Dependent,
                        "自定义角度",
                        &format!("{angle:.0}°"),
                        angle / 360.0,
                        matches!(self.active_drag, Some(ActiveDrag::CustomBgGradientAngle(_))),
                        None,
                        UiAction::ScrubCustomBgGradientAngle,
                    );
                    py += DEP_H;
                }
            }
            CustomBgMode::CustomMedia => {
                let trimmed_path = self.settings.custom_bg_path.trim().to_string();
                let has_file = !trimmed_path.is_empty();
                let loaded_kind = r.loaded_custom_bg_media_kind();
                let kind = if loaded_kind != CustomBgMediaKind::None {
                    loaded_kind
                } else if has_file {
                    custom_bg::detect_media_kind_from_path(&trimmed_path)
                } else {
                    CustomBgMediaKind::None
                };
                let (kind_lbl, kind_col) = match kind {
                    CustomBgMediaKind::StaticImage => ("位图", ios_blue),
                    CustomBgMediaKind::AnimatedImage => ("动图", Theme::signal_green()),
                    CustomBgMediaKind::StaticSvg => ("矢量 SVG", Theme::signal_purple()),
                    CustomBgMediaKind::AnimatedSvg => ("动态 SVG", Theme::signal_amber()),
                    CustomBgMediaKind::Video => ("视频", Theme::accent()),
                    CustomBgMediaKind::None => ("", Theme::text_muted()),
                };

                r.draw_text(
                    "背景文件",
                    RectF::new(cx + 42.0, py + 11.0, 150.0, 24.0),
                    13.0,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                if !kind_lbl.is_empty() {
                    let title_w = r.measure_single_line_text_width(&i18n::ui_label("背景文件"), 13.0, 400);
                    let br = RectF::new(cx + 42.0 + title_w + 10.0, py + 13.0, 72.0, 20.0);
                    r.fill_rounded_rect(
                        br,
                        10.0,
                        kind_col.with_alpha(if is_light { 0.14 } else { 0.22 }),
                    );
                    r.stroke_rounded_rect(
                        br,
                        10.0,
                        kind_col.with_alpha(if is_light { 0.40 } else { 0.55 }),
                        1.0,
                    );
                    r.draw_text(
                        &i18n::ui_label(kind_lbl),
                        br.inset(4.0, 0.0),
                        10.8,
                        600,
                        kind_col.lerp(Theme::text_primary(), 0.35),
                        TextAlign::Center,
                        true,
                        false,
                    );
                }

                let pick_w = Self::settings_button_width(r, "选择文件");
                let clr_w = Self::settings_button_width(r, "清除");
                let right_edge = cx + cw - 18.0;
                if has_file {
                    let clr_r = RectF::new(right_edge - clr_w, py + 10.0, clr_w, 28.0);
                    let pick_r = RectF::new(clr_r.x - 8.0 - pick_w, py + 10.0, pick_w, 28.0);
                    self.draw_ipad_pill_btn(
                        r,
                        pick_r,
                        "选择文件",
                        Some(ios_blue),
                        false,
                        Some(UiAction::PickCustomBgFile),
                    );
                    self.draw_ipad_pill_btn(
                        r,
                        clr_r,
                        "清除",
                        None,
                        true,
                        Some(UiAction::ClearCustomBgFile),
                    );
                } else {
                    let pick_r = RectF::new(right_edge - pick_w, py + 10.0, pick_w, 28.0);
                    self.draw_ipad_pill_btn(
                        r,
                        pick_r,
                        "选择文件",
                        Some(ios_blue),
                        false,
                        Some(UiAction::PickCustomBgFile),
                    );
                }

                let file_disp = if has_file {
                    std::path::Path::new(&trimmed_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&trimmed_path)
                        .to_string()
                } else {
                    "支持图片、GIF、SVG 和 MP4。".to_string()
                };
                r.draw_text(
                    &file_disp,
                    RectF::new(cx + 42.0, py + 44.0, cw - 60.0, 20.0),
                    11.4,
                    400,
                    if has_file {
                        Theme::ink(0.74)
                    } else {
                        muted_50
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
                py += 76.0;
                let fit = self.settings.custom_bg_fit_mode;
                self.draw_settings_segmented_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    "显示模式",
                    220.0,
                    crate::custom_bg::CustomBgFitMode::all()
                        .map(|v| (v.label(), fit == v, UiAction::SetCustomBgFitMode(v))),
                );
                py += DEP_H;
                let scale = self.settings.custom_bg_scale.clamp(
                    crate::custom_bg::CUSTOM_BG_SCALE_MIN,
                    crate::custom_bg::CUSTOM_BG_SCALE_MAX,
                );
                let scale_span = crate::custom_bg::CUSTOM_BG_SCALE_MAX
                    - crate::custom_bg::CUSTOM_BG_SCALE_MIN;
                self.draw_settings_slider_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    "缩放",
                    &format!("{:.0}%", scale * 100.0),
                    (scale - crate::custom_bg::CUSTOM_BG_SCALE_MIN) / scale_span,
                    matches!(self.active_drag, Some(ActiveDrag::CustomBgScale(_))),
                    None,
                    UiAction::ScrubCustomBgScale,
                );
                py += DEP_H;
                let signed_pct = |v: f32| {
                    if v.abs() < 0.005 {
                        "0%".to_string()
                    } else {
                        format!("{:+.0}%", v * 100.0)
                    }
                };
                let ox = self.settings.custom_bg_offset_x.clamp(
                    -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                    crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                );
                self.draw_settings_slider_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    "X 轴",
                    &signed_pct(ox),
                    (ox + crate::custom_bg::CUSTOM_BG_OFFSET_MAX)
                        / (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX),
                    matches!(self.active_drag, Some(ActiveDrag::CustomBgOffsetX(_))),
                    None,
                    UiAction::ScrubCustomBgOffsetX,
                );
                py += DEP_H;
                let oy = self.settings.custom_bg_offset_y.clamp(
                    -crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                    crate::custom_bg::CUSTOM_BG_OFFSET_MAX,
                );
                self.draw_settings_slider_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    "Y 轴",
                    &signed_pct(oy),
                    (oy + crate::custom_bg::CUSTOM_BG_OFFSET_MAX)
                        / (2.0 * crate::custom_bg::CUSTOM_BG_OFFSET_MAX),
                    matches!(self.active_drag, Some(ActiveDrag::CustomBgOffsetY(_))),
                    None,
                    UiAction::ScrubCustomBgOffsetY,
                );
                py += DEP_H;
                let blur = self.settings.custom_bg_blur.clamp(0.0, 24.0);
                self.draw_settings_slider_row(
                    r,
                    RectF::new(cx, py, cw, DEP_H),
                    RowKind::Dependent,
                    "背景模糊",
                    &format!("{blur:.0} px"),
                    blur / 24.0,
                    matches!(self.active_drag, Some(ActiveDrag::CustomBgBlur(_))),
                    None,
                    UiAction::ScrubCustomBgBlur,
                );
                py += DEP_H;
            }
        }
        if mode != CustomBgMode::Default {
            self.draw_settings_slider_row(
                r,
                RectF::new(cx, py, cw, DEP_H),
                RowKind::Dependent,
                "背景变暗",
                &format!("{:.0}%", dim * 100.0),
                dim / 0.85,
                dim_dragging,
                None,
                UiAction::ScrubCustomBgDim,
            );
            py += DEP_H;
        }
        let transparency = self.settings.sidebar_transparency.clamp(0.0, 1.0);
        self.draw_settings_slider_row(
            r,
            RectF::new(cx, py, cw, DEP_H),
            RowKind::Dependent,
            "侧边栏透明度",
            &format!("{:.0}%", transparency * 100.0),
            transparency,
            matches!(self.active_drag, Some(ActiveDrag::SidebarTransparency(_))),
            None,
            UiAction::ScrubSidebarTransparency,
        );
        y + group_height("", h, 0.0)
    }

    pub(in crate::app_ui) fn liquid_glass_tuning(&self) -> LiquidGlassTuning {
        LiquidGlassTuning {
            style: self.settings.liquid_glass_style,
            refraction_strength: self.settings.liquid_glass_refraction,
            dispersion_strength: self.settings.liquid_glass_dispersion,
            opacity: self.settings.liquid_glass_opacity,
            blur_strength: self.settings.liquid_glass_blur,
            scatter_enabled: self.settings.liquid_glass_scatter,
            user_tint: self.settings.liquid_glass_tint_rgb.map(|rgb| GlassUserTint {
                rgb,
                alpha: self.settings.liquid_glass_tint_alpha,
            }),
        }
    }

    pub(in crate::app_ui) const APPLE_PARK_PREVIEW_CARD_H: f32 = 296.0;
    const APPLE_PARK_PREVIEW_CONTENT_H: f32 = 900.0;

    #[inline]
    pub(in crate::app_ui) fn apple_park_preview_card_size(cw: f32) -> (f32, f32) {
        ((cw - 32.0).max(200.0), Self::APPLE_PARK_PREVIEW_CARD_H)
    }

    fn apple_park_preview_fingerprint(
        &self,
        r: &D2DRenderer,
        card_w: f32,
        card_h: f32,
        local_mouse: (f32, f32),
    ) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let s = r.dpi_scale.max(1.0);
        let mut h = DefaultHasher::new();
        (card_w * s).round().to_bits().hash(&mut h);
        (card_h * s).round().to_bits().hash(&mut h);
        (s * 100.0).round().to_bits().hash(&mut h);
        Theme::is_light().hash(&mut h);
        self.surface_style().as_u8().hash(&mut h);
        self.settings.liquid_glass_style.as_u8().hash(&mut h);
        (self.settings.liquid_glass_refraction * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_dispersion * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_opacity * 100.0).round().to_bits().hash(&mut h);
        (self.settings.liquid_glass_blur * 100.0).round().to_bits().hash(&mut h);
        self.settings.liquid_glass_scatter.hash(&mut h);
        self.settings.liquid_glass_tint_rgb.hash(&mut h);
        (self.settings.liquid_glass_tint_alpha * 100.0).round().to_bits().hash(&mut h);
        self.settings.visual_render_tier.as_u8().hash(&mut h);
        self.settings.liquid_glass_shadow_enabled.hash(&mut h);
        self.settings.liquid_glass_button_hover_enabled.hash(&mut h);
        ((self.apple_park_preview_scroll_y * s).round() as i32).hash(&mut h);
        crate::i18n::active_language().hash(&mut h);
        if self.settings.liquid_glass_button_hover_enabled {
            (local_mouse.0.round() as i32).hash(&mut h);
            (local_mouse.1.round() as i32).hash(&mut h);
        }
        r.has_active_glass_motion().hash(&mut h);
        h.finish()
    }

    fn paint_apple_park_preview_contents(
        &self,
        r: &mut D2DRenderer,
        card_w: f32,
        card_h: f32,
        scroll_y: f32,
        local_mouse: (f32, f32),
    ) {
        use crate::d2d_renderer::AppleParkPreviewPhoto;
        let is_light = Theme::is_light();
        let body_bg = if is_light {
            Color::rgb(255, 255, 255)
        } else {
            Color::rgb(24, 25, 30)
        };
        let sub_card_bg = if is_light {
            Color::rgba(15, 23, 42, 0.045)
        } else {
            Color::rgba(255, 255, 255, 0.065)
        };
        let sub_card_border = if is_light {
            Color::rgba(0, 0, 0, 0.06)
        } else {
            Color::rgba(255, 255, 255, 0.09)
        };
        let glass_ink = if is_light {
            Color::rgb(29, 29, 31)
        } else {
            Color::rgb(255, 255, 255)
        };

        let full_rt = RectF::new(0.0, 0.0, card_w, card_h);
        r.fill_rect(full_rt, body_bg);

        let tx = 16.0;
        let tw = (card_w - 32.0).max(120.0);
        let oy = -scroll_y;

        // Section 1: Sunlit Apple Park Hero (y = 0..290)
        let hero_h = 200.0;
        let hero_rect = RectF::new(0.0, oy, card_w, hero_h);
        if hero_rect.bottom() > -20.0 && hero_rect.y < card_h + 20.0 {
            if !r.draw_apple_park_preview_photo_kind(AppleParkPreviewPhoto::Hero, hero_rect) {
                r.fill_linear_gradient_rect(
                    hero_rect,
                    0.0,
                    hero_rect.x,
                    hero_rect.y,
                    hero_rect.x,
                    hero_rect.bottom(),
                    Color::rgb(68, 148, 228),
                    Color::rgb(46, 98, 72),
                );
            }
            r.fill_linear_gradient_rect(
                RectF::new(0.0, hero_rect.bottom() - 34.0, card_w, 35.0),
                0.0,
                0.0,
                hero_rect.bottom() - 34.0,
                0.0,
                hero_rect.bottom(),
                body_bg.with_alpha(0.0),
                body_bg,
            );
        }
        let s1_y = oy + 208.0;
        if s1_y + 84.0 > -20.0 && s1_y < card_h + 20.0 {
            r.draw_text(
                "Apple Park",
                RectF::new(tx, s1_y, tw - 110.0, 24.0),
                18.0,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                "Cupertino, CA",
                RectF::new(tx + tw - 110.0, s1_y + 3.0, 110.0, 18.0),
                11.2,
                500,
                Theme::text_secondary(),
                TextAlign::Right,
                true,
                false,
            );
            r.draw_text(
                "加利福尼亚州库比蒂诺 · 环形生态园区",
                RectF::new(tx, s1_y + 24.0, tw, 18.0),
                11.8,
                600,
                Theme::accent(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                "环形曲面玻璃与大片原生橡树林融为一体，自然日光穿透通透立面，展现层次丰富的折射与模糊质感。",
                RectF::new(tx, s1_y + 44.0, tw, 36.0),
                11.2,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );
        }

        // Section 2: Key Architectural Metrics (y = 296..376)
        let s2_y = oy + 296.0;
        if s2_y + 80.0 > -20.0 && s2_y < card_h + 20.0 {
            let gap = 10.0;
            let pill_w = ((tw - gap * 2.0) / 3.0).max(60.0);
            for (idx, (val, lbl)) in [
                ("260,000 m²", "环形主楼"),
                ("9,000+", "原生橡树"),
                ("100%", "清洁能源"),
            ]
            .into_iter()
            .enumerate()
            {
                let pr = RectF::new(tx + idx as f32 * (pill_w + gap), s2_y, pill_w, 66.0);
                r.fill_rounded_rect(pr, 12.0, sub_card_bg);
                r.stroke_rounded_rect_inset(pr, 12.0, sub_card_border, 1.0);
                r.draw_text(
                    val,
                    RectF::new(pr.x + 8.0, pr.y + 12.0, pr.w - 16.0, 24.0),
                    15.0,
                    700,
                    Theme::text_primary(),
                    TextAlign::Center,
                    true,
                    false,
                );
                r.draw_text(
                    lbl,
                    RectF::new(pr.x + 8.0, pr.y + 38.0, pr.w - 16.0, 18.0),
                    11.0,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Center,
                    true,
                    false,
                );
            }
        }

        // Section 3: Curved Glass Pavilion (y = 384..608)
        let s3_y = oy + 384.0;
        if s3_y + 224.0 > -20.0 && s3_y < card_h + 20.0 {
            let arch_rect = RectF::new(tx, s3_y, tw, 162.0);
            let arch_rad = 14.0;
            let clipped_arch = r.push_rounded_clip(arch_rect, arch_rad);
            if !r.draw_apple_park_preview_photo_kind(AppleParkPreviewPhoto::Architecture, arch_rect) {
                r.fill_linear_gradient_rect(
                    arch_rect,
                    0.0,
                    arch_rect.x,
                    arch_rect.y,
                    arch_rect.right(),
                    arch_rect.bottom(),
                    Color::rgb(138, 188, 232),
                    Color::rgb(42, 62, 54),
                );
            }
            if clipped_arch {
                r.pop_layer();
            }
            r.stroke_rounded_rect_inset(arch_rect, arch_rad, sub_card_border, 1.0);
            r.draw_text(
                "曲面玻璃与自然采光",
                RectF::new(tx, s3_y + 170.0, tw, 20.0),
                13.8,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                "悬挑白色屋檐与深色竖框映照晴空与草坪，为液态玻璃提供丰富明暗边界折射。",
                RectF::new(tx, s3_y + 191.0, tw, 32.0),
                11.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );
        }

        // Section 4: Rainbow Arch Courtyard & Pond (y = 620..846)
        let s4_y = oy + 620.0;
        if s4_y + 226.0 > -20.0 && s4_y < card_h + 20.0 {
            let rb_rect = RectF::new(tx, s4_y, tw, 168.0);
            let rb_rad = 14.0;
            let clipped_rb = r.push_rounded_clip(rb_rect, rb_rad);
            if !r.draw_apple_park_preview_photo_kind(AppleParkPreviewPhoto::Rainbow, rb_rect) {
                r.fill_linear_gradient_rect(
                    rb_rect,
                    0.0,
                    rb_rect.x,
                    rb_rect.y,
                    rb_rect.right(),
                    rb_rect.bottom(),
                    Color::rgb(245, 118, 66),
                    Color::rgb(62, 128, 224),
                );
            }
            if clipped_rb {
                r.pop_layer();
            }
            r.stroke_rounded_rect_inset(rb_rect, rb_rad, sub_card_border, 1.0);
            r.draw_text(
                "彩虹拱门与中央林地",
                RectF::new(tx, s4_y + 176.0, tw, 20.0),
                13.8,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                "高饱和彩虹光谱与水面倒影穿行于浮层玻璃背后，直观呈现模糊半径与散光效果。",
                RectF::new(tx, s4_y + 197.0, tw, 32.0),
                11.0,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                false,
                true,
            );
        }

        // Section 5: Bottom breathing room so Section 4 clears the bottom floating bar
        let s5_y = oy + 854.0;
        if s5_y + 36.0 > -20.0 && s5_y < card_h + 20.0 {
            r.draw_text(
                "滑动对比亮部、暗部与高饱和色彩下的折射、模糊与散光表现",
                RectF::new(tx, s5_y, tw, 20.0),
                10.8,
                400,
                Theme::text_muted(),
                TextAlign::Center,
                true,
                false,
            );
        }

        // Single shared backdrop pyramid capture for ALL 5 pinned floating glass controls!
        let _ = r.snapshot_apple_park_preview_backdrop();

        // Pinned top floating Liquid Glass controls (refract actual scrolled preview pixels!)
        let back_r = RectF::new(14.0, 12.0, 34.0, 34.0);
        let search_top_r = RectF::new(card_w - 88.0, 12.0, 34.0, 34.0);
        let more_top_r = RectF::new(card_w - 48.0, 12.0, 34.0, 34.0);
        for (btn_r, ic, inset) in [
            (back_r, SfIcon::ChevronLeft, 9.0),
            (search_top_r, SfIcon::Search, 9.0),
            (more_top_r, SfIcon::MoreDots, 8.5),
        ] {
            r.draw_liquid_glass_floating_button(
                btn_r,
                btn_r.h * 0.5,
                GlassBtnVariant::Regular,
                false,
                false,
                local_mouse,
                false,
            );
            r.draw_icon(ic, btn_r.inset(inset, inset), glass_ink);
        }

        // Pinned bottom floating Liquid Glass pill bar + companion search orb
        let bar_h = 42.0;
        let bar_w = (card_w * 0.62).clamp(220.0, 340.0);
        let group_w = bar_w + 10.0 + bar_h;
        let bar_x = card_w * 0.5 - group_w * 0.5;
        let bar_y = card_h - 54.0;
        let bar_r = RectF::new(bar_x, bar_y, bar_w, bar_h);
        let orb_r = RectF::new(bar_r.right() + 10.0, bar_y, bar_h, bar_h);

        r.draw_liquid_glass(
            bar_r,
            bar_h * 0.5,
            18.0,
            Theme::glass_bar_fill(),
            Theme::glass_rim_light(),
            false,
        );
        let live_lbl = format!(
            "{} · {:.0}%",
            crate::i18n::translate_ui_text("液态玻璃"),
            clamp_liquid_glass_opacity(self.settings.liquid_glass_opacity) * 100.0
        );
        r.draw_icon(
            SfIcon::House,
            RectF::new(bar_r.x + 18.0, bar_r.center_y() - 8.5, 17.0, 17.0),
            glass_ink.with_alpha(0.86),
        );
        r.draw_text(
            &live_lbl,
            RectF::new(bar_r.x + 42.0, bar_r.y, (bar_r.w - 84.0).max(80.0), bar_r.h),
            12.2,
            600,
            glass_ink,
            TextAlign::Center,
            true,
            false,
        );
        r.draw_icon(
            SfIcon::Albums,
            RectF::new(bar_r.right() - 35.0, bar_r.center_y() - 8.5, 17.0, 17.0),
            glass_ink.with_alpha(0.86),
        );

        r.draw_liquid_glass_floating_button(
            orb_r,
            bar_h * 0.5,
            GlassBtnVariant::Regular,
            false,
            false,
            local_mouse,
            false,
        );
        r.draw_icon(SfIcon::Search, orb_r.inset(12.5, 12.5), glass_ink);

        // Subtle floating mini-scrollbar indicator on the right edge of the scrollable preview
        let max_s = (Self::APPLE_PARK_PREVIEW_CONTENT_H - card_h).max(0.0);
        if max_s > 1.0 {
            let track_y = 56.0;
            let track_h = (card_h - 118.0).max(40.0);
            let ratio = (card_h / Self::APPLE_PARK_PREVIEW_CONTENT_H).clamp(0.14, 0.90);
            let thumb_h = (track_h * ratio).max(26.0);
            let t = (scroll_y / max_s).clamp(0.0, 1.0);
            let thumb_r = RectF::new(card_w - 7.5, track_y + (track_h - thumb_h) * t, 3.5, thumb_h);
            r.fill_rounded_rect(
                thumb_r,
                1.75,
                if is_light {
                    Color::rgba(0, 0, 0, 0.28)
                } else {
                    Color::rgba(255, 255, 255, 0.36)
                },
            );
        }
    }

    /// Pre-bakes the scrollable Apple Park preview card offscreen strictly at clip/layer depth == 0.
    /// When inputs & scroll position are unchanged, returns immediately with 0 GPU work.
    pub(in crate::app_ui) fn prebake_apple_park_preview_if_needed(
        &mut self,
        r: &mut D2DRenderer,
        cw: f32,
        pointer_in_settings: (f32, f32),
        dt: f32,
    ) {
        let (card_w, card_h) = Self::apple_park_preview_card_size(cw);
        self.apple_park_preview_max_scroll_y = (Self::APPLE_PARK_PREVIEW_CONTENT_H - card_h).max(0.0);
        self.apple_park_preview_scroll_target_y = self
            .apple_park_preview_scroll_target_y
            .clamp(0.0, self.apple_park_preview_max_scroll_y);
        if self.settings.reduce_motion {
            self.apple_park_preview_scroll_y = self.apple_park_preview_scroll_target_y;
            self.apple_park_preview_scroll_vel_y = 0.0;
        } else {
            let omega = self.wheel.omega();
            step_scroll(
                &mut self.apple_park_preview_scroll_y,
                &mut self.apple_park_preview_scroll_vel_y,
                self.apple_park_preview_scroll_target_y,
                dt,
                omega,
            );
            self.apple_park_preview_scroll_y = self
                .apple_park_preview_scroll_y
                .clamp(0.0, self.apple_park_preview_max_scroll_y);
        }
        let local_mouse = if self.apple_park_preview_rect.w > 0.0
            && self
                .apple_park_preview_rect
                .contains(pointer_in_settings.0, pointer_in_settings.1)
        {
            (
                pointer_in_settings.0 - self.apple_park_preview_rect.x,
                pointer_in_settings.1 - self.apple_park_preview_rect.y,
            )
        } else {
            (-9999.0, -9999.0)
        };
        let fp = self.apple_park_preview_fingerprint(r, card_w, card_h, local_mouse);
        if r.has_cached_apple_park_preview(card_w, card_h, fp) {
            return;
        }
        if r.begin_apple_park_preview_bake(card_w, card_h) {
            self.paint_apple_park_preview_contents(
                r,
                card_w,
                card_h,
                self.apple_park_preview_scroll_y,
                local_mouse,
            );
            r.end_apple_park_preview_bake(fp);
        }
    }

    fn draw_liquid_glass_apple_park_preview(&mut self, r: &mut D2DRenderer, row: RectF) {
        let card = RectF::new(
            row.x + 16.0,
            row.y + 14.0,
            (row.w - 32.0).max(200.0),
            Self::APPLE_PARK_PREVIEW_CARD_H,
        );
        let card_rad = 18.0;
        let is_light = Theme::is_light();
        self.apple_park_preview_rect = card;
        self.apple_park_preview_max_scroll_y = (Self::APPLE_PARK_PREVIEW_CONTENT_H - card.h).max(0.0);
        self.hit_regions.push(HitRegion {
            rect: card,
            action: UiAction::DragAppleParkPreview(card),
        });

        if !r.draw_cached_apple_park_preview(card, card_rad) {
            // Fallback outline if rendered without a depth-0 prebake pass.
            let body_bg = if is_light {
                Color::rgb(255, 255, 255)
            } else {
                Color::rgb(24, 25, 30)
            };
            r.fill_rounded_rect(card, card_rad, body_bg);
        }
        r.stroke_rounded_rect_inset(
            card,
            card_rad,
            if is_light {
                Color::rgba(0, 0, 0, 0.08)
            } else {
                Color::rgba(255, 255, 255, 0.14)
            },
            1.0,
        );

        // Endpoint caption strip sitting cleanly between the preview card and the opacity slider.
        let cap_y = card.bottom() + 6.0;
        r.draw_text(
            "清透",
            RectF::new(card.x + 2.0, cap_y, 56.0, 16.0),
            10.8,
            500,
            Theme::text_muted(),
            TextAlign::Left,
            true,
            false,
        );
        r.draw_text(
            "滚轮或拖动预览页 · 实时对比折射、模糊与散光",
            RectF::new(card.x + 60.0, cap_y, (card.w - 120.0).max(100.0), 16.0),
            10.8,
            400,
            Theme::text_muted(),
            TextAlign::Center,
            true,
            false,
        );
        r.draw_text(
            "厚实",
            RectF::new(card.right() - 58.0, cap_y, 56.0, 16.0),
            10.8,
            500,
            Theme::text_muted(),
            TextAlign::Right,
            true,
            false,
        );
    }

    fn draw_settings_material(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let surface = self.surface_style();
        let percent = |v: f32| format!("{:.0}%", v * 100.0);
        if surface == UiSurfaceStyle::LiquidGlass {
            const PREVIEW_H: f32 = AppUi::APPLE_PARK_PREVIEW_CARD_H + 42.0;
            let header = UiSurfaceStyle::LiquidGlass.label();
            let tint_alpha = self.settings.liquid_glass_tint_rgb.is_some();
            let tint_h = Self::theme_color_block_height(tint_alpha, self.glass_tint_rgb_expanded);
            let h = PREVIEW_H + ROW_H * 2.0 + NOTE_H * 2.0 + 54.0 + ROW_H * 4.0 + tint_h;
            if on_screen(y, group_height(header, h, 0.0), view_h) {
                let mut next =
                    row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
                let prev_row = next(PREVIEW_H);
                self.draw_liquid_glass_apple_park_preview(r, prev_row);
                let opacity = clamp_liquid_glass_opacity(self.settings.liquid_glass_opacity);
                let op_step = |d: f32| {
                    UiAction::SetLiquidGlassOpacity(clamp_liquid_glass_opacity(
                        ((opacity * 20.0).round() + d) / 20.0,
                    ))
                };
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "液态玻璃不透明度",
                    &percent(opacity),
                    opacity,
                    matches!(self.active_drag, Some(ActiveDrag::LiquidGlassOpacity(_))),
                    Some((op_step(-1.0), op_step(1.0))),
                    UiAction::ScrubLiquidGlassOpacity,
                );
                let blur = clamp_liquid_glass_blur(self.settings.liquid_glass_blur);
                let blur_step = |d: f32| {
                    UiAction::SetLiquidGlassBlur(clamp_liquid_glass_blur(
                        ((blur * 20.0).round() + d) / 20.0,
                    ))
                };
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "背景模糊",
                    &percent(blur),
                    blur / crate::liquid_glass_gpu::MAX_LIQUID_GLASS_BLUR,
                    matches!(self.active_drag, Some(ActiveDrag::LiquidGlassBlur(_))),
                    Some((blur_step(-1.0), blur_step(1.0))),
                    UiAction::ScrubLiquidGlassBlur,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(NOTE_H),
                    RowKind::Next,
                    SettingsToggleId::AppearanceLiquidGlassScatter,
                    "背景模糊散光",
                    "开启宽范围环境模糊散光，关闭后画面更通透锐利",
                    self.settings.liquid_glass_scatter,
                    UiAction::ToggleLiquidGlassScatter,
                );
                let tier = self.settings.visual_render_tier;
                let row = next(NOTE_H);
                let seg_w = 240.0f32.min(cw * 0.42);
                Self::draw_settings_row_text(
                    r,
                    row,
                    RowKind::First,
                    "视觉渲染档位",
                    visual_render_tier_description(tier),
                    row.right() - 18.0 - seg_w - 12.0,
                );
                self.draw_ipad_segmented(
                    r,
                    RectF::new(row.right() - 18.0 - seg_w, row.center_y() - 16.0, seg_w, 32.0),
                    VisualRenderTier::all()
                        .map(|t| (t.label_zh(), tier == t, UiAction::SetVisualRenderTier(t))),
                    12.0,
                    false,
                );
                let style = self.settings.liquid_glass_style;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "液态玻璃风格",
                    300.0,
                    [
                        ("自适应", LiquidGlassStyle::Auto),
                        ("清透", LiquidGlassStyle::Clear),
                        ("磨砂", LiquidGlassStyle::Frosted),
                    ]
                    .map(|(label, v)| (label, style == v, UiAction::SetLiquidGlassStyle(v))),
                );
                let refraction = self.settings.liquid_glass_refraction.clamp(0.0, 1.8);
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "折射强度",
                    &percent(refraction),
                    refraction / 1.8,
                    matches!(self.active_drag, Some(ActiveDrag::LiquidGlassRefraction(_))),
                    None,
                    UiAction::ScrubLiquidGlassRefraction,
                );
                let dispersion = self.settings.liquid_glass_dispersion.clamp(0.0, 2.0);
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "色散强度",
                    &percent(dispersion),
                    dispersion / 2.0,
                    matches!(self.active_drag, Some(ActiveDrag::LiquidGlassDispersion(_))),
                    None,
                    UiAction::ScrubLiquidGlassDispersion,
                );
                let tint = next(tint_h);
                Self::draw_ipad_divider(r, cx, cw, tint.y);
                self.draw_theme_color_picker_block(
                    r,
                    cx,
                    tint.y,
                    cw,
                    ThemeColorTarget::GlassTint,
                    "液态玻璃底色",
                    GLASS_TINT_SWATCHES,
                    tint_alpha,
                    self.glass_tint_rgb_expanded,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::AppearanceLiquidGlassShadow,
                    "液态玻璃阴影",
                    "",
                    self.settings.liquid_glass_shadow_enabled,
                    UiAction::ToggleLiquidGlassShadow,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::AppearanceLiquidGlassButtonHover,
                    "液态玻璃悬停效果",
                    "",
                    self.settings.liquid_glass_button_hover_enabled,
                    UiAction::ToggleLiquidGlassButtonHover,
                );
            }
            y += group_height(header, h, 0.0);
        } else if surface == UiSurfaceStyle::FrostedGlass {
            let header = UiSurfaceStyle::FrostedGlass.label();
            let h = ROW_H * 2.0 + 54.0 * 2.0;
            if on_screen(y, group_height(header, h, 0.0), view_h) {
                let mut next =
                    row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
                let (lo, hi) = (
                    d2d_renderer::MIN_FROSTED_GLASS_OPACITY,
                    d2d_renderer::MAX_FROSTED_GLASS_OPACITY,
                );
                let opacity = clamp_frosted_glass_opacity(self.settings.frosted_glass_opacity);
                let step = |d: f32| {
                    UiAction::SetFrostedGlassOpacity(clamp_frosted_glass_opacity(
                        ((opacity * 20.0).round() + d) / 20.0,
                    ))
                };
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::First,
                    "毛玻璃不透明度",
                    &percent(opacity),
                    (opacity - lo) / (hi - lo).max(0.01),
                    matches!(self.active_drag, Some(ActiveDrag::FrostedGlassOpacity(_))),
                    Some((step(-1.0), step(1.0))),
                    UiAction::ScrubFrostedGlassOpacity,
                );
                let (lo, hi) = (
                    d2d_renderer::MIN_FROSTED_GLASS_RESOLUTION,
                    d2d_renderer::MAX_FROSTED_GLASS_RESOLUTION,
                );
                let res = clamp_frosted_glass_resolution(self.settings.frosted_glass_resolution);
                let step = |d: f32| {
                    UiAction::SetFrostedGlassResolution(clamp_frosted_glass_resolution(
                        ((res * 20.0).round() + d) / 20.0,
                    ))
                };
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "毛玻璃分辨率",
                    &percent(res),
                    (res - lo) / (hi - lo).max(0.01),
                    matches!(self.active_drag, Some(ActiveDrag::FrostedGlassResolution(_))),
                    Some((step(-1.0), step(1.0))),
                    UiAction::ScrubFrostedGlassResolution,
                );
                let light_in_dark = self.settings.frosted_glass_border_light_in_dark;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "深色模式描边",
                    180.0,
                    [("黑色", false), ("浅色", true)].map(|(label, v)| {
                        (
                            label,
                            light_in_dark == v,
                            UiAction::SetFrostedGlassBorderLightInDark(v),
                        )
                    }),
                );
                let light_in_light = self.settings.frosted_glass_border_light_in_light;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "浅色模式描边",
                    180.0,
                    [("深色", false), ("浅色", true)].map(|(label, v)| {
                        (
                            label,
                            light_in_light == v,
                            UiAction::SetFrostedGlassBorderLightInLight(v),
                        )
                    }),
                );
            }
            y += group_height(header, h, 0.0);
        }

        let header = "侧栏与窗口";
        let bar_glass_h = if surface == UiSurfaceStyle::Solid { 0.0 } else { ROW_H };
        let h = ROW_H * 4.0 + bar_glass_h + 54.0 + DEP_H + ROW_H + NOTE_H;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::AppearanceSidebarButtonsRecessed,
                "侧栏按钮凹陷样式",
                "",
                self.settings.sidebar_buttons_recessed,
                UiAction::ToggleSidebarButtonsRecessed,
            );
            if bar_glass_h > 0.0 {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::AppearanceSearchBarGlass,
                    "搜索栏使用材质效果",
                    "",
                    self.settings.search_bar_glass_enabled,
                    UiAction::ToggleSearchBarGlass,
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::AppearanceSearchBarRecessed,
                "搜索栏凹陷样式",
                "",
                self.settings.search_bar_recessed,
                UiAction::ToggleSearchBarRecessed,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::AppearanceSidebarFooterShowUserProfile,
                "侧栏底部显示头像与昵称",
                "",
                self.settings.sidebar_footer_show_user_profile,
                UiAction::ToggleSidebarFooterShowUserProfile,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::AppearanceSidebarFooterCapsuleButton,
                "侧栏底部按钮使用胶囊样式",
                "",
                self.settings.sidebar_footer_capsule_button,
                UiAction::ToggleSidebarFooterCapsuleButton,
            );
            let radius = self.settings.window_corner_radius.clamp(0.0, 28.0);
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "窗口圆角",
                260.0,
                [("直角", 0.0), ("默认", 12.0), ("大", 22.0)].map(|(label, v): (&str, f32)| {
                    (label, (radius - v).abs() < 0.45, UiAction::SetWindowCornerRadius(v))
                }),
            );
            self.draw_settings_slider_row(
                r,
                next(DEP_H),
                RowKind::Dependent,
                "圆角大小",
                &format!("{radius:.0} px"),
                radius / 28.0,
                matches!(self.active_drag, Some(ActiveDrag::WindowCornerRadius(_))),
                None,
                UiAction::ScrubWindowCornerRadius,
            );
            let anim_spd = clamp_animation_speed(self.settings.animation_speed);
            self.draw_settings_slider_row(
                r,
                next(ROW_H),
                RowKind::Next,
                "动画速度",
                &format!("{anim_spd:.1}x"),
                (anim_spd - 0.5) / 1.5,
                matches!(self.active_drag, Some(ActiveDrag::AnimationSpeed(_))),
                Some((
                    UiAction::SetAnimationSpeed((anim_spd - 0.1).max(0.5)),
                    UiAction::SetAnimationSpeed((anim_spd + 0.1).min(2.0)),
                )),
                UiAction::ScrubAnimationSpeed,
            );
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                SettingsToggleId::AppearanceTaskbarAlbumArtPreview,
                "任务栏缩略图显示专辑封面",
                "同时作用于任务栏悬停预览与 Alt+Tab 切换缩略图。",
                self.settings.taskbar_album_art_preview,
                UiAction::ToggleTaskbarAlbumArtPreview,
            );
        }
        y += group_height(header, h, 0.0);

        let bar_header = "播放控制栏";
        let bar_h = ROW_H + NOTE_H * 3.0;
        if on_screen(y, group_height(bar_header, bar_h, 0.0), view_h) {
            let mut next = row_cursor(
                cx,
                Self::draw_settings_card(r, cx, y, cw, bar_header, bar_h),
                cw,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::AppearancePlayerBarShowProgressTime,
                "进度条两侧显示时间",
                "",
                self.settings.player_bar_show_progress_time,
                UiAction::TogglePlayerBarShowProgressTime,
            );
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                SettingsToggleId::AppearancePlayerBarVolumeExpanded,
                "音量调节默认展开",
                "关闭时，将指针移到音量图标上即可调节。",
                self.settings.player_bar_volume_expanded,
                UiAction::TogglePlayerBarVolumeExpanded,
            );
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                SettingsToggleId::AppearancePlayerBarToggleGlow,
                "发光",
                "开启后，关闭的开关为灰色，开启的开关为白色并发光。",
                self.settings.player_bar_toggle_glow,
                UiAction::TogglePlayerBarToggleGlow,
            );
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                SettingsToggleId::AppearanceUseStarLikeIcon,
                "使用星标替代红心收藏",
                "开启后网易云音乐等平台统一使用 Apple Music 风格的星星图标",
                self.settings.use_star_like_icon,
                UiAction::ToggleUseStarLikeIcon,
            );
        }
        y + group_height(bar_header, bar_h, 0.0)
    }

    fn draw_settings_subpage_lyrics(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let header = "歌词页";
        let h = ROW_H * 5.0;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let (lo, hi) = (
                d2d_renderer::LYRICS_FONT_SCALE_MIN,
                d2d_renderer::LYRICS_FONT_SCALE_MAX,
            );
            let scale = self.settings.lyrics_font_style.lyrics_font_scale.clamp(lo, hi);
            self.draw_settings_slider_row(
                r,
                next(ROW_H),
                RowKind::First,
                "字号",
                &format!("{}%", (scale * 100.0).round() as u32),
                (scale - lo) / (hi - lo),
                matches!(self.active_drag, Some(ActiveDrag::LyricsFontScale(_))),
                Some((
                    UiAction::SetLyricsFontScale((scale - 0.05).max(lo)),
                    UiAction::SetLyricsFontScale((scale + 0.05).min(hi)),
                )),
                UiAction::ScrubLyricsFontScale,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsImmersive,
                "沉浸模式",
                "",
                self.settings.lyrics_immersive_mode,
                UiAction::ToggleLyricsImmersiveMode,
            );
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::Typography, "");
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::Motion, "");
            self.draw_settings_entry_row(
                r,
                next(ROW_H),
                RowKind::Next,
                Detail::QualityBadge,
                state_label(self.settings.lyrics_audio_quality_badge.enabled),
            );
        }
        y += group_height(header, h, 0.0);

        if on_screen(y, ROW_H, view_h) {
            let top = Self::draw_settings_card(r, cx, y, cw, "", ROW_H);
            self.draw_settings_entry_row(
                r,
                RectF::new(cx, top, cw, ROW_H),
                RowKind::First,
                Detail::DesktopLyrics,
                state_label(self.settings.desktop_lyrics_enabled),
            );
        }
        y += group_height("", ROW_H, 0.0);

        self.draw_lyrics_view_and_presets(r, cx, y, cw, view_h)
    }

    fn draw_lyrics_view_and_presets(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let engine_safe_mode = self
            .plugins_ui
            .effective_safe_mode()
            .bypass_third_party_plugins;
        let engine_effective = self
            .settings
            .lyrics_view_engine
            .effective_engine(engine_safe_mode);
        let engine_options =
            crate::plugins::lyrics_canvas::list_available_engines_from_snapshot(
                &self.plugins_ui.plugins,
                engine_safe_mode,
            );
        let engine_max_w = (cw - 36.0).max(160.0);
        let mut engine_chips: Vec<(
            f32,
            f32,
            f32,
            String,
            crate::plugins::lyrics_canvas::LyricsViewEngine,
            bool,
        )> = Vec::with_capacity(engine_options.len());
        let mut chip_rx = 0.0f32;
        let mut chip_ry = 0.0f32;
        for opt in &engine_options {
            let selected = opt.engine == engine_effective;
            let lbl = if opt.is_showcase {
                let name = opt.label.split(" (").next().unwrap_or(&opt.label);
                i18n::translate_ui_text(&format!("{name} · 示例")).into_owned()
            } else if opt.engine.is_builtin() {
                i18n::translate_ui_text(&opt.label).into_owned()
            } else {
                format!("{} ({})", opt.label, opt.engine.kind_label_zh())
            };
            let tw = r
                .measure_single_line_text_width(&lbl, 11.8, if selected { 600 } else { 500 })
                .ceil();
            let chip_w = (tw + 26.0).min(engine_max_w).max(76.0);
            if chip_rx > 0.0 && chip_rx + chip_w > engine_max_w {
                chip_rx = 0.0;
                chip_ry += 36.0;
            }
            engine_chips.push((chip_rx, chip_ry, chip_w, lbl, opt.engine.clone(), selected));
            chip_rx += chip_w + 8.0;
        }
        let engine_chips_h = chip_ry + 28.0 + 12.0;
        let engine_safe_note_h =
            if engine_safe_mode && !self.settings.lyrics_view_engine.is_builtin() {
                30.0f32
            } else {
                0.0f32
            };
        let engine_h = 44.0 + engine_chips_h + engine_safe_note_h;
        let discovered_lyrics_plugins: Vec<(String, String)> = self
            .plugins_ui
            .plugins
            .iter()
            .filter(|p| crate::plugins::theme_and_presets::is_loadable_lyrics_preset_plugin(p))
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let presets_h = if discovered_lyrics_plugins.is_empty() {
            0.0
        } else {
            DEP_H
        };
        let lyr_top_guard = self.settings_top_guard_y();
        let header = "其他";
        let h = engine_h + ROW_H + presets_h;
        let group_h = group_height(header, h, 0.0);
        if !on_screen(y, group_h, view_h) {
            return y + group_h;
        }
        let cy = Self::draw_settings_card(r, cx, y, cw, header, h);
        Self::draw_settings_row(
            r,
            RectF::new(cx, cy, cw, 44.0),
            RowKind::First,
            "歌词视图引擎",
        );
        let chips_base_y = cy + 44.0;
        for (rx, oy, chip_w, lbl, eng, selected) in engine_chips {
            let cr = RectF::new(cx + 18.0 + rx, chips_base_y + oy, chip_w, 28.0);
            let hov = self.mouse_pos.1 >= lyr_top_guard
                && cr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let (bg, border, fg) = if selected {
                (
                    Theme::accent().with_alpha(if is_light { 0.14 } else { 0.24 }),
                    Theme::accent().with_alpha(0.75),
                    if is_light {
                        Theme::accent()
                    } else {
                        Color::rgb(255, 255, 255)
                    },
                )
            } else {
                (
                    if hov {
                        Theme::control_fill_hover()
                    } else {
                        Theme::control_fill()
                    },
                    Theme::control_border(),
                    Theme::text_primary(),
                )
            };
            r.fill_rounded_rect(cr, 14.0, bg);
            if selected || !is_light {
                r.stroke_rounded_rect(cr, 14.0, border, 1.0);
            }
            r.draw_text_raw(
                &lbl,
                cr.inset(10.0, 0.0),
                11.8,
                if selected { 600 } else { 500 },
                fg,
                TextAlign::Center,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: cr,
                action: UiAction::SetLyricsViewEngine(eng),
            });
        }
        if engine_safe_note_h > 0.0 {
            let all_opts =
                crate::plugins::lyrics_canvas::list_available_engines_from_snapshot(
                    &self.plugins_ui.plugins,
                    false,
                );
            let saved_lbl = crate::plugins::lyrics_canvas::display_label_for_engine(
                &self.settings.lyrics_view_engine,
                &all_opts,
            );
            r.draw_text(
                &format!("安全模式下使用内置原生，原设置“{saved_lbl}”已保留"),
                RectF::new(
                    cx + 18.0,
                    chips_base_y + engine_chips_h - 6.0,
                    engine_max_w,
                    24.0,
                ),
                11.6,
                400,
                Theme::signal_amber(),
                TextAlign::Left,
                true,
                false,
            );
        }
        let mut next = row_cursor(cx, cy + engine_h, cw);
        self.draw_settings_button_row(
            r,
            next(ROW_H),
            RowKind::Next,
            "歌词预设",
            "",
            [
                ("导入…", Some(UiAction::ImportLyricsPresetFile)),
                ("导出…", Some(UiAction::ExportLyricsPresetFile)),
            ],
        );
        if presets_h > 0.0 {
            let row = next(presets_h);
            let mut chip_x = cx + 42.0;
            for (pid, name) in discovered_lyrics_plugins {
                let w = (r.measure_single_line_text_width(&name, 11.4, 550).ceil() + 24.0)
                    .clamp(58.0, 176.0);
                if chip_x + w > cx + cw - 18.0 {
                    break;
                }
                let chip = RectF::new(chip_x, row.y + 8.0, w, 26.0);
                let hov = self.mouse_pos.1 >= lyr_top_guard
                    && chip.contains(self.mouse_pos.0, self.mouse_pos.1);
                r.fill_rounded_rect(
                    chip,
                    13.0,
                    if hov {
                        Theme::control_fill_hover()
                    } else {
                        Theme::control_fill()
                    },
                );
                r.draw_text_raw(
                    &name,
                    chip.inset(8.0, 0.0),
                    11.4,
                    500,
                    Theme::text_primary(),
                    TextAlign::Center,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: chip,
                    action: UiAction::ApplyDiscoveredLyricsPlugin(pid),
                });
                chip_x += w + 8.0;
            }
        }
        y + group_h
    }

    fn draw_settings_typography(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let language_h = self.language_font_height(cw);
        let h = 78.0 + ROW_H * 2.0 + NOTE_H * 2.0 + language_h + 54.0;
        let mut ry = Self::draw_settings_card(r, cx, y, cw, "", h);
        let style = self.settings.lyrics_font_style.clone();
        let weight = style.weight_preset();
        Self::draw_settings_row(r, RectF::new(cx, ry, cw, 40.0), RowKind::First, "字重");
        r.draw_mono_text(
            &weight.as_u16().to_string(),
            RectF::new(cx + cw - 78.0, ry + 10.0, 60.0, 20.0),
            11.8,
            500,
            Self::settings_note_color(),
            TextAlign::Right,
            true,
        );
        self.draw_ipad_segmented(
            r,
            RectF::new(cx + 18.0, ry + 37.0, cw - 36.0, 32.0),
            d2d_renderer::LyricsFontWeightPreset::ALL
                .map(|v| (v.label_zh(), weight == v, UiAction::SetLyricsFontWeight(v))),
            11.6,
            false,
        );
        ry += 78.0;
        self.draw_settings_toggle_row(
            r,
            RectF::new(cx, ry, cw, ROW_H),
            RowKind::Next,
            SettingsToggleId::LyricsItalic,
            "斜体",
            "",
            style.lyrics_font_italic,
            UiAction::ToggleLyricsFontItalic,
        );
        ry += ROW_H;
        for (title, custom, family, path, import, reset) in [
            (
                "中文字体",
                style.has_custom_font(),
                &style.lyrics_custom_font_family,
                &style.lyrics_custom_font_path,
                UiAction::ImportLyricsCustomFont,
                UiAction::ResetLyricsCustomFont,
            ),
            (
                "西文字体",
                style.has_latin_custom_font(),
                &style.lyrics_latin_custom_font_family,
                &style.lyrics_latin_custom_font_path,
                UiAction::ImportLyricsLatinCustomFont,
                UiAction::ResetLyricsLatinCustomFont,
            ),
        ] {
            let name = if !custom {
                "系统默认".to_string()
            } else if family.trim().is_empty() {
                std::path::Path::new(path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("自定义字体")
                    .to_string()
            } else {
                family.trim().to_string()
            };
            let row = RectF::new(cx, ry, cw, NOTE_H);
            let import = ("导入字体…", Some(import));
            if custom {
                let reset = ("恢复默认", Some(reset));
                self.draw_settings_button_row(
                    r,
                    row,
                    RowKind::Next,
                    title,
                    &name,
                    [import, reset],
                );
            } else {
                self.draw_settings_button_row(r, row, RowKind::Next, title, &name, [import]);
            }
            ry += NOTE_H;
        }
        Self::draw_ipad_divider(r, cx, cw, ry);
        self.draw_language_font_settings(r, cx, ry, cw);
        ry += language_h;
        let spacing = self.settings.lyrics_latin_letter_spacing;
        self.draw_settings_segmented_row(
            r,
            RectF::new(cx, ry, cw, 54.0),
            RowKind::Next,
            "西文字间距",
            SEG_W,
            [
                ("标准 (0 px)", LyricsLatinLetterSpacing::Standard),
                ("紧凑 (-1 px)", LyricsLatinLetterSpacing::Compact),
                ("更紧 (-2 px)", LyricsLatinLetterSpacing::Tighter),
            ]
            .map(|(label, v)| (label, spacing == v, UiAction::SetLyricsLatinLetterSpacing(v))),
        );
        ry += 54.0;
        self.draw_settings_toggle_row(
            r,
            RectF::new(cx, ry, cw, ROW_H),
            RowKind::Next,
            SettingsToggleId::LyricsHideTradTrans,
            "繁体歌词隐藏翻译",
            "",
            self.settings.lyrics_auto_hide_trad_zh_translation,
            UiAction::ToggleLyricsAutoHideTradZhTranslation,
        );
        y + group_height("", h, 0.0)
    }

    fn draw_settings_lyrics_motion(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let header = "新版歌词";
        let legacy_on = !self.settings.lyrics_blossom_motion;
        let bh = ROW_H + if !legacy_on { 54.0 * 3.0 + ROW_H * 2.0 } else { 0.0 };
        let b_group_h = group_height(header, bh, 18.0);
        if on_screen(y, b_group_h, view_h) {
            let cy = Self::draw_settings_card(r, cx, y, cw, header, bh);
            let mut next = row_cursor(cx, cy, cw);
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::LyricsBlossomMotion,
                "启用旧版歌词动效",
                "",
                legacy_on,
                UiAction::ToggleLyricsBlossomMotion,
            );
            if !legacy_on {
                let lift_lv = self
                    .settings
                    .lyrics_blossom_lift_level
                    .min(crate::lyrics_blossom::BLOSSOM_LIFT_LEVEL_MAX);
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "上浮档位",
                    320.0,
                    [
                        ("2dp", 0u8),
                        ("3dp", 1),
                        ("4dp", 2),
                        ("5dp", 3),
                        ("6dp", 4),
                    ]
                    .map(|(label, v)| (label, lift_lv == v, UiAction::SetLyricsBlossomLiftLevel(v))),
                );
                let emph_ver = self.settings.lyrics_blossom_emphasis_version;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "强调风格",
                    280.0,
                    [
                        ("v0 基础", crate::lyrics_blossom::BlossomEmphasisVersion::V0),
                        (
                            "v1 叠加高潮",
                            crate::lyrics_blossom::BlossomEmphasisVersion::V1,
                        ),
                    ]
                    .map(|(label, v)| {
                        (
                            label,
                            emph_ver == v,
                            UiAction::SetLyricsBlossomEmphasisVersion(v),
                        )
                    }),
                );
                let glow_boost =
                    crate::lyrics_blossom::clamp_glow_boost(self.settings.lyrics_blossom_glow_boost);
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "高光强度",
                    &format!("{glow_boost:.1}×"),
                    glow_boost / crate::lyrics_blossom::BLOSSOM_GLOW_BOOST_MAX,
                    matches!(self.active_drag, Some(ActiveDrag::LyricsBlossomGlowBoost(_))),
                    None,
                    UiAction::ScrubLyricsBlossomGlowBoost,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBlossomBaseGlow,
                    "基础文字发光",
                    "",
                    self.settings.lyrics_blossom_base_glow,
                    UiAction::ToggleLyricsBlossomBaseGlow,
                );
                let echo_mode = self.settings.lyrics_blossom_echo_mode;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "残影回声",
                    260.0,
                    [
                        ("关闭", crate::lyrics_blossom::BlossomEchoMode::Off),
                        ("自动", crate::lyrics_blossom::BlossomEchoMode::Auto),
                        ("强制", crate::lyrics_blossom::BlossomEchoMode::Force),
                    ]
                    .map(|(label, v)| (label, echo_mode == v, UiAction::SetLyricsBlossomEchoMode(v))),
                );
            }
            Self::draw_ipad_section_footer(
                r,
                cx,
                cy + bh,
                cw,
                "默认使用新版歌词动效，开启后切回旧版逐字动画与强调效果",
                18.0,
            );
        }
        y += b_group_h;

        if legacy_on {
            let header = "强调";
            let auto = self.settings.lyrics_auto_emphasis;
            let h = ROW_H * 2.0 + if auto { DEP_H } else { 0.0 } + 54.0;
            if on_screen(y, group_height(header, h, 0.0), view_h) {
                let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
                let tagged = self.settings.lyrics_tagged_emphasis_fx;
                self.draw_emphasis_effect_row(
                    r,
                    next(ROW_H),
                    RowKind::First,
                    "标注强调的效果",
                    [tagged.glow, tagged.scale, tagged.float_lift],
                    false,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsAutoEmphasis,
                    "自动强调歌词",
                    "",
                    auto,
                    UiAction::ToggleLyricsAutoEmphasis,
                );
                if auto {
                    let fx = self.settings.lyrics_auto_emphasis_fx;
                    self.draw_emphasis_effect_row(
                        r,
                        next(DEP_H),
                        RowKind::Dependent,
                        "自动强调的效果",
                        [fx.glow, fx.scale, fx.float_lift],
                        true,
                    );
                }
                let effect = self.settings.lyrics_non_emphasis_effect;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "非强调歌词效果",
                    SEG_W,
                    [
                        ("关闭", NonEmphasisLyricsEffect::None),
                        ("仅发光", NonEmphasisLyricsEffect::GlowOnly),
                        ("仅放大", NonEmphasisLyricsEffect::ScaleOnly),
                        ("发光 + 放大", NonEmphasisLyricsEffect::Both),
                    ]
                    .map(|(label, v)| (label, effect == v, UiAction::SetLyricsNonEmphasisEffect(v))),
                );
            }
            y += group_height(header, h, 0.0);

            let header = "逐字动画";
            let h = ROW_H * 5.0 + 54.0;
            if on_screen(y, group_height(header, h, 0.0), view_h) {
                let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
                let lift = self.settings.lyrics_lift_distance;
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::First,
                    "上浮距离",
                    300.0,
                    [
                        ("轻柔", LyricsLiftDistance::Small),
                        ("适中", LyricsLiftDistance::Medium),
                        ("明显", LyricsLiftDistance::Large),
                    ]
                    .map(|(label, v)| (label, lift == v, UiAction::SetLyricsLiftDistance(v))),
                );
                let s = &self.settings;
                for (id, title, on, action) in [
                    (
                        SettingsToggleId::LyricsLatinByWord,
                        "西文按词律动",
                        s.lyrics_latin_by_word,
                        UiAction::ToggleLyricsLatinByWord,
                    ),
                    (
                        SettingsToggleId::LyricsLatinFloat,
                        "长单词逐字母浮动",
                        s.lyrics_latin_long_word_float,
                        UiAction::ToggleLyricsLatinLongWordFloat,
                    ),
                    (
                        SettingsToggleId::LyricsFrontierWave,
                        "进度波浪效果",
                        s.lyrics_frontier_wave,
                        UiAction::ToggleLyricsFrontierWave,
                    ),
                    (
                        SettingsToggleId::LyricsCjkShear,
                        "中日文字形变",
                        s.lyrics_cjk_wave_shear,
                        UiAction::ToggleLyricsCjkWaveShear,
                    ),
                    (
                        SettingsToggleId::LyricsEndHoldGlow,
                        "行末单词渐亮",
                        s.lyrics_end_hold_glow,
                        UiAction::ToggleLyricsEndHoldGlow,
                    ),
                ] {
                    self.draw_settings_toggle_row(
                        r,
                        next(ROW_H),
                        RowKind::Next,
                        id,
                        title,
                        "",
                        on,
                        action,
                    );
                }
            }
            y += group_height(header, h, 0.0);
        }

        let header = "背景与清晰度";
        let style = self.settings.lyrics_backdrop_style;
        let cfg = self.settings.lyrics_backdrop.clamped();
        let is_blossom = style == LyricsBackdropStyle::Blossom;
        let is_latent = style == LyricsBackdropStyle::Latent;
        let smooth = self.settings.lyrics_antialiasing_enabled;
        let disable_blur = self.settings.lyrics_disable_blur;
        let backdrop_h = if is_blossom {
            ROW_H * 10.0
                + 108.0
                + if cfg.audio_reactivity { DEP_H * 2.0 } else { 0.0 }
                + if !cfg.auto_scrim { DEP_H } else { 0.0 }
                + if !cfg.auto_blur { DEP_H } else { 0.0 }
        } else if is_latent {
            ROW_H
        } else {
            0.0
        };
        let h = 54.0
            + backdrop_h
            + ROW_H
            + if disable_blur { 0.0 } else { ROW_H }
            + ROW_H
            + if smooth { DEP_H } else { 0.0 };
        let group_h = group_height(header, h, 20.0);
        if on_screen(y, group_h, view_h) {
            let cy = Self::draw_settings_card(r, cx, y, cw, header, h);
            let mut next = row_cursor(cx, cy, cw);
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::First,
                "背景样式",
                300.0,
                LyricsBackdropStyle::ALL.map(|v| {
                    (
                        v.label(),
                        style == v,
                        UiAction::SetLyricsBackdropStyle(v),
                    )
                }),
            );
            if is_blossom {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropAudio,
                    "音频律动",
                    "",
                    cfg.audio_reactivity,
                    UiAction::ToggleLyricsBackdropAudio,
                );
                if cfg.audio_reactivity {
                    self.draw_settings_toggle_row(
                        r,
                        next(DEP_H),
                        RowKind::Dependent,
                        SettingsToggleId::LyricsBackdropVolumeNorm,
                        "音量归一化 (AGC)",
                        "",
                        cfg.volume_norm,
                        UiAction::ToggleLyricsBackdropVolumeNorm,
                    );
                    let sens_lo = crate::lyrics_backdrop_gpu::SENSITIVITY_MIN;
                    let sens_hi = crate::lyrics_backdrop_gpu::SENSITIVITY_MAX;
                    self.draw_settings_slider_row(
                        r,
                        next(DEP_H),
                        RowKind::Dependent,
                        "律动灵敏度",
                        &format!("{:.2}×", cfg.sensitivity),
                        (cfg.sensitivity - sens_lo) / (sens_hi - sens_lo),
                        matches!(self.active_drag, Some(ActiveDrag::LyricsBackdropSensitivity(_))),
                        None,
                        UiAction::ScrubLyricsBackdropSensitivity,
                    );
                }
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "阶段视图",
                    280.0,
                    BackdropStageView::ALL.map(|v| {
                        (v.label(), cfg.stage == v, UiAction::SetLyricsBackdropStage(v))
                    }),
                );
                self.draw_settings_segmented_row(
                    r,
                    next(54.0),
                    RowKind::Next,
                    "网格预设",
                    360.0,
                    [
                        ("自动", 0u8),
                        ("P1", 1),
                        ("P2", 2),
                        ("P3", 3),
                        ("P4", 4),
                        ("P5", 5),
                    ]
                    .map(|(label, v)| {
                        (
                            label,
                            cfg.mesh_preset == v,
                            UiAction::SetLyricsBackdropPreset(v),
                        )
                    }),
                );
                let spd_lo = crate::lyrics_backdrop_gpu::SPEED_MUL_MIN;
                let spd_hi = crate::lyrics_backdrop_gpu::SPEED_MUL_MAX;
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "旋转速度倍率",
                    &format!("{:.2}×", cfg.speed_mul),
                    (cfg.speed_mul - spd_lo) / (spd_hi - spd_lo),
                    matches!(self.active_drag, Some(ActiveDrag::LyricsBackdropSpeed(_))),
                    None,
                    UiAction::ScrubLyricsBackdropSpeed,
                );
                let sat_lo = crate::lyrics_backdrop_gpu::BASE_SAT_MIN;
                let sat_hi = crate::lyrics_backdrop_gpu::BASE_SAT_MAX;
                self.draw_settings_slider_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "基础饱和度",
                    &format!("{:.2}", cfg.base_saturation),
                    (cfg.base_saturation - sat_lo) / (sat_hi - sat_lo),
                    matches!(self.active_drag, Some(ActiveDrag::LyricsBackdropSaturation(_))),
                    None,
                    UiAction::ScrubLyricsBackdropSaturation,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropAutoScrim,
                    "自动压暗强度",
                    "",
                    cfg.auto_scrim,
                    UiAction::ToggleLyricsBackdropAutoScrim,
                );
                if !cfg.auto_scrim {
                    let scr_lo = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MIN;
                    let scr_hi = crate::lyrics_backdrop_gpu::MANUAL_SCRIM_MAX;
                    self.draw_settings_slider_row(
                        r,
                        next(DEP_H),
                        RowKind::Dependent,
                        "手动压暗强度",
                        &format!("{:.2}", cfg.manual_scrim),
                        (cfg.manual_scrim - scr_lo) / (scr_hi - scr_lo),
                        matches!(self.active_drag, Some(ActiveDrag::LyricsBackdropManualScrim(_))),
                        None,
                        UiAction::ScrubLyricsBackdropManualScrim,
                    );
                }
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropAutoBlur,
                    "自动模糊半径",
                    "",
                    cfg.auto_blur,
                    UiAction::ToggleLyricsBackdropAutoBlur,
                );
                if !cfg.auto_blur {
                    let blr_lo = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MIN;
                    let blr_hi = crate::lyrics_backdrop_gpu::MANUAL_BLUR_MAX;
                    self.draw_settings_slider_row(
                        r,
                        next(DEP_H),
                        RowKind::Dependent,
                        "手动模糊半径",
                        &format!("{:.1}", cfg.manual_blur),
                        (cfg.manual_blur - blr_lo) / (blr_hi - blr_lo),
                        matches!(self.active_drag, Some(ActiveDrag::LyricsBackdropManualBlur(_))),
                        None,
                        UiAction::ScrubLyricsBackdropManualBlur,
                    );
                }
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropRetro,
                    "复古横屏风格",
                    "",
                    cfg.retro_style,
                    UiAction::ToggleLyricsBackdropRetro,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropReduceMotion,
                    "减弱背景动态",
                    "",
                    cfg.reduce_motion,
                    UiAction::ToggleLyricsBackdropReduceMotion,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropPortraitScrim,
                    "竖屏渐变遮罩",
                    "",
                    cfg.portrait_scrim,
                    UiAction::ToggleLyricsBackdropPortraitScrim,
                );
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropWireframe,
                    "显示网格线框",
                    "",
                    cfg.wireframe,
                    UiAction::ToggleLyricsBackdropWireframe,
                );
                self.draw_settings_button_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    "恢复背景默认参数",
                    "",
                    [("恢复默认", Some(UiAction::ResetLyricsBackdropDefaults))],
                );
            } else if is_latent {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBackdropAudio,
                    "音频律动",
                    "",
                    cfg.audio_reactivity,
                    UiAction::ToggleLyricsBackdropAudio,
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDisableBlur,
                "关闭歌词模糊",
                "",
                disable_blur,
                UiAction::ToggleLyricsDisableBlur,
            );
            if !disable_blur {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::LyricsBlurDownsample,
                    "降低未唱歌词清晰度",
                    "",
                    self.settings.lyrics_blur_downsample,
                    UiAction::ToggleLyricsBlurDownsample,
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsAntialiasingEnabled,
                "歌词页抗锯齿",
                "",
                smooth,
                UiAction::ToggleLyricsAntialiasing,
            );
            if smooth {
                use d2d_renderer::LyricsAntialiasingMode as Mode;
                let mode = self.settings.lyrics_antialiasing_mode;
                self.draw_settings_segmented_row(
                    r,
                    next(DEP_H),
                    RowKind::Dependent,
                    "抗锯齿性能档位",
                    360.0,
                    [
                        ("低性能 (轻量)", Mode::Low),
                        ("均衡 (TAA)", Mode::Balanced),
                        ("高性能 (MSAA)", Mode::High),
                    ]
                    .map(|(label, v)| (label, mode == v, UiAction::SetLyricsAntialiasingMode(v))),
                );
            }
            Self::draw_ipad_section_footer(
                r,
                cx,
                cy + h,
                cw,
                if disable_blur {
                    "关闭未唱歌词的景深模糊效果并降低显卡占用"
                } else if is_blossom {
                    "所有歌词背景参数均实时生效，自动压暗与自动模糊会在切歌或有无歌词时平滑过渡。"
                } else if is_latent {
                    "像素矩阵由 AudioLink 着色器实时渲染。"
                } else {
                    "轻量背景使用经典低开销渲染，不支持音频律动。"
                },
                20.0,
            );
        }
        y + group_h
    }

    fn draw_emphasis_effect_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        on: [bool; 3],
        auto_detected: bool,
    ) {
        Self::draw_settings_row(r, row, kind, title);
        let mut right = row.right() - 18.0;
        for (effect, label) in [(0u8, "发光"), (1, "放大"), (2, "浮动")].into_iter().rev() {
            let w = Self::settings_button_width(r, label).max(64.0);
            self.draw_ipad_pill_btn(
                r,
                RectF::new(right - w, row.center_y() - 13.0, w, 26.0),
                label,
                on[effect as usize].then(link_color),
                false,
                Some(UiAction::ToggleLyricsEmphasisFx {
                    auto_detected,
                    effect,
                }),
            );
            right -= w + 8.0;
        }
    }

    fn draw_settings_quality_badge(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        _view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let ios_blue = link_color();
        let qcfg = self.settings.lyrics_audio_quality_badge;
        // The rows below each choose how an element looks, so they follow whether it is drawn.
        let icon_rows = if qcfg.show_icon { 3.0 } else { 0.0 };
        let h = ROW_H
            + if qcfg.enabled {
                48.0 * (5.0 + icon_rows)
            } else {
                0.0
            };
        let cy = Self::draw_settings_card(r, cx, y, cw, "", h);
        self.draw_settings_toggle_row(
            r,
            RectF::new(cx, cy, cw, ROW_H),
            RowKind::First,
            SettingsToggleId::LyricsAudioQualityBadge,
            "显示音质标识",
            "",
            qcfg.enabled,
            UiAction::ToggleLyricsAudioQualityBadge,
        );
        if qcfg.enabled {
            let mut ry = cy + ROW_H;
            let q_lbl_col = Theme::text_secondary();
            let q_accent = ios_blue;
            let row = |ry: f32| RectF::new(cx, ry, cw, 48.0);

            Self::draw_settings_row(r, row(ry), RowKind::Dependent, "显示内容");
            let mut right = cx + cw - 18.0;
            for (idx, label, on) in [
                (0u8, "编码格式", qcfg.show_codec),
                (1, "规格", qcfg.show_spec),
                (2, "码率", qcfg.show_bitrate),
            ]
            .into_iter()
            .rev()
            {
                let w = Self::settings_button_width(r, label).max(64.0);
                self.draw_ipad_pill_btn(
                    r,
                    RectF::new(right - w, ry + 11.0, w, 26.0),
                    label,
                    on.then_some(q_accent),
                    false,
                    Some(UiAction::ToggleLyricsQualityField(idx)),
                );
                right -= w + 8.0;
            }
            ry += 48.0;

            self.draw_settings_toggle_row(
                r,
                row(ry),
                RowKind::Dependent,
                SettingsToggleId::LyricsQualityShowIcon,
                "显示音质图标",
                "",
                qcfg.show_icon,
                UiAction::ToggleLyricsQualityShowIcon,
            );
            ry += 48.0;

            if qcfg.show_icon {
                let st_pill_w = 74.0f32;
                let st_pill_gap = 6.0f32;
                let st_total_w = st_pill_w * 4.0 + st_pill_gap * 3.0;
                for (row_lbl, tier, current_style, is_hires) in [
                    (
                        "无损图标样式",
                        d2d_renderer::AudioQualityTier::Lossless,
                        qcfg.lossless_icon_style,
                        false,
                    ),
                    (
                        "高解析度无损图标样式",
                        d2d_renderer::AudioQualityTier::HiResLossless,
                        qcfg.hires_icon_style,
                        true,
                    ),
                ] {
                    Self::draw_settings_row_text(
                        r,
                        row(ry),
                        RowKind::Dependent,
                        row_lbl,
                        "",
                        cx + cw - 18.0 - st_total_w - 8.0,
                    );
                        let mut sx = cx + cw - 18.0 - st_total_w;
                        let guard_y = self.settings_top_guard_y();
                        // One text size for the four, so that a long name does not stand out.
                        let icon_width = |style| match style {
                            d2d_renderer::QualityIconStyle::Wave
                            | d2d_renderer::QualityIconStyle::Badge => 19.0,
                            _ => 14.0,
                        };
                        let size = d2d_renderer::QualityIconStyle::ALL.into_iter().fold(11.4, |size, style| {
                            let room = st_pill_w - 16.0 - icon_width(style);
                            Self::fitting_size(r, &i18n::ui_label(style.label()), size, 600, room, 9.0)
                        });
                        for style in d2d_renderer::QualityIconStyle::ALL {
                            let selected = current_style == style;
                            let pr = RectF::new(sx, ry + 10.0, st_pill_w, 28.0);
                            let hov = self.mouse_pos.1 >= guard_y
                                && pr.contains(self.mouse_pos.0, self.mouse_pos.1);
                            let bg = if selected {
                                q_accent.with_alpha(if is_light { 0.16 } else { 0.28 })
                            } else if hov {
                                Theme::control_fill_hover()
                            } else {
                                Theme::control_fill()
                            };
                            let border = if selected {
                                q_accent.with_alpha(0.75)
                            } else {
                                Theme::control_border()
                            };
                            r.fill_rounded_rect(pr, 9.0, bg);
                            if selected || !is_light {
                                r.stroke_rounded_rect(pr, 9.0, border, 1.0);
                            }
                            let icon_col = if selected {
                                if is_light {
                                    q_accent
                                } else {
                                    Color::rgb(255, 255, 255)
                                }
                            } else {
                                q_lbl_col
                            };
                            let icon_w = icon_width(style);
                            r.draw_quality_tier_icon(
                                RectF::new(pr.x + 7.0, pr.center_y() - 6.5, icon_w, 13.0),
                                tier,
                                style,
                                icon_col,
                                qcfg.hires_icon_gold,
                            );
                            let tx = pr.x + 7.0 + icon_w + 4.0;
                            let label = i18n::ui_label(style.label());
                            let room = pr.right() - 3.0 - tx;
                            r.draw_text(
                                &label,
                                RectF::new(tx, pr.y, room, pr.h),
                                size,
                                if selected { 600 } else { 500 },
                                if selected {
                                    if is_light { q_accent } else { Color::rgb(255, 255, 255) }
                                } else {
                                    q_lbl_col
                                },
                                TextAlign::Left,
                                true,
                                false,
                            );
                            let act = if is_hires {
                                UiAction::SetLyricsHiResIconStyle(style)
                            } else {
                                UiAction::SetLyricsLosslessIconStyle(style)
                            };
                            self.hit_regions.push(HitRegion {
                                rect: pr,
                                action: act,
                            });
                            sx += st_pill_w + st_pill_gap;
                        }
                    ry += 48.0;
                }
                self.draw_settings_toggle_row(
                    r,
                    row(ry),
                    RowKind::Dependent,
                    SettingsToggleId::LyricsHiResIconGold,
                    "高解析度无损图标使用金色",
                    "",
                    qcfg.hires_icon_gold,
                    UiAction::ToggleLyricsHiResIconGold,
                );
                ry += 48.0;
            }

            self.draw_settings_toggle_row(
                r,
                row(ry),
                RowKind::Dependent,
                SettingsToggleId::LyricsQualityShowBorder,
                "显示边框",
                "",
                qcfg.show_border,
                UiAction::ToggleLyricsQualityShowBorder,
            );
            ry += 48.0;

            self.draw_settings_segmented_row(
                r,
                row(ry),
                RowKind::Dependent,
                "填充",
                280.0,
                [("无填充", 0u8), ("浅", 10), ("中", 20), ("深", 36)].map(|(label, pct)| {
                    (
                        label,
                        qcfg.fill_opacity_pct == pct,
                        UiAction::SetLyricsQualityFillOpacity(pct),
                    )
                }),
            );
            ry += 48.0;

            let col_w = 60.0f32.min((cw * 0.68 - 25.0) / 6.0);
            let col_gap = 5.0f32;
            let col_total = col_w * 6.0 + col_gap * 5.0;
            Self::draw_settings_row_text(
                r,
                row(ry),
                RowKind::Dependent,
                "边框与填充颜色",
                "",
                cx + cw - 18.0 - col_total - 8.0,
            );
            let mut cpx = cx + cw - 18.0 - col_total;
            let guard_y = self.settings_top_guard_y();
            let size = d2d_renderer::QualityBadgeFillColor::ALL.into_iter().fold(10.8, |size, c| {
                Self::fitting_size(r, &i18n::ui_label(c.label()), size, 600, col_w - 20.0, 8.6)
            });
            for fcol in d2d_renderer::QualityBadgeFillColor::ALL {
                let selected = qcfg.fill_color == fcol;
                let pr = RectF::new(cpx, ry + 11.0, col_w, 26.0);
                let hov = self.mouse_pos.1 >= guard_y
                    && pr.contains(self.mouse_pos.0, self.mouse_pos.1);
                let bg = if selected {
                    q_accent.with_alpha(if is_light { 0.16 } else { 0.28 })
                } else if hov {
                    Theme::control_fill_hover()
                } else {
                    Theme::control_fill()
                };
                let border = if selected {
                    q_accent.with_alpha(0.78)
                } else {
                    Theme::control_border()
                };
                r.fill_rounded_rect(pr, 9.0, bg);
                if selected || !is_light {
                    r.stroke_rounded_rect(pr, 9.0, border, 1.0);
                }
                let sw_col = fcol.swatch_color();
                r.fill_circle(pr.x + 10.0, pr.center_y(), 4.2, sw_col);
                r.stroke_circle(
                    pr.x + 10.0,
                    pr.center_y(),
                    4.2,
                    Theme::ink(0.28),
                    0.7,
                );
                let label = i18n::ui_label(fcol.label());
                r.draw_text(
                    &label,
                    RectF::new(pr.x + 17.0, pr.y, pr.w - 18.0, pr.h),
                    size,
                    if selected { 600 } else { 500 },
                    if selected {
                        if is_light { q_accent } else { Color::rgb(255, 255, 255) }
                    } else {
                        q_lbl_col
                    },
                    TextAlign::Left,
                    true,
                    false,
                );
                self.hit_regions.push(HitRegion {
                    rect: pr,
                    action: UiAction::SetLyricsQualityFillColor(fcol),
                });
                cpx += col_w + col_gap;
            }
        }
        y + group_height("", h, 0.0)
    }

    fn draw_settings_desktop_lyrics(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        use crate::desktop_lyrics as dl;
        let header = "窗口";
        let h = ROW_H * 2.0 + NOTE_H * 2.0;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::LyricsDesktopOverlay,
                "桌面歌词",
                "",
                self.settings.desktop_lyrics_enabled,
                UiAction::ToggleDesktopLyrics,
            );
            self.draw_settings_toggle_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopLocked,
                "锁定桌面歌词",
                "锁定后可在此处或托盘菜单中解锁。",
                self.settings.desktop_lyrics_locked,
                UiAction::ToggleDesktopLyricsLocked,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopAboveTaskbar,
                "置于任务栏上方",
                "",
                self.settings.desktop_lyrics_above_taskbar,
                UiAction::ToggleDesktopLyricsAboveTaskbar,
            );
            let position = match self.settings.desktop_lyrics_pos {
                Some([px, py]) => format!("{px}, {py}"),
                None => "默认位置".to_string(),
            };
            self.draw_settings_button_row(
                r,
                next(NOTE_H),
                RowKind::Next,
                "位置",
                &position,
                [("重置位置", Some(UiAction::ResetDesktopLyricsPos))],
            );
        }
        y += group_height(header, h, 0.0);

        let header = "文字";
        let sung_h = Self::theme_color_block_height(false, self.dl_sung_rgb_expanded);
        let unsung_h = Self::theme_color_block_height(false, self.dl_unsung_rgb_expanded);
        let h = ROW_H * 4.0 + 54.0 * 3.0 + sung_h + unsung_h;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let size = dl::clamp_font_size(self.settings.desktop_lyrics_font_size);
            let row = next(ROW_H);
            Self::draw_settings_row(r, row, RowKind::First, "字号");
            let inc = RectF::new(row.right() - 48.0, row.center_y() - 13.0, 30.0, 26.0);
            let val = RectF::new(inc.x - 60.0, inc.y, 56.0, 26.0);
            let dec = RectF::new(val.x - 34.0, inc.y, 30.0, 26.0);
            for (rect, label, value) in [
                (dec, "-", (size - dl::FONT_SIZE_STEP).max(dl::FONT_SIZE_MIN)),
                (inc, "+", (size + dl::FONT_SIZE_STEP).min(dl::FONT_SIZE_MAX)),
            ] {
                self.draw_ipad_pill_btn(
                    r,
                    rect,
                    label,
                    None,
                    false,
                    Some(UiAction::SetDesktopLyricsFontSize(value)),
                );
            }
            r.draw_mono_text(
                &format!("{} px", size.round() as u32),
                val,
                12.6,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
            );
            let weight = dl::clamp_font_weight(self.settings.desktop_lyrics_font_weight);
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "字重",
                300.0,
                [
                    ("常规", dl::FONT_WEIGHT_REGULAR),
                    ("半粗", dl::FONT_WEIGHT_SEMIBOLD),
                    ("粗体", dl::FONT_WEIGHT_BOLD),
                ]
                .map(|(label, v)| (label, weight == v, UiAction::SetDesktopLyricsFontWeight(v))),
            );
            let single = self.settings.desktop_lyrics_single_line;
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::Next,
                "显示模式",
                240.0,
                [("双行", false), ("单行", true)]
                    .map(|(label, v)| (label, single == v, UiAction::SetDesktopLyricsSingleLine(v))),
            );
            let align_row = next(54.0);
            Self::draw_settings_row(r, align_row, RowKind::Next, "对齐方式");
            let align_w = 300.0f32.min(cw - 190.0);
            let align = self.settings.desktop_lyrics_align;
            self.draw_ipad_segmented_icons(
                r,
                RectF::new(
                    align_row.right() - 18.0 - align_w,
                    align_row.center_y() - 17.0,
                    align_w,
                    34.0,
                ),
                dl::DesktopLyricsAlign::ALL.map(|v| {
                    let icon = match v {
                        dl::DesktopLyricsAlign::Left => SfIcon::AlignLeft,
                        dl::DesktopLyricsAlign::Center => SfIcon::AlignCenter,
                        dl::DesktopLyricsAlign::Right => SfIcon::AlignRight,
                    };
                    (Some(icon), v.label_zh(), align == v, UiAction::SetDesktopLyricsAlign(v))
                }),
                11.8,
                false,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopTranslation,
                "显示翻译",
                "",
                self.settings.desktop_lyrics_show_translation,
                UiAction::ToggleDesktopLyricsShowTranslation,
            );
            let opacity = dl::clamp_opacity(self.settings.desktop_lyrics_opacity);
            self.draw_settings_slider_row(
                r,
                next(ROW_H),
                RowKind::Next,
                "不透明度",
                &format!("{:.0}%", opacity * 100.0),
                (opacity - dl::OPACITY_MIN) / (dl::OPACITY_MAX - dl::OPACITY_MIN),
                matches!(self.active_drag, Some(ActiveDrag::DesktopLyricsOpacity(_))),
                None,
                UiAction::ScrubDesktopLyricsOpacity,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopOutline,
                "文字描边与阴影",
                "",
                self.settings.desktop_lyrics_outline_enabled,
                UiAction::ToggleDesktopLyricsOutline,
            );
            for (target, title, swatches, expanded, block_h) in [
                (
                    ThemeColorTarget::DesktopLyricsSung,
                    "已唱歌词颜色",
                    DESKTOP_LYRICS_SUNG_SWATCHES,
                    self.dl_sung_rgb_expanded,
                    sung_h,
                ),
                (
                    ThemeColorTarget::DesktopLyricsUnsung,
                    "未唱歌词颜色",
                    DESKTOP_LYRICS_UNSUNG_SWATCHES,
                    self.dl_unsung_rgb_expanded,
                    unsung_h,
                ),
            ] {
                let block = next(block_h);
                Self::draw_ipad_divider(r, cx, cw, block.y);
                self.draw_theme_color_picker_block(
                    r, cx, block.y, cw, target, title, swatches, false, expanded,
                );
            }
        }
        y += group_height(header, h, 0.0);

        let header = "效果";
        let glow = self.settings.desktop_lyrics_glow_enabled;
        let h = 54.0 + ROW_H * 3.0 + if glow { DEP_H } else { 0.0 };
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let transition = self.settings.desktop_lyrics_line_transition;
            self.draw_settings_segmented_row(
                r,
                next(54.0),
                RowKind::First,
                "切换动画",
                300.0,
                [
                    dl::DesktopLyricsLineTransition::SlideFade,
                    dl::DesktopLyricsLineTransition::Crossfade,
                    dl::DesktopLyricsLineTransition::Off,
                ]
                .map(|v| {
                    (v.label(), transition == v, UiAction::SetDesktopLyricsLineTransition(v))
                }),
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopFloat,
                "逐字上浮",
                "",
                self.settings.desktop_lyrics_float_enabled,
                UiAction::ToggleDesktopLyricsFloat,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopGlow,
                "逐字发光",
                "",
                glow,
                UiAction::ToggleDesktopLyricsGlow,
            );
            if glow {
                let v = dl::clamp_glow_intensity(self.settings.desktop_lyrics_glow_intensity);
                self.draw_settings_slider_row(
                    r,
                    next(DEP_H),
                    RowKind::Dependent,
                    "发光强度",
                    &format!("{:.0}%", v * 100.0),
                    v,
                    matches!(
                        self.active_drag,
                        Some(ActiveDrag::DesktopLyricsGlowIntensity(_))
                    ),
                    None,
                    UiAction::ScrubDesktopLyricsGlowIntensity,
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsDesktopMultiVocal,
                "显示和声",
                "",
                self.settings.desktop_lyrics_multi_vocal_enabled,
                UiAction::ToggleDesktopLyricsMultiVocal,
            );
        }
        y + group_height(header, h, 0.0)
    }

    fn draw_settings_subpage_advanced(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let policy = self.settings.perf_policy.clone();
        let defaults = PerfPolicyConfig {
            mode: policy.mode,
            ..PerfPolicyConfig::default()
        };
        // The parameters only act in this mode, and have no other place in the settings.
        let custom_params = policy.mode == PerfPolicyMode::AutoBalanced && policy != defaults;
        let show_page_cache = !self.settings.page_cache_enabled;
        let header = "性能";
        let h = NOTE_H + ROW_H * 3.0
            + if custom_params { DEP_H } else { 0.0 }
            + if show_page_cache { ROW_H } else { 0.0 };
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let row = next(NOTE_H);
            let seg_w = 300.0f32.min(cw * 0.5);
            Self::draw_settings_row_text(
                r,
                row,
                RowKind::First,
                "性能策略",
                match policy.mode {
                    PerfPolicyMode::AutoBalanced => "负载过高时自动降低视觉效果。",
                    PerfPolicyMode::MaxVisuals => "不自动降低视觉效果。",
                    PerfPolicyMode::PowerSaver => "始终使用轻量视觉效果。",
                },
                row.right() - 18.0 - seg_w - 12.0,
            );
            self.draw_ipad_segmented(
                r,
                RectF::new(row.right() - 18.0 - seg_w, row.center_y() - 16.0, seg_w, 32.0),
                [
                    ("自动均衡", PerfPolicyMode::AutoBalanced),
                    ("极致视觉", PerfPolicyMode::MaxVisuals),
                    ("省电轻量", PerfPolicyMode::PowerSaver),
                ]
                .map(|(label, v)| (label, policy.mode == v, UiAction::SetPerfPolicyMode(v))),
                12.0,
                false,
            );
            if custom_params {
                self.draw_settings_button_row(
                    r,
                    next(DEP_H),
                    RowKind::Dependent,
                    "正在使用自定义参数",
                    "",
                    [("恢复默认", Some(UiAction::ResetPerfPolicyParams))],
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::PerfAggressiveMemTrim,
                "增强内存释放",
                "",
                self.settings.aggressive_memory_release,
                UiAction::ToggleAggressiveMemoryRelease,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::AppearanceReduceMotion,
                "减弱动态效果",
                "",
                self.settings.reduce_motion,
                UiAction::ToggleReduceMotion,
            );
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::PerfMonitorOverlay,
                "性能监视窗口",
                "",
                self.settings.perf_monitor_overlay_enabled,
                UiAction::TogglePerfMonitorOverlay,
            );
            if show_page_cache {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::PerfPageCache,
                    "页面缓存",
                    "",
                    false,
                    UiAction::TogglePageCache,
                );
            }
        }
        y += group_height(header, h, 0.0);

        let h = ROW_H * 3.0;
        if on_screen(y, h, view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
            let total = if self.cache_overview.scanned_at.is_none() {
                "正在统计…".to_string()
            } else {
                cache_stats::format_cache_bytes(self.cache_overview.total_bytes)
            };
            let plugins = self.settings_plugins_state();
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::First, Detail::Cache, &total);
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::RefreshRates, "");
            self.draw_settings_entry_row(r, next(ROW_H), RowKind::Next, Detail::Plugins, &plugins);
        }
        y + group_height("", h, 0.0)
    }

    pub(in crate::app_ui) fn settings_plugins_state(&self) -> String {
        let plugins = &self.plugins_ui.plugins;
        if self.plugins_ui.effective_safe_mode().active {
            "安全模式下停用".to_string()
        } else if plugins.is_empty() {
            "没有插件".to_string()
        } else {
            let enabled = plugins.iter().filter(|p| p.enabled).count();
            format!("已启用 {enabled} / {}", plugins.len())
        }
    }

    fn draw_settings_cache(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let muted_56 = Self::settings_note_color();
        let scanning = self.cache_overview.scanning;
        let h = NOTE_H + self.cache_overview.entries.len() as f32 * 54.0;
        let total_gh = group_height("", h, 20.0);
        if on_screen(y, total_gh, view_h) {
            let entries = std::mem::take(&mut self.cache_overview.entries);
            let cy = Self::draw_settings_card(r, cx, y, cw, "", h);
            let total = cache_stats::format_cache_bytes(self.cache_overview.total_bytes);
            self.draw_settings_button_row(
                r,
                RectF::new(cx, cy, cw, NOTE_H),
                RowKind::First,
                &format!("总计 {total}"),
                &if scanning {
                    "正在统计…".to_string()
                } else {
                    format!("{} 个文件", self.cache_overview.total_files)
                },
                [
                    ("刷新", (!scanning).then_some(UiAction::RefreshCacheStats)),
                    (
                        "清空全部",
                        (!scanning).then(|| {
                            UiAction::AskBefore(Box::new(UiAction::ClearPlatformCache("all")))
                        }),
                    ),
                ],
            );
            let mut py = cy + NOTE_H;
            let clear_w = Self::settings_button_width(r, "清理");
            for ent in &entries {
                if on_screen(py, 54.0, view_h) {
                    Self::draw_ipad_divider(r, cx, cw, py);
                    let clear_btn_r = RectF::new(cx + cw - 18.0 - clear_w, py + 13.0, clear_w, 28.0);
                    let size_r = RectF::new(clear_btn_r.x - 86.0, py, 78.0, 54.0);
                    let lbl_w = (size_r.x - (cx + 18.0) - 8.0).max(110.0);
                    r.draw_text(
                        &i18n::ui_label(ent.label),
                        RectF::new(cx + 18.0, py + 7.0, lbl_w, 20.0),
                        13.8,
                        500,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_text(
                        &ent.status_detail,
                        RectF::new(cx + 18.0, py + 29.0, lbl_w, 16.0),
                        11.2,
                        400,
                        muted_56,
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_mono_text(
                        &cache_stats::format_cache_bytes(ent.bytes),
                        size_r,
                        12.4,
                        600,
                        if ent.bytes > 0 { Theme::text_primary() } else { muted_56 },
                        TextAlign::Right,
                        true,
                    );
                    self.draw_ipad_pill_btn(
                        r,
                        clear_btn_r,
                        "清理",
                        None,
                        false,
                        (ent.clearable && !self.cache_overview.scanning)
                            .then_some(UiAction::ClearPlatformCache(ent.id)),
                    );
                }
                py += 54.0;
            }
            Self::draw_ipad_section_footer(
                r,
                cx,
                cy + h,
                cw,
                "不会删除登录信息和已下载的歌曲。",
                20.0,
            );
            self.cache_overview.entries = entries;
        }
        y += total_gh;

        if on_screen(y, ROW_H, view_h) {
            let top = Self::draw_settings_card(r, cx, y, cw, "", ROW_H);
            self.draw_ipad_action_link_row(
                r,
                RectF::new(cx, top, cw, ROW_H),
                "刷新当前页面",
                "F5",
                link_color(),
                false,
                Some(UiAction::RefreshCurrentView),
            );
        }
        y + group_height("", ROW_H, 0.0)
    }

    fn draw_settings_refresh_rates(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let header = "刷新率";
        let lyrics_custom = self.settings.lyrics_fps_cap == FpsCap::Custom;
        let viz_custom = self.settings.viz_fps_cap == FpsCap::Custom;
        let h = 82.0 * 2.0
            + ROW_H
            + DEP_H * (usize::from(lyrics_custom) + usize::from(viz_custom)) as f32;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            let s = &self.settings;
            let (cap, fps) = (s.lyrics_fps_cap, s.lyrics_custom_fps);
            self.draw_fps_cap_row(
                r,
                next(82.0),
                RowKind::First,
                "歌词页面刷新率",
                (cap, fps),
                UiAction::SetLyricsFpsCap,
            );
            if lyrics_custom {
                self.draw_custom_fps_row(
                    r,
                    next(DEP_H),
                    fps,
                    matches!(self.active_drag, Some(ActiveDrag::LyricsCustomFps(_))),
                    UiAction::SetLyricsCustomFps,
                    UiAction::ScrubLyricsCustomFps,
                );
            }
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::Next,
                SettingsToggleId::LyricsLimitUnfocusedFps,
                "在后台时降低刷新率",
                "",
                self.settings.lyrics_limit_unfocused_fps,
                UiAction::ToggleLyricsLimitUnfocusedFps,
            );
            let s = &self.settings;
            let (cap, fps) = (s.viz_fps_cap, s.viz_custom_fps);
            self.draw_fps_cap_row(
                r,
                next(82.0),
                RowKind::Next,
                "可视化页面刷新率",
                (cap, fps),
                UiAction::SetVizFpsCap,
            );
            if viz_custom {
                self.draw_custom_fps_row(
                    r,
                    next(DEP_H),
                    fps,
                    matches!(self.active_drag, Some(ActiveDrag::VizCustomFps(_))),
                    UiAction::SetVizCustomFps,
                    UiAction::ScrubVizCustomFps,
                );
            }
        }
        y += group_height(header, h, 0.0);

        let header = "封面与图标";
        let motion_artwork = self.settings.playback_backend.is_apple_music();
        let h = ROW_H + if motion_artwork { ROW_H } else { 0.0 } + NOTE_H;
        if on_screen(y, group_height(header, h, 0.0), view_h) {
            let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, header, h), cw);
            self.draw_settings_toggle_row(
                r,
                next(ROW_H),
                RowKind::First,
                SettingsToggleId::VisualLiveEqIcon,
                "实时频谱图标",
                "",
                self.settings.live_eq_icon_spectrum,
                UiAction::ToggleLiveEqIconSpectrum,
            );
            if motion_artwork {
                self.draw_settings_toggle_row(
                    r,
                    next(ROW_H),
                    RowKind::Next,
                    SettingsToggleId::VisualMotionArtwork,
                    "动态封面（实验性）",
                    "",
                    self.settings.motion_artwork_enabled,
                    UiAction::ToggleMotionArtwork,
                );
            }
            let row = next(NOTE_H);
            let seg_w = 270.0f32.min(cw * 0.45);
            Self::draw_settings_row_text(
                r,
                row,
                RowKind::Next,
                "歌词页封面清晰度",
                "切换歌曲后生效。",
                row.right() - 18.0 - seg_w - 12.0,
            );
            let clarity = self.settings.lyrics_cover_clarity;
            self.draw_ipad_segmented(
                r,
                RectF::new(row.right() - 18.0 - seg_w, row.center_y() - 16.0, seg_w, 32.0),
                [
                    ("自动", LyricsCoverClarityMode::Auto),
                    ("压缩", LyricsCoverClarityMode::Compressed),
                    ("不压缩", LyricsCoverClarityMode::Uncompressed),
                ]
                .map(|(label, v)| (label, clarity == v, UiAction::SetLyricsCoverClarity(v))),
                11.8,
                false,
            );
        }
        y + group_height(header, h, 0.0)
    }

    fn draw_fps_cap_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        kind: RowKind,
        title: &str,
        (cap, custom): (FpsCap, u32),
        action: fn(FpsCap) -> UiAction,
    ) {
        let x = Self::draw_settings_row(r, RectF { h: 40.0, ..row }, kind, title);
        let left = x + 200.0;
        let screen = self.current_monitor_hz.clamp(30, 500);
        r.draw_text(
            &format!(
                "屏幕 {} Hz · 当前 {} Hz",
                screen,
                resolve_cap_sync_and_hz(cap, screen, custom).1
            ),
            RectF::new(left, row.y, (row.right() - 18.0 - left).max(80.0), 40.0),
            11.8,
            400,
            Self::settings_note_color(),
            TextAlign::Right,
            true,
            false,
        );
        self.draw_ipad_segmented(
            r,
            RectF::new(row.x + 18.0, row.y + 41.0, row.w - 36.0, 32.0),
            FpsCap::ALL.map(|v| (v.label(), cap == v, action(v))),
            11.8,
            false,
        );
    }

    fn draw_custom_fps_row(
        &mut self,
        r: &mut D2DRenderer,
        row: RectF,
        fps: u32,
        dragging: bool,
        set: fn(u32) -> UiAction,
        scrub: fn(RectF) -> UiAction,
    ) {
        let fps = fps.clamp(30, 360);
        self.draw_settings_slider_row(
            r,
            row,
            RowKind::Dependent,
            "自定义刷新率",
            &format!("{fps} Hz"),
            (fps as f32 - 30.0) / 330.0,
            dragging,
            Some((set(fps.saturating_sub(1).max(30)), set((fps + 1).min(360)))),
            scrub,
        );
    }

    fn draw_settings_subpage_about(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let blue = link_color();
        let update = if let Some(release) = &self.latest_release_info {
            Some(("更新", release.tag.clone(), UiAction::OpenUpdateAvailableModal))
        } else {
            self.update_latest_url
                .clone()
                .map(|url| ("前往下载", String::new(), UiAction::OpenUrl(url)))
        };
        let build_notes = updater::current_build_notes();
        let extra_notes_row = if build_notes.is_empty() { 0.0 } else { 1.0 };
        let h = ROW_H * (7.0 + if update.is_some() { 1.0 } else { 0.0 } + extra_notes_row) + 54.0;
        if !on_screen(y, h, view_h) {
            return y + group_height("", h, 0.0);
        }
        let mut next = row_cursor(cx, Self::draw_settings_card(r, cx, y, cw, "", h), cw);
        self.draw_ipad_value_row(
            r,
            next(ROW_H),
            "AM Light",
            &format!("{} · MIT License", updater::current_display_version()),
            None,
            None,
        );
        if !build_notes.is_empty() {
            let notes_row = next(ROW_H);
            Self::draw_ipad_divider(r, cx, cw, notes_row.y);
            self.draw_ipad_value_row(r, notes_row, "本次构建说明", build_notes, None, None);
        }
        let checking = self.update_checking;
        let status = self
            .update_status_msg
            .clone()
            .unwrap_or_else(|| self.settings.update_channel.status_fallback().to_string());
        let has_crash = crate::logger::has_recent_crash_log();
        let check_row = next(ROW_H);
        Self::draw_ipad_divider(r, cx, cw, check_row.y);
        self.draw_ipad_action_link_row(
            r,
            check_row,
            if checking { "正在检查…" } else { "检查更新" },
            &status,
            blue,
            false,
            (!checking).then_some(UiAction::CheckForUpdates),
        );
        let channel = self.settings.update_channel;
        self.draw_settings_segmented_row(
            r,
            next(54.0),
            RowKind::Next,
            "更新通道",
            260.0,
            [
                ("稳定版", updater::UpdateChannel::Stable),
                ("抢鲜体验", updater::UpdateChannel::Prerelease),
            ]
            .map(|(label, ch)| (label, channel == ch, UiAction::SetUpdateChannel(ch))),
        );
        let mut links = Vec::new();
        if let Some((label, detail, action)) = update {
            links.push((label, detail, Theme::signal_green(), true, Some(action)));
        }
        links.push((
            "更新日志",
            updater::current_display_version(),
            blue,
            true,
            Some(UiAction::OpenWhatsNewModal),
        ));
        links.push((
            "运行与崩溃日志",
            if has_crash { "存在崩溃记录" } else { "打开日志目录" }.to_string(),
            if has_crash { Theme::signal_amber() } else { blue },
            true,
            Some(UiAction::OpenLogsFolder),
        ));
        links.push((
            "GitHub 仓库",
            "N20xDuli/AM-Light".to_string(),
            blue,
            true,
            Some(UiAction::OpenUrl(
                "https://github.com/N20xDuli/AM-Light".to_string(),
            )),
        ));
        links.push((
            "开源致谢 · AMExclusive",
            "AntiOblivionis/AMExclusive · MIT".to_string(),
            blue,
            true,
            Some(UiAction::OpenUrl(
                "https://github.com/AntiOblivionis/AMExclusive".to_string(),
            )),
        ));
        for (label, detail, color, external, action) in links {
            let row = next(ROW_H);
            Self::draw_ipad_divider(r, cx, cw, row.y);
            self.draw_ipad_action_link_row(r, row, label, &detail, color, external, action);
        }
        let supporters = self.supporters.items.len();
        self.draw_settings_entry_row(
            r,
            next(ROW_H),
            RowKind::Next,
            Detail::Supporters,
            &if supporters == 0 {
                String::new()
            } else {
                format!("{supporters} 位支持者")
            },
        );
        y + group_height("", h, 0.0)
    }

    fn draw_settings_supporters(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let ios_blue = link_color();
        let sup_items = std::mem::take(&mut self.supporters.items);
        let sup_loading = self.supporters.loading;
        let guard_y = self.settings_top_guard_y();
        // An empty list has its own button.
        if !sup_items.is_empty() {
            let label = if sup_loading { "加载中..." } else { "刷新" };
            let w = Self::settings_button_width(r, label);
            self.draw_ipad_pill_btn(
                r,
                RectF::new(cx + cw - w, y, w, 28.0),
                label,
                None,
                false,
                (!sup_loading).then_some(UiAction::RefreshSupporters),
            );
            y += 38.0;
        }
        // Supporters & Contributors Grid Card
        {
            let cols: usize = if cw >= 460.0 { 2 } else { 1 };
            let cell_h = 58.0f32;
            let cell_gap_x = 10.0f32;
            let cell_gap_y = 8.0f32;
            let grid_pad = 12.0f32;
            let body_h = if sup_items.is_empty() {
                84.0f32
            } else {
                let rows = sup_items.len().div_ceil(cols);
                grid_pad * 2.0
                    + (rows as f32) * cell_h
                    + (rows.saturating_sub(1) as f32) * cell_gap_y
            };
            let sup_sec_h = body_h + 18.0;
            if settings_widgets::near_view(y, sup_sec_h, view_h) {
                let cy = y;
                let card = RectF::new(cx, cy, cw, body_h);
                Self::draw_ipad_card_box(r, card, false);

                if sup_items.is_empty() {
                    let msg: std::borrow::Cow<'_, str> = if sup_loading {
                        i18n::translate_ui_text("正在获取支持者列表...")
                    } else if let Some(ref err) = self.supporters.error {
                        std::borrow::Cow::Borrowed(err.as_str())
                    } else {
                        i18n::translate_ui_text("暂无支持者数据")
                    };
                    let btn_w = if !sup_loading { 64.0f32 } else { 0.0f32 };
                    let text_w =
                        (cw - 36.0 - if btn_w > 0.0 { btn_w + 12.0 } else { 0.0 }).max(100.0);
                    r.draw_text_raw(
                        &msg,
                        RectF::new(cx + 18.0, cy, text_w, body_h),
                        12.8,
                        400,
                        Theme::text_secondary(),
                        if btn_w > 0.0 {
                            TextAlign::Left
                        } else {
                            TextAlign::Center
                        },
                        true,
                        false,
                    );
                    if btn_w > 0.0 {
                        let retry_r = RectF::new(
                            cx + cw - 18.0 - btn_w,
                            cy + (body_h - 28.0) * 0.5,
                            btn_w,
                            28.0,
                        );
                        self.draw_ipad_pill_btn(
                            r,
                            retry_r,
                            "重试",
                            None,
                            false,
                            Some(UiAction::RefreshSupporters),
                        );
                    }
                } else {
                    let cell_w =
                        ((cw - grid_pad * 2.0 - cell_gap_x * ((cols - 1) as f32)) / (cols as f32))
                            .max(120.0);
                    const MAX_AVATAR_OPS_PER_FRAME: usize = 4;
                    let mut decodes_this_frame = 0usize;
                    let mut fetches_this_frame = 0usize;
                    let mut more_avatars_pending = false;
                    for (idx, entry) in sup_items.iter().enumerate() {
                        let row_i = idx / cols;
                        let col_i = idx % cols;
                        let cell_r = RectF::new(
                            cx + grid_pad + (col_i as f32) * (cell_w + cell_gap_x),
                            cy + grid_pad + (row_i as f32) * (cell_h + cell_gap_y),
                            cell_w,
                            cell_h,
                        );
                        if !on_screen(cell_r.y, cell_r.h, view_h) {
                            continue;
                        }
                        let clickable = entry.profile_url.is_some();
                        let hov = clickable
                            && self.mouse_pos.1 >= guard_y
                            && cell_r.contains(self.mouse_pos.0, self.mouse_pos.1);
                        if hov {
                            r.fill_rounded_rect(cell_r, 12.0, Theme::row_hover());
                        }
                        let av_sz = 36.0f32;
                        let av_r = RectF::new(
                            cell_r.x + 10.0,
                            cell_r.center_y() - av_sz * 0.5,
                            av_sz,
                            av_sz,
                        );
                        let av_key = format!("supporter-avatar://{}", entry.id);
                        if !r.has_artwork(&av_key, false) {
                            let decoded = if let Some(cached_bytes) =
                                self.supporters.avatar_bytes.get(&av_key)
                            {
                                if decodes_this_frame < MAX_AVATAR_OPS_PER_FRAME {
                                    decodes_this_frame += 1;
                                    Some(r.insert_artwork_bytes(
                                        av_key.clone(),
                                        cached_bytes,
                                        false,
                                    ))
                                } else {
                                    more_avatars_pending = true;
                                    None
                                }
                            } else {
                                None
                            };
                            if let Some(ok) = decoded {
                                if ok && r.has_fading_artwork() {
                                    self.art_fading_until = Some(
                                        Instant::now() + std::time::Duration::from_millis(210),
                                    );
                                }
                            } else if !self.supporters.avatar_bytes.contains_key(&av_key) {
                                if let Some(ref url) = entry.avatar_url {
                                    if fetches_this_frame < MAX_AVATAR_OPS_PER_FRAME {
                                        if self.request_supporter_avatar(r, &av_key, url) {
                                            fetches_this_frame += 1;
                                        }
                                    } else if !url.is_empty()
                                        && !self.supporters.requested_avatars.contains(&av_key)
                                    {
                                        more_avatars_pending = true;
                                    }
                                }
                            }
                        }
                        let drew_av = r.draw_rounded_artwork(&av_key, false, av_r, 18.0, 1.0);
                        if !drew_av {
                            let tint = match entry.kind {
                                crate::supporters::SupporterKind::Donor => {
                                    Theme::accent().with_alpha(if is_light { 0.14 } else { 0.22 })
                                }
                                crate::supporters::SupporterKind::Contributor => {
                                    ios_blue.with_alpha(if is_light { 0.14 } else { 0.22 })
                                }
                            };
                            let init_fg = match entry.kind {
                                crate::supporters::SupporterKind::Donor => Theme::accent(),
                                crate::supporters::SupporterKind::Contributor => ios_blue,
                            };
                            r.fill_circle(av_r.center_x(), av_r.center_y(), av_sz * 0.5, tint);
                            let init = super::page_local::first_avatar_initial(&entry.name);
                            r.draw_text_raw(
                                &init,
                                av_r,
                                14.0,
                                700,
                                init_fg,
                                TextAlign::Center,
                                true,
                                false,
                            );
                        }
                        r.stroke_rounded_rect_inset(av_r, 18.0, Theme::separator(), 0.9);

                        let tx = av_r.right() + 10.0;
                        let tw = (cell_r.right() - 10.0 - tx).max(40.0);
                        r.draw_text_raw(
                            &entry.name,
                            RectF::new(tx, cell_r.y + 10.0, tw, 20.0),
                            13.6,
                            600,
                            Theme::text_primary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                        let desc_txt: std::borrow::Cow<'_, str> = if entry.description.trim().is_empty()
                            && entry.kind == crate::supporters::SupporterKind::Donor
                        {
                            i18n::translate_ui_text("捐献者")
                        } else if entry.description == "贡献者"
                            || entry.description == "赞助者"
                            || entry.description == "捐献者"
                            || entry.description.starts_with("贡献者 · ")
                        {
                            i18n::translate_ui_text(&entry.description)
                        } else {
                            std::borrow::Cow::Borrowed(entry.description.as_str())
                        };
                        if entry.kind == crate::supporters::SupporterKind::Donor {
                            let bw = r.measure_single_line_text_width(&desc_txt, 10.6, 600);
                            let pill_w = (bw + 14.0).min(tw).max(38.0_f32.min(tw));
                            let pill_r = RectF::new(tx, cell_r.y + 31.0, pill_w, 18.0);
                            let accent = Theme::accent();
                            r.fill_rounded_rect(
                                pill_r,
                                9.0,
                                accent.with_alpha(if is_light { 0.12 } else { 0.20 }),
                            );
                            r.draw_text_raw(
                                &desc_txt,
                                RectF::new(
                                    pill_r.x + 6.0,
                                    pill_r.y,
                                    (pill_r.w - 12.0).max(8.0),
                                    pill_r.h,
                                ),
                                10.6,
                                600,
                                accent,
                                TextAlign::Center,
                                true,
                                false,
                            );
                        } else {
                            r.draw_text_raw(
                                &desc_txt,
                                RectF::new(tx, cell_r.y + 30.0, tw, 17.0),
                                11.4,
                                400,
                                Theme::text_secondary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                        }
                        if let Some(ref url) = entry.profile_url {
                            self.hit_regions.push(HitRegion {
                                rect: cell_r,
                                action: UiAction::OpenUrl(url.clone()),
                            });
                        }
                    }
                    if more_avatars_pending {
                        let next_wake = Instant::now() + std::time::Duration::from_millis(64);
                        self.art_fading_until = Some(
                            self.art_fading_until
                                .map_or(next_wake, |prev| prev.max(next_wake)),
                        );
                    }
                }
            }
            y += sup_sec_h;
        }
        self.supporters.items = sup_items;

        // Support the Project Card
        {
            let card_h = 96.0f32;
            let sec_h = 27.0 + card_h + 16.0;
            if settings_widgets::near_view(y, sec_h, view_h) {
                let cy = Self::draw_ipad_section_header(r, cx, y, cw, "支持项目");
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, false);
                self.draw_ipad_action_link_row(
                    r,
                    RectF::new(cx, cy, cw, 48.0),
                    "通过爱发电支持项目",
                    "afdian.com/a/amlight",
                    ios_blue,
                    true,
                    Some(UiAction::OpenUrl(
                        crate::supporters::AFDIAN_SUPPORT_URL.to_string(),
                    )),
                );
                Self::draw_ipad_divider(r, cx, cw, cy + 48.0);
                self.draw_ipad_action_link_row(
                    r,
                    RectF::new(cx, cy + 48.0, cw, 48.0),
                    "GitHub 仓库",
                    "N20xDuli/AM-Light",
                    ios_blue,
                    true,
                    Some(UiAction::OpenUrl(
                        "https://github.com/N20xDuli/AM-Light".to_string(),
                    )),
                );
            }
            y += sec_h;
        }

        y
    }
}

impl AppUi {
    pub(in crate::app_ui) const fn theme_color_block_height(
        show_alpha: bool,
        rgb_expanded: bool,
    ) -> f32 {
        76.0 + if show_alpha { 54.0 } else { 0.0 } + if rgb_expanded { 114.0 } else { 0.0 }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn draw_theme_color_picker_block(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        py: f32,
        cw: f32,
        target: ThemeColorTarget,
        title: &str,
        swatches: [([u8; 3], &str); 8],
        show_alpha: bool,
        rgb_expanded: bool,
    ) -> f32 {
        let is_light = self.active_theme_is_light();
        let custom_opt = match target {
            ThemeColorTarget::GlassTint => self.settings.liquid_glass_tint_rgb,
            ThemeColorTarget::DesktopLyricsSung => self.settings.desktop_lyrics_sung_color,
            ThemeColorTarget::DesktopLyricsUnsung => self.settings.desktop_lyrics_unsung_color,
            _ => {
                let role = target.as_role().unwrap_or(ThemeColorRole::Accent);
                self.settings.theme_palette(is_light).slot(role)
            }
        };
        let eff_rgb = self.effective_theme_color_rgb(target);
        let [cr, cg, cb] = eff_rgb;
        let preview_col = Color::rgb(cr, cg, cb);
        let hex_str = format!("#{cr:02X}{cg:02X}{cb:02X}");
        let top_guard = self.settings_top_guard_y();

        // Header line: title on left, [Hex/Auto readout] [RGB toggle] [Reset] packed on right
        r.draw_text(
            &i18n::ui_label(title),
            RectF::new(cx + 18.0, py + 9.0, 180.0, 22.0),
            14.2,
            400,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        let mut right_x = cx + cw - 18.0;
        if custom_opt.is_some() {
            let rst_w = Self::settings_button_width(r, "重置") - 4.0;
            let rst_r = RectF::new(right_x - rst_w, py + 8.0, rst_w, 24.0);
            let reset = UiAction::SetThemeColor(target, None);
            self.draw_ipad_pill_btn(r, rst_r, "重置", None, false, Some(reset));
            right_x = rst_r.x - 6.0;
        }

        let rgb_w = 56.0f32;
        let rgb_r = RectF::new(right_x - rgb_w, py + 8.0, rgb_w, 24.0);
        let rgb_hov = self.mouse_pos.1 >= top_guard && rgb_r.contains(self.mouse_pos.0, self.mouse_pos.1);
        r.fill_rounded_rect(
            rgb_r,
            12.0,
            if rgb_expanded {
                Theme::accent_soft()
            } else if rgb_hov {
                Theme::control_fill_hover()
            } else {
                Theme::control_fill()
            },
        );
        if rgb_expanded || !is_light {
            r.stroke_rounded_rect_inset(
                rgb_r,
                12.0,
                if rgb_expanded {
                    Theme::accent().with_alpha(0.45)
                } else {
                    Theme::control_border()
                },
                1.0,
            );
        }
        let rgb_ink = if rgb_expanded { Theme::accent() } else { Theme::text_secondary() };
        r.draw_text_raw(
            "RGB",
            RectF::new(rgb_r.x + 10.0, rgb_r.y, 28.0, rgb_r.h),
            11.2,
            600,
            rgb_ink,
            TextAlign::Left,
            true,
            false,
        );
        r.draw_icon(
            if rgb_expanded { SfIcon::ChevronUp } else { SfIcon::ChevronDown },
            RectF::new(rgb_r.right() - 19.0, rgb_r.center_y() - 4.5, 9.0, 9.0),
            rgb_ink,
        );
        self.hit_regions.push(HitRegion {
            rect: rgb_r.inset(0.0, -3.0),
            action: UiAction::ToggleThemeColorRgb(target),
        });
        right_x = rgb_r.x - 6.0;

        let is_auto_glass = target == ThemeColorTarget::GlassTint && custom_opt.is_none();
        let pill_w = if is_auto_glass { 64.0f32 } else { 94.0f32 };
        let pill_r = RectF::new(right_x - pill_w, py + 8.0, pill_w, 24.0);
        r.fill_rounded_rect(pill_r, 12.0, Theme::control_fill());
        if !is_light {
            r.stroke_rounded_rect(pill_r, 12.0, Theme::control_border(), 1.0);
        }
        if is_auto_glass {
            r.draw_text(
                "自动",
                pill_r,
                11.4,
                500,
                Theme::text_secondary(),
                TextAlign::Center,
                true,
                false,
            );
        } else {
            r.fill_circle(pill_r.x + 12.0, pill_r.center_y(), 6.5, preview_col);
            r.stroke_rounded_rect(
                RectF::new(pill_r.x + 5.5, pill_r.center_y() - 6.5, 13.0, 13.0),
                6.5,
                Theme::ink(0.28),
                1.0,
            );
            r.draw_mono_text(
                &hex_str,
                RectF::new(pill_r.x + 22.0, pill_r.y, pill_r.w - 26.0, pill_r.h),
                11.2,
                600,
                Theme::text_primary(),
                TextAlign::Center,
                true,
            );
        }

        // Swatch strip (8 curated presets)
        let sw_sz = 24.0f32;
        let sw_gap = 12.0f32;
        let sw_y = py + 41.0;
        let mut sx = cx + 18.0;
        for (rgb, _name) in swatches {
            let sr = RectF::new(sx, sw_y, sw_sz, sw_sz);
            let default_rgb = target
                .as_role()
                .map(|role| CustomThemePalette::default().effective_rgb(role, is_light));
            let selected = match target {
                ThemeColorTarget::GlassTint | ThemeColorTarget::DesktopLyricsSung => {
                    custom_opt == Some(rgb)
                }
                ThemeColorTarget::DesktopLyricsUnsung => match custom_opt {
                    None => rgb == crate::desktop_lyrics::DEFAULT_UNSUNG_RGB,
                    Some(cur) => cur == rgb,
                },
                _ => match custom_opt {
                    None => default_rgb == Some(rgb),
                    Some(cur) => cur == rgb,
                },
            };
            let hov = self.mouse_pos.1 >= top_guard && sr.contains(self.mouse_pos.0, self.mouse_pos.1);
            let col = Color::rgb(rgb[0], rgb[1], rgb[2]);
            if selected {
                r.fill_circle(
                    sr.center_x(),
                    sr.center_y(),
                    sw_sz * 0.5 + 2.5,
                    Theme::ink(0.86),
                );
                r.fill_circle(
                    sr.center_x(),
                    sr.center_y(),
                    sw_sz * 0.5 + 0.6,
                    Theme::card_surface(),
                );
            }
            let sw_pad = if selected { 1.4 } else { 0.0 };
            r.fill_circle(
                sr.center_x(),
                sr.center_y(),
                sw_sz * 0.5 - sw_pad,
                col,
            );
            r.stroke_rounded_rect_inset(
                sr.inset(sw_pad, sw_pad),
                sw_sz * 0.5 - sw_pad,
                if hov && !selected {
                    Theme::ink(0.62)
                } else {
                    Theme::ink(0.20)
                },
                1.0,
            );
            let click_val = if (default_rgb == Some(rgb)
                && !matches!(
                    target,
                    ThemeColorTarget::GlassTint
                        | ThemeColorTarget::DesktopLyricsSung
                        | ThemeColorTarget::DesktopLyricsUnsung
                ))
                || (target == ThemeColorTarget::DesktopLyricsUnsung
                    && rgb == crate::desktop_lyrics::DEFAULT_UNSUNG_RGB)
            {
                None
            } else {
                Some(rgb)
            };
            self.hit_regions.push(HitRegion {
                rect: sr.inset(-3.0, -3.0),
                action: UiAction::SetThemeColor(target, click_val),
            });
            sx += sw_sz + sw_gap;
        }

        let mut cur_y = py + 76.0;

        if rgb_expanded {
            Self::draw_ipad_divider(r, cx, cw, cur_y);
            let rgb_specs = [
                ("R", RgbChannel::R, cr, Color::rgb(255, 69, 58)),
                ("G", RgbChannel::G, cg, Color::rgb(48, 209, 88)),
                ("B", RgbChannel::B, cb, Color::rgb(10, 132, 255)),
            ];
            let mut ry = cur_y + 3.0;
            for (lbl, ch, val, tint) in rgb_specs {
                r.draw_mono_text(
                    lbl,
                    RectF::new(cx + 18.0, ry, 24.0, 36.0),
                    12.4,
                    700,
                    tint,
                    TextAlign::Left,
                    true,
                );
                let bar_x = cx + 48.0;
                let bar_w = (cw - 114.0).max(100.0);
                let bar = RectF::new(bar_x, ry + 16.0, bar_w, 4.0);
                let hit = RectF::new(bar.x - 6.0, ry + 4.0, bar.w + 12.0, 28.0);
                let dragging = matches!(
                    self.active_drag,
                    Some(ActiveDrag::ThemeColorChannel(t, c, _)) if t == target && c == ch
                );
                self.draw_ipad_slider_tinted(
                    r,
                    bar,
                    hit,
                    (val as f32) / 255.0,
                    dragging,
                    tint,
                    UiAction::ScrubThemeColorChannel(target, ch, bar),
                );
                r.draw_mono_text(
                    &format!("{val:>3}"),
                    RectF::new(cx + cw - 58.0, ry, 40.0, 36.0),
                    12.0,
                    500,
                    Theme::ink(0.72),
                    TextAlign::Right,
                    true,
                );
                ry += 36.0;
            }
            cur_y += 114.0;
        }

        if show_alpha {
            Self::draw_ipad_divider(r, cx, cw, cur_y);
            let cur_a = GlassUserTint::clamped_alpha(self.settings.liquid_glass_tint_alpha);
            r.draw_text(
                "底色浓度",
                RectF::new(cx + 18.0, cur_y + 7.0, 200.0, 20.0),
                13.4,
                400,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_mono_text(
                &format!("{:.0}%", cur_a * 100.0),
                RectF::new(cx + cw - 82.0, cur_y + 7.0, 64.0, 20.0),
                12.2,
                500,
                Theme::text_secondary(),
                TextAlign::Right,
                true,
            );
            let bar = RectF::new(cx + 22.0, cur_y + 36.0, (cw - 44.0).max(120.0), 4.0);
            let hit = RectF::new(bar.x - 6.0, cur_y + 23.0, bar.w + 12.0, 28.0);
            self.draw_ipad_slider_tinted(
                r,
                bar,
                hit,
                cur_a / GlassUserTint::MAX_ALPHA,
                matches!(self.active_drag, Some(ActiveDrag::LiquidGlassTintAlpha(_))),
                preview_col,
                UiAction::ScrubLiquidGlassTintAlpha(bar),
            );
            cur_y += 54.0;
        }

        cur_y
    }
}

/// What the active render tier does.
pub(in crate::app_ui) const fn visual_render_tier_description(
    tier: VisualRenderTier,
) -> &'static str {
    match tier {
        VisualRenderTier::Lossless => "完整的折射和色散效果。",
        VisualRenderTier::Balanced => "降低 GPU 占用。",
        VisualRenderTier::Eco => "最省电（默认）。",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_sample_and_its_name_stand_in_the_middle_of_the_button() {
        let button = RectF::new(40.0, 10.0, 100.0, 28.0);
        for name_w in [23.0, 35.0, 500.0] {
            let (sample, name) = swatch_and_label(button, name_w);
            let left = sample - SWATCH_R - button.x;
            let right = button.right() - (name.right() - 1.0);
            assert!((left - right).abs() < 0.01 && left >= 5.9, "{name_w}: {left} and {right}");
            assert!((name.x - (sample + SWATCH_R) - 6.0).abs() < 0.01);
        }
    }
}
