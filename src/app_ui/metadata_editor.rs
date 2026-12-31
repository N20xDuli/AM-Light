//! In-app local audio metadata editor modal (Issue #26 Part A).
//!
//! Uses the shared Settings-style modal shell (continuous rounded corners, no outer Liquid Glass,
//! no drop shadows on light-mode buttons) and writes tags atomically via
//! [`crate::audio_tags::write_audio_tags_atomic`] with `preserve_existing: false`.

use super::*;
use crate::audio_tags::{self, AudioTagMetadata, TagWriteOptions};
use std::path::PathBuf;

pub(in crate::app_ui) const METADATA_FIELD_COUNT: usize = 6;
const METADATA_FIELD_LABELS: [&str; METADATA_FIELD_COUNT] = [
    "标题",
    "艺人",
    "专辑",
    "专辑艺人",
    "年份",
    "音轨号",
];

#[derive(Clone)]
pub(in crate::app_ui) struct MetadataEditorModal {
    pub track_id: String,
    pub file_path: PathBuf,
    pub fields: [String; METADATA_FIELD_COUNT],
    pub focused_field: u8,
    pub field_rects: [RectF; METADATA_FIELD_COUNT],
    pub cover_bytes: Option<Vec<u8>>,
    pub cover_mime: Option<String>,
    pub cover_dirty: bool,
    pub cover_preview_key: Option<String>,
    pub cover_rev: u64,
    pub rematch_after_save: bool,
    pub saving: bool,
    pub error: Option<String>,
    pub duration_sec: f64,
    pub original_title: String,
    pub original_artist: String,
    pub original_album: String,
}

impl MetadataEditorModal {
    pub(in crate::app_ui) fn new_from_tags(
        track: &AgentTrackInput,
        file_path: PathBuf,
        tags: AudioTagMetadata,
        cover_rev: u64,
    ) -> Self {
        let title = tags.title.unwrap_or_else(|| track.name.clone());
        let artist = tags.artist.unwrap_or_else(|| track.artist_name.clone());
        let album = tags.album.unwrap_or_else(|| track.album_name.clone());
        let album_artist = tags.album_artist.unwrap_or_default();
        let year = tags.year.map(|y| y.to_string()).unwrap_or_default();
        let track_no = tags.track_number.map(|n| n.to_string()).unwrap_or_default();
        let cover_preview_key = if tags.cover_bytes.is_some() {
            Some(format!("meta-edit-preview://{}#{cover_rev}", track.id))
        } else {
            track.artwork_url.clone().filter(|u| !u.is_empty())
        };
        Self {
            track_id: track.id.clone(),
            file_path,
            fields: [title, artist, album, album_artist, year, track_no],
            focused_field: 0,
            field_rects: [RectF::default(); METADATA_FIELD_COUNT],
            cover_bytes: tags.cover_bytes,
            cover_mime: tags.cover_mime,
            cover_dirty: false,
            cover_preview_key,
            cover_rev,
            rematch_after_save: true,
            saving: false,
            error: None,
            duration_sec: track.duration_sec,
            original_title: track.name.clone(),
            original_artist: track.artist_name.clone(),
            original_album: track.album_name.clone(),
        }
    }
}

pub(in crate::app_ui) fn resolve_editable_local_path(track_id: &str) -> Option<PathBuf> {
    if !track_id.starts_with("local:") || track_id.contains("#cue:") {
        return None;
    }
    local_media::find_local_track_path(track_id)
        .or_else(|| track_id.strip_prefix("local:").map(PathBuf::from))
        .filter(|p| p.is_file())
}

pub(in crate::app_ui) fn pick_cover_image_file_dialog() -> Option<PathBuf> {
    unsafe {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Controls::Dialogs::{
            GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        };

        let mut file_buf = [0u16; 1024];
        let filter: Vec<u16> = crate::i18n::dialog_text_utf16(
            "封面图片 (*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif)\0*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif\0所有文件 (*.*)\0*.*\0\0",
        );

        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: HWND::default(),
            lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(file_buf.as_mut_ptr()),
            nMaxFile: file_buf.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
            ..Default::default()
        };

        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
            if end > 0 {
                return Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..end])));
            }
        }
        None
    }
}

impl AppUi {
    pub(in crate::app_ui) fn open_metadata_editor_for_track(&mut self, track: &AgentTrackInput) {
        self.context_menu = None;
        let Some(file_path) = resolve_editable_local_path(&track.id) else {
            self.set_banner(
                format!("未找到《{}》对应的本地音频文件", track.name),
                true,
            );
            return;
        };
        let tags = audio_tags::read_audio_tags(&file_path).unwrap_or_default();
        self.metadata_editor_rev = self.metadata_editor_rev.wrapping_add(1);
        let modal = MetadataEditorModal::new_from_tags(
            track,
            file_path,
            tags,
            self.metadata_editor_rev,
        );
        if let (Some(key), Some(bytes)) = (&modal.cover_preview_key, &modal.cover_bytes) {
            if key.starts_with("meta-edit-preview://") {
                self.pending_art_bytes
                    .push_front((key.clone(), false, bytes.clone()));
            }
        }
        self.closing_metadata_editor = None;
        self.metadata_editor = Some(modal);
        if self.settings.reduce_motion {
            self.metadata_editor_open_spring.snap(1.0);
        } else {
            self.metadata_editor_open_spring.aim(1.0, pace::DIALOG_IN);
        }
        self.search_focused = false;
        self.token_box_focused = false;
        self.spotify_token_box_focused = false;
        let initial_text = self
            .metadata_editor
            .as_ref()
            .map(|m| m.fields[0].clone())
            .unwrap_or_default();
        self.field_edit
            .select_all(TextFieldId::MetadataField(0), &initial_text);
    }

    pub(in crate::app_ui) fn close_metadata_editor(&mut self) {
        if let Some(modal) = self.metadata_editor.take() {
            if !self.settings.reduce_motion {
                self.closing_metadata_editor = Some(modal);
                self.metadata_editor_open_spring.aim(0.0, pace::DIALOG_OUT);
            } else {
                self.closing_metadata_editor = None;
                self.metadata_editor_open_spring.snap(0.0);
            }
        }
    }

    pub(in crate::app_ui) fn metadata_editor_focus_field(&mut self, idx: u8) {
        let clamped = (idx as usize).min(METADATA_FIELD_COUNT - 1) as u8;
        let Some(modal) = self.metadata_editor.as_mut() else {
            return;
        };
        if modal.saving {
            return;
        }
        modal.focused_field = clamped;
        let text = modal.fields[clamped as usize].clone();
        self.field_edit
            .select_all(TextFieldId::MetadataField(clamped), &text);
    }

    pub(in crate::app_ui) fn metadata_editor_cycle_field(&mut self, backwards: bool) {
        let Some(cur) = self.metadata_editor.as_ref().map(|m| m.focused_field) else {
            return;
        };
        let next = if backwards {
            (cur as usize + METADATA_FIELD_COUNT - 1) % METADATA_FIELD_COUNT
        } else {
            (cur as usize + 1) % METADATA_FIELD_COUNT
        };
        self.metadata_editor_focus_field(next as u8);
    }

    pub(in crate::app_ui) fn metadata_editor_focus_at(&mut self, x: f32, y: f32) {
        let hit_field = self.metadata_editor.as_ref().and_then(|m| {
            m.field_rects
                .iter()
                .position(|rc| rc.contains(x, y))
                .map(|i| i as u8)
        });
        if let Some(idx) = hit_field {
            if let Some(modal) = self.metadata_editor.as_mut() {
                if !modal.saving {
                    modal.focused_field = idx;
                    self.field_edit.note_click(x, y);
                }
            }
        }
    }

    pub(in crate::app_ui) fn metadata_editor_char_input(&mut self, ch: char) -> bool {
        if self.metadata_editor.is_none() {
            return false;
        }
        if ch == '\u{1b}' {
            self.close_metadata_editor();
            return true;
        }
        if self.metadata_editor.as_ref().is_some_and(|m| m.saving) {
            return true;
        }
        match ch {
            '\t' => {
                self.metadata_editor_cycle_field(false);
                true
            }
            '\r' | '\n' => {
                self.submit_metadata_editor_save();
                true
            }
            _ => {
                let Some(idx) = self.metadata_editor.as_ref().map(|m| m.focused_field) else {
                    return true;
                };
                if idx >= 4 && !ch.is_ascii_digit() && !ch.is_control() {
                    return true;
                }
                self.text_field_char(TextFieldId::MetadataField(idx), ch)
            }
        }
    }

    pub(in crate::app_ui) fn metadata_editor_paste(&mut self, pasted: &str) -> bool {
        let Some(idx) = self.metadata_editor.as_ref().map(|m| m.focused_field) else {
            return false;
        };
        if self.metadata_editor.as_ref().is_some_and(|m| m.saving) {
            return true;
        }
        let filtered: String = if idx >= 4 {
            pasted.chars().filter(|c| c.is_ascii_digit()).collect()
        } else {
            pasted.to_string()
        };
        self.text_field_paste(TextFieldId::MetadataField(idx), &filtered);
        true
    }

    pub(in crate::app_ui) fn metadata_editor_pick_cover(&mut self) {
        if self.metadata_editor.as_ref().is_none_or(|m| m.saving) {
            return;
        }
        if self.wake_hwnd == 0 {
            return;
        }
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let picked = tokio::task::spawn_blocking(pick_cover_image_file_dialog)
                .await
                .ok()
                .flatten();
            let Some(path) = picked else {
                return;
            };
            let res = tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&path).map_err(|e| format!("读取封面图片失败: {e}"))?;
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err("封面图片不能超过 8 MB".to_string());
                }
                let mime = audio_tags::sniff_image_mime(&bytes)
                    .ok_or_else(|| "不支持的图片格式（支持 PNG / JPEG / WebP / BMP / GIF）".to_string())?;
                Ok((bytes, mime.to_string()))
            })
            .await
            .map_err(|e| format!("读取封面任务异常: {e}"))
            .and_then(|r| r);
            let _ = tx.send(AsyncMsg::MetadataEditorCoverPicked(res));
            Self::post_ui_wake(hwnd);
        });
    }

    pub(in crate::app_ui) fn apply_metadata_editor_cover_picked(
        &mut self,
        res: Result<(Vec<u8>, String), String>,
    ) {
        let Some(modal) = self.metadata_editor.as_mut() else {
            return;
        };
        match res {
            Ok((bytes, mime)) => {
                self.metadata_editor_rev = self.metadata_editor_rev.wrapping_add(1);
                let key = format!(
                    "meta-edit-preview://{}#{}",
                    modal.track_id, self.metadata_editor_rev
                );
                self.pending_art_bytes
                    .push_front((key.clone(), false, bytes.clone()));
                modal.cover_bytes = Some(bytes);
                modal.cover_mime = Some(mime);
                modal.cover_dirty = true;
                modal.cover_preview_key = Some(key);
                modal.cover_rev = self.metadata_editor_rev;
                modal.error = None;
            }
            Err(err) => {
                modal.error = Some(err);
            }
        }
    }

    pub(in crate::app_ui) fn submit_metadata_editor_save(&mut self) {
        let Some(modal) = self.metadata_editor.as_mut() else {
            return;
        };
        if modal.saving {
            return;
        }
        let trim_opt = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let title_opt = trim_opt(&modal.fields[0]);
        let artist_opt = trim_opt(&modal.fields[1]);
        let album_opt = trim_opt(&modal.fields[2]);
        let album_artist_opt = trim_opt(&modal.fields[3]);
        let year_str = modal.fields[4].trim();
        let year = if year_str.is_empty() {
            None
        } else {
            match year_str.parse::<u32>() {
                Ok(y) if (1000..=9999).contains(&y) => Some(y),
                _ => {
                    modal.error = Some("年份需为 4 位数字（1000–9999）".to_string());
                    return;
                }
            }
        };
        let track_str = modal.fields[5].trim();
        let track_number = if track_str.is_empty() {
            None
        } else {
            match track_str.parse::<u32>() {
                Ok(n) if n > 0 => Some(n),
                _ => {
                    modal.error = Some("音轨号需为正整数".to_string());
                    return;
                }
            }
        };

        let meta = AudioTagMetadata {
            title: title_opt.clone(),
            artist: artist_opt.clone(),
            album: album_opt.clone(),
            album_artist: album_artist_opt.clone(),
            track_number,
            disc_number: None,
            year,
            lyrics: None,
            cover_bytes: if modal.cover_dirty {
                modal.cover_bytes.clone()
            } else {
                None
            },
            cover_mime: if modal.cover_dirty {
                modal.cover_mime.clone()
            } else {
                None
            },
        };

        let track_id = modal.track_id.clone();
        let file_path = modal.file_path.clone();
        let title_out = title_opt.unwrap_or_else(|| modal.original_title.clone());
        let artist_out = artist_opt.unwrap_or_else(|| modal.original_artist.clone());
        let album_out = album_opt.unwrap_or_else(|| modal.original_album.clone());
        let album_artist_out = album_artist_opt.unwrap_or_default();
        let cover_changed = modal.cover_dirty;
        let cover_bytes = if cover_changed {
            modal.cover_bytes.clone()
        } else {
            None
        };
        let rematch_after_save = modal.rematch_after_save;
        let cover_rev = modal.cover_rev;
        modal.error = None;

        if self.wake_hwnd == 0 {
            let outcome = audio_tags::write_audio_tags_atomic(
                &file_path,
                &meta,
                &TagWriteOptions {
                    preserve_existing: false,
                },
            );
            self.apply_metadata_editor_saved(
                track_id,
                file_path,
                title_out,
                artist_out,
                album_out,
                album_artist_out,
                year,
                track_number,
                cover_changed,
                cover_rev,
                cover_bytes,
                rematch_after_save,
                outcome,
            );
            return;
        }

        modal.saving = true;
        let tx = self.tx.clone();
        let hwnd = self.wake_hwnd;
        self.rt.spawn(async move {
            let path_for_write = file_path.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                audio_tags::write_audio_tags_atomic(
                    &path_for_write,
                    &meta,
                    &TagWriteOptions {
                        preserve_existing: false,
                    },
                )
            })
            .await
            .map_err(|e| format!("保存元数据任务异常: {e}"))
            .and_then(|r| r);
            let _ = tx.send(AsyncMsg::MetadataEditorSaved {
                track_id,
                file_path,
                title: title_out,
                artist: artist_out,
                album: album_out,
                album_artist: album_artist_out,
                year,
                track_number,
                cover_changed,
                cover_rev,
                cover_bytes,
                rematch_after_save,
                outcome,
            });
            Self::post_ui_wake(hwnd);
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app_ui) fn apply_metadata_editor_saved(
        &mut self,
        track_id: String,
        _file_path: PathBuf,
        title: String,
        artist: String,
        album: String,
        _album_artist: String,
        _year: Option<u32>,
        _track_number: Option<u32>,
        cover_changed: bool,
        cover_rev: u64,
        cover_bytes: Option<Vec<u8>>,
        rematch_after_save: bool,
        outcome: Result<audio_tags::TagWriteOutcome, String>,
    ) {
        if let Err(err) = outcome {
            if let Some(modal) = self.metadata_editor.as_mut() {
                modal.saving = false;
                modal.error = Some(err.clone());
            } else {
                self.set_banner(format!("保存元数据失败：{err}"), true);
            }
            return;
        }

        let new_art_key = if cover_changed {
            cover_bytes.map(|bytes| {
                let key = format!("local-edit://{track_id}#{cover_rev}");
                self.pending_art_bytes
                    .push_front((key.clone(), true, bytes));
                key
            })
        } else {
            None
        };

        let mut updated_track: Option<AgentTrackInput> = None;
        let patch_track = |tr: &mut AgentTrackInput| {
            tr.name = title.clone();
            tr.artist_name = artist.clone();
            tr.album_name = album.clone();
            if let Some(ref art) = new_art_key {
                tr.artwork_url = Some(art.clone());
            }
        };

        for tr in &mut self.local_songs {
            if tr.id == track_id {
                patch_track(tr);
                if updated_track.is_none() {
                    updated_track = Some(tr.clone());
                }
            }
        }
        for tr in &mut self.search_local_songs {
            if tr.id == track_id {
                patch_track(tr);
            }
        }
        if let Some(ref mut detail) = self.detail_data {
            for tr in &mut detail.tracks {
                if tr.id == track_id {
                    patch_track(tr);
                    if updated_track.is_none() {
                        updated_track = Some(tr.clone());
                    }
                }
            }
        }
        if let Some(ref mut m) = self.metadata_editor {
            m.saving = false;
        }
        let is_playing_this = self
            .smtc
            .adam_id
            .as_deref()
            .is_some_and(|aid| aid == track_id);
        let duration_sec = self
            .metadata_editor
            .as_ref()
            .map(|m| m.duration_sec)
            .or_else(|| updated_track.as_ref().map(|t| t.duration_sec))
            .unwrap_or(0.0);
        let orig_title = self
            .metadata_editor
            .as_ref()
            .map(|m| m.original_title.clone())
            .unwrap_or_default();
        let orig_artist = self
            .metadata_editor
            .as_ref()
            .map(|m| m.original_artist.clone())
            .unwrap_or_default();
        let orig_album = self
            .metadata_editor
            .as_ref()
            .map(|m| m.original_album.clone())
            .unwrap_or_default();

        if is_playing_this {
            self.smtc.title = title.clone();
            self.smtc.artist = artist.clone();
            self.smtc.album = album.clone();
            if let Some(ref art) = new_art_key {
                self.smtc.artwork_url = Some(art.clone());
            }
            self.lyrics_view.sync_track_meta(&title, &artist);
        }

        self.local_lib_rev = self.local_lib_rev.wrapping_add(1);
        self.detail_data_rev = self.detail_data_rev.wrapping_add(1);
        self.search_results_rev = self.search_results_rev.wrapping_add(1);
        self.close_metadata_editor();

        if rematch_after_save {
            local_media::clear_cover_cache_for_track(
                &orig_title,
                &orig_artist,
                &orig_album,
                Some(&track_id),
            );
            local_media::clear_cover_cache_for_track(&title, &artist, &album, Some(&track_id));
            lyrics::invalidate_lyrics_cache_for_track(Some(&track_id), &orig_title, &orig_artist);
            lyrics::invalidate_lyrics_cache_for_track(Some(&track_id), &title, &artist);
            if self.wake_hwnd != 0 {
                if !cover_changed {
                    let tr_id = track_id.clone();
                    let t_c = title.clone();
                    let a_c = artist.clone();
                    let al_c = album.clone();
                    let tx = self.tx.clone();
                    let hwnd = self.wake_hwnd;
                    self.rt.spawn(async move {
                        let artwork_url = local_media::match_online_cover_for_local_track(
                            &tr_id,
                            &t_c,
                            &a_c,
                            &al_c,
                            duration_sec,
                        )
                        .await;
                        let _ = tx.send(AsyncMsg::LocalTrackCoverRematched {
                            track_id: tr_id,
                            artwork_url,
                            title: t_c,
                        });
                        Self::post_ui_wake(hwnd);
                    });
                }
                if is_playing_this {
                    self.set_lyrics_offset(0.0);
                    self.attach_current_lyrics(None);
                    self.lyrics_view.invalidate_layout_cache();
                    let key = lyrics::make_lyrics_cache_key(Some(&track_id), &title, &artist);
                    self.current_lyrics_key = key.clone();
                    self.dispatch_lyrics_fetch(
                        key,
                        Some(track_id),
                        title.clone(),
                        artist,
                        album,
                        if self.smtc.duration_sec > 1.0 {
                            self.smtc.duration_sec
                        } else {
                            duration_sec
                        },
                        true,
                    );
                }
            }
        }

        self.set_banner("已保存元数据".to_string(), false);
    }

    pub(in crate::app_ui) fn draw_metadata_editor_modal(
        &mut self,
        r: &mut D2DRenderer,
        win_rect: RectF,
    ) {
        let is_closing = self.metadata_editor.is_none();
        let Some(mut modal) = (if is_closing {
            self.closing_metadata_editor.take()
        } else {
            self.metadata_editor.take()
        }) else {
            return;
        };
        let open_t = if is_closing {
            self.metadata_editor_open_spring.value
        } else {
            self.metadata_editor_open_spring.value.max(0.015)
        };
        let hit_mark = self.hit_regions.len();
        let is_light = Theme::is_light();
        let mw = 520.0_f32.min((win_rect.w - 40.0).max(340.0));
        let mh = 560.0_f32.min((win_rect.h - 40.0).max(400.0));
        let base_panel = RectF::new(
            win_rect.x + (win_rect.w - mw) * 0.5,
            win_rect.y + (win_rect.h - mh) * 0.5,
            mw,
            mh,
        );

        let Some((panel, ease, pushed_fade, pushed_clip)) = self.begin_settings_style_modal_shell(
            r,
            win_rect,
            base_panel,
            open_t,
            is_closing,
            UiAction::CloseMetadataEditor,
            true,
            18.0,
        ) else {
            if is_closing {
                self.hit_regions.truncate(hit_mark);
                self.closing_metadata_editor = Some(modal);
            } else {
                self.metadata_editor = Some(modal);
            }
            return;
        };

        let ios_blue = if is_light {
            Color::rgb(0, 113, 227)
        } else {
            Color::rgb(10, 132, 255)
        };
        let px = panel.x + 26.0;
        let pw = panel.w - 52.0;

        // Header
        r.draw_text(
            "编辑元数据",
            RectF::new(px, panel.y + 18.0, pw - 40.0, 28.0),
            20.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        // Top cover preview + picker button + filename
        let cover_y = panel.y + 58.0;
        let cover_sz = 88.0;
        let cover_rc = RectF::new(px, cover_y, cover_sz, cover_sz);
        let drew_cover = modal
            .cover_preview_key
            .as_deref()
            .is_some_and(|k| r.draw_rounded_artwork(k, false, cover_rc, 12.0, 1.0));
        if !drew_cover {
            let ph_bg = if is_light {
                Color::rgba(15, 23, 42, 0.06)
            } else {
                Color::rgba(255, 255, 255, 0.08)
            };
            r.fill_rounded_rect(cover_rc, 12.0, ph_bg);
            r.draw_icon(
                SfIcon::MusicNote,
                cover_rc.inset(26.0, 26.0),
                Theme::text_muted(),
            );
        }
        let info_x = cover_rc.right() + 18.0;
        let info_w = (panel.right() - 26.0 - info_x).max(80.0);
        let fname = modal
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        r.draw_text(
            &fname,
            RectF::new(info_x, cover_y + 10.0, info_w, 22.0),
            13.0,
            600,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let pick_btn = RectF::new(info_x, cover_y + 42.0, 118.0, 32.0);
        self.draw_modal_capsule_button(
            r,
            pick_btn,
            GlassBtnVariant::Regular,
            "选择封面…",
            12.8,
            500,
            Theme::text_primary(),
            (!is_closing && !modal.saving).then_some(UiAction::MetadataEditorPickCover),
        );

        // 6 labeled text fields (4 full-width + Year/Track side-by-side)
        let mut fy = cover_rc.bottom() + 20.0;
        let label_h = 18.0;
        let field_h = 34.0;
        let row_gap = 10.0;
        let mut rects = [RectF::default(); METADATA_FIELD_COUNT];
        let input_bg = if is_light {
            Color::rgba(15, 23, 42, 0.05)
        } else {
            Color::rgba(255, 255, 255, 0.08)
        };
        let input_border = if is_light {
            Color::rgba(15, 23, 42, 0.14)
        } else {
            Color::rgba(255, 255, 255, 0.14)
        };

        for idx in 0..4usize {
            r.draw_text(
                METADATA_FIELD_LABELS[idx],
                RectF::new(px, fy, pw, label_h),
                12.0,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            fy += label_h + 2.0;
            let rc = RectF::new(px, fy, pw, field_h);
            rects[idx] = rc;
            let is_focused = !is_closing && modal.focused_field == idx as u8;
            r.fill_rounded_rect(rc, 8.0, input_bg);
            r.stroke_rounded_rect(
                rc.inset(0.5, 0.5),
                7.5,
                if is_focused { ios_blue } else { input_border },
                if is_focused { 1.4 } else { 1.0 },
            );
            let inner = rc.inset(10.0, 4.0);
            if is_focused {
                let text = modal.fields[idx].clone();
                let style = FieldTextStyle {
                    size: 13.2,
                    weight: 400,
                    color: Theme::text_primary(),
                    accent: ios_blue,
                    mono: false,
                };
                self.field_edit
                    .draw(r, TextFieldId::MetadataField(idx as u8), &text, inner, style);
            } else {
                r.draw_text_raw(
                    &modal.fields[idx],
                    inner,
                    13.2,
                    400,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            if !is_closing {
                self.hit_regions.push(HitRegion {
                    rect: rc,
                    action: UiAction::FocusMetadataField(idx as u8),
                });
            }
            fy += field_h + row_gap;
        }

        // Year & Track # side-by-side
        let half_gap = 14.0;
        let half_w = (pw - half_gap) * 0.5;
        for (col, idx) in [4usize, 5usize].into_iter().enumerate() {
            let fx = px + col as f32 * (half_w + half_gap);
            r.draw_text(
                METADATA_FIELD_LABELS[idx],
                RectF::new(fx, fy, half_w, label_h),
                12.0,
                500,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
            let rc = RectF::new(fx, fy + label_h + 2.0, half_w, field_h);
            rects[idx] = rc;
            let is_focused = !is_closing && modal.focused_field == idx as u8;
            r.fill_rounded_rect(rc, 8.0, input_bg);
            r.stroke_rounded_rect(
                rc.inset(0.5, 0.5),
                7.5,
                if is_focused { ios_blue } else { input_border },
                if is_focused { 1.4 } else { 1.0 },
            );
            let inner = rc.inset(10.0, 4.0);
            if is_focused {
                let text = modal.fields[idx].clone();
                let style = FieldTextStyle {
                    size: 13.2,
                    weight: 400,
                    color: Theme::text_primary(),
                    accent: ios_blue,
                    mono: false,
                };
                self.field_edit
                    .draw(r, TextFieldId::MetadataField(idx as u8), &text, inner, style);
            } else {
                r.draw_text_raw(
                    &modal.fields[idx],
                    inner,
                    13.2,
                    400,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
            }
            if !is_closing {
                self.hit_regions.push(HitRegion {
                    rect: rc,
                    action: UiAction::FocusMetadataField(idx as u8),
                });
            }
        }
        modal.field_rects = rects;
        fy += label_h + 2.0 + field_h + 14.0;

        // Toggle row: rematch cover & lyrics after save
        let toggle_row = RectF::new(px, fy, pw, 32.0);
        r.draw_text(
            "保存后重新匹配封面与歌词",
            RectF::new(px, fy, pw - 56.0, 32.0),
            13.2,
            500,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        let sw_rc = RectF::new(panel.right() - 26.0 - 44.0, fy + 4.0, 44.0, 24.0);
        let sw_bg = if modal.rematch_after_save {
            if is_light {
                Color::rgb(52, 199, 89)
            } else {
                Color::rgb(48, 209, 88)
            }
        } else if is_light {
            Color::rgba(15, 23, 42, 0.16)
        } else {
            Color::rgba(255, 255, 255, 0.22)
        };
        r.fill_rounded_rect(sw_rc, 12.0, sw_bg);
        let knob_x = if modal.rematch_after_save {
            sw_rc.right() - 12.0
        } else {
            sw_rc.x + 12.0
        };
        r.fill_circle(knob_x, sw_rc.center_y(), 9.5, Color::rgb(255, 255, 255));
        if !is_closing && !modal.saving {
            self.hit_regions.push(HitRegion {
                rect: toggle_row,
                action: UiAction::MetadataEditorToggleRematch,
            });
        }
        fy += 36.0;

        if let Some(ref err) = modal.error {
            r.draw_text(
                err,
                RectF::new(px, fy, pw, 22.0),
                12.0,
                500,
                Color::rgb(255, 69, 58),
                TextAlign::Left,
                true,
                false,
            );
        }

        // Bottom buttons (Cancel / Save)
        let btn_h = 34.0;
        let btn_y = panel.bottom() - 22.0 - btn_h;
        let save_btn = RectF::new(panel.right() - 26.0 - 98.0, btn_y, 98.0, btn_h);
        let cancel_btn = RectF::new(save_btn.x - 10.0 - 88.0, btn_y, 88.0, btn_h);
        self.draw_modal_capsule_button(
            r,
            cancel_btn,
            GlassBtnVariant::Regular,
            "取消",
            13.0,
            500,
            Theme::text_primary(),
            (!is_closing).then_some(UiAction::CloseMetadataEditor),
        );
        self.draw_modal_capsule_button(
            r,
            save_btn,
            GlassBtnVariant::Tinted(ios_blue),
            if modal.saving { "保存中…" } else { "保存" },
            13.0,
            600,
            Self::modal_tinted_fg(ios_blue),
            (!is_closing && !modal.saving).then_some(UiAction::MetadataEditorSave),
        );

        Self::finish_settings_style_modal_shell(r, panel, ease, pushed_fade, pushed_clip, 18.0);
        if is_closing {
            self.hit_regions.truncate(hit_mark);
            self.closing_metadata_editor = Some(modal);
        } else {
            self.metadata_editor = Some(modal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png_bytes() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82, 0u8, 0u8, 0u8, 0u8,
            0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8,
            0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8,
            0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8,
            0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8,
        ]
    }

    #[test]
    fn metadata_editor_opens_edits_saves_wav_and_refreshes_local_songs() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("metadata_editor_wav");
        let dir = crate::paths::am_import_root_dir().join("meta_edit_test");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("sample.wav");
        std::fs::write(&wav, crate::local_media::numbered_test_wav()).unwrap();

        let id = format!("local:{}", wav.to_string_lossy());
        let tr = AgentTrackInput {
            id: id.clone(),
            name: "旧标题".to_string(),
            artist_name: "旧艺人".to_string(),
            album_name: "旧专辑".to_string(),
            duration_sec: 1.0,
            ..Default::default()
        };

        let mut ui = AppUi::new(0);
        ui.local_songs.push(tr.clone());
        ui.smtc.adam_id = Some(id.clone());
        ui.smtc.title = "旧标题".to_string();

        ui.open_metadata_editor_for_track(&tr);
        assert!(ui.metadata_editor.is_some());
        {
            let m = ui.metadata_editor.as_mut().unwrap();
            m.fields[0] = "新标题".to_string();
            m.fields[1] = "新艺人".to_string();
            m.fields[2] = "新专辑".to_string();
            m.fields[3] = "新专辑艺人".to_string();
            m.fields[4] = "2026".to_string();
            m.fields[5] = "7".to_string();
            m.cover_bytes = Some(minimal_png_bytes());
            m.cover_mime = Some("image/png".to_string());
            m.cover_dirty = true;
            m.rematch_after_save = false;
        }
        ui.submit_metadata_editor_save();

        assert!(ui.metadata_editor.is_none(), "modal should close after sync save");
        assert_eq!(ui.local_songs[0].name, "新标题");
        assert_eq!(ui.local_songs[0].artist_name, "新艺人");
        assert_eq!(ui.local_songs[0].album_name, "新专辑");
        assert_eq!(ui.smtc.title, "新标题");

        let read_back = audio_tags::read_audio_tags(&wav).expect("tags written to wav");
        assert_eq!(read_back.title.as_deref(), Some("新标题"));
        assert_eq!(read_back.artist.as_deref(), Some("新艺人"));
        assert_eq!(read_back.album.as_deref(), Some("新专辑"));
        assert_eq!(read_back.album_artist.as_deref(), Some("新专辑艺人"));
        assert_eq!(read_back.year, Some(2026));
        assert_eq!(read_back.track_number, Some(7));
        assert!(read_back.cover_bytes.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
