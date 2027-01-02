//! Dedicated UI module for Custom Audio Sources (`自定义音源`) & Track Download Manager (`支持下载`).
//!
//! Exposes [`AppUi::draw_custom_sources_section`] so both the `PlaybackBackend::CustomSource` Home page
//! and the Settings -> Sources sub-page can mount the exact same Apple-HIG inset-grouped management UI
//! with minimal edits to shared files.

use super::settings_widgets::{
    RowKind, SettingsToggleId, SETTINGS_DEPENDENT_ROW_H, SETTINGS_NOTE_ROW_H,
};
use super::*;
use crate::custom_sources::downloader::{self, DownloadTaskSnapshot, DownloadTaskStatus};
use crate::custom_sources::{CustomSourceFormat, CustomSourceRegistry};

/// Self-contained UI state for the Custom Audio Sources & Track Download Manager panel.
#[derive(Clone, Debug, Default)]
pub struct CustomSourceUiState {
    pub registry: CustomSourceRegistry,
    pub url_input: String,
    pub url_focused: bool,
    pub url_box_rect: RectF,
    pub importing: bool,
    pub refreshing_id: Option<String>,
    pub catalog_refreshing_id: Option<String>,
    pub custom_quality_input: String,
    pub custom_quality_focused: bool,
    pub custom_quality_box_rect: RectF,
    pub custom_quality_target_platform: Option<String>,
    pub per_platform_expanded: bool,
    pub dl_custom_quality_input: String,
    pub dl_custom_quality_focused: bool,
    pub dl_custom_quality_box_rect: RectF,
    pub dl_custom_quality_target_platform: Option<String>,
    pub dl_per_platform_expanded: bool,
    pub status_msg: Option<(String, bool)>,
    pub last_download_rev: u64,
    pub download_tasks: Vec<DownloadTaskSnapshot>,
}

/// Opens a native Win32 Open File Dialog filtered strictly to `.js` Custom Source scripts.
pub(in crate::app_ui) fn pick_custom_source_js_file_dialog() -> Option<PathBuf> {
    unsafe {
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Controls::Dialogs::{
            GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        };

        let mut file_buf = [0u16; 1024];
        let filter: Vec<u16> = crate::i18n::dialog_text_utf16("JavaScript 音源 (*.js)\0*.js\0All Files (*.*)\0*.*\0\0");

        let mut ofn = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: HWND::default(),
            lpstrFilter: PCWSTR(filter.as_ptr()),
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

fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_badge_palette(fmt: CustomSourceFormat, is_light: bool) -> (Color, Color) {
    match (fmt, is_light) {
        (CustomSourceFormat::LxMusic, true) => {
            (Color::rgba(124, 58, 237, 0.14), Color::rgb(109, 40, 217))
        }
        (CustomSourceFormat::LxMusic, false) => {
            (Color::rgba(139, 92, 246, 0.22), Color::rgb(196, 181, 253))
        }
        (CustomSourceFormat::MusicFree, true) => {
            (Color::rgba(13, 148, 136, 0.14), Color::rgb(15, 118, 110))
        }
        (CustomSourceFormat::MusicFree, false) => {
            (Color::rgba(20, 184, 166, 0.22), Color::rgb(94, 234, 212))
        }
        (CustomSourceFormat::SimpleJs, true) => {
            (Color::rgba(217, 119, 6, 0.14), Color::rgb(180, 83, 9))
        }
        (CustomSourceFormat::SimpleJs, false) => {
            (Color::rgba(245, 158, 11, 0.22), Color::rgb(252, 211, 77))
        }
    }
}

impl AppUi {
    /// Syncs live track download task snapshots whenever the global downloader revision increments.
    pub(in crate::app_ui) fn sync_custom_download_tasks(&mut self) -> bool {
        let rev = downloader::download_state_rev();
        if rev != self.custom_source_ui.last_download_rev {
            let prev = &self.custom_source_ui.download_tasks;
            let next = downloader::list_download_tasks();
            let newly_failed = next.iter().rev().find_map(|task| {
                if let DownloadTaskStatus::Failed { ref error } = task.status {
                    let was_failed = prev.iter().any(|old| {
                        old.task_id == task.task_id
                            && matches!(old.status, DownloadTaskStatus::Failed { .. })
                    });
                    if !was_failed && !self.custom_source_ui.download_tasks.is_empty() {
                        let prev_saw_task = prev.iter().any(|old| old.task_id == task.task_id);
                        if prev_saw_task {
                            return Some((task.track.name.clone(), error.clone()));
                        }
                    }
                }
                None
            });
            let newly_completed = next.iter().any(|task| {
                if matches!(task.status, DownloadTaskStatus::Completed { .. }) {
                    let was_done = prev.iter().any(|old| {
                        old.task_id == task.task_id
                            && matches!(old.status, DownloadTaskStatus::Completed { .. })
                    });
                    let prev_saw = prev.iter().any(|old| old.task_id == task.task_id);
                    prev_saw && !was_done
                } else {
                    false
                }
            });
            self.custom_source_ui.last_download_rev = rev;
            self.custom_source_ui.download_tasks = next;
            if newly_completed {
                self.fetch_library_route(&PageRoute::LibDownloads);
            }
            if let Some((name, err)) = newly_failed {
                self.set_banner(format!("下载「{name}」失败：{err}"), true);
            }
            return true;
        }
        false
    }

    /// Reloads persisted custom source registry from disk (safe in both normal and sandbox modes).
    pub(in crate::app_ui) fn reload_custom_source_registry(&mut self) {
        self.custom_source_ui.registry = crate::custom_sources::load_registry();
    }

    /// Returns `true` if `track` can be downloaded via AM-Light's Track Download Manager.
    pub(in crate::app_ui) fn is_track_downloadable(&self, tr: &AgentTrackInput) -> bool {
        let id = tr.id.trim();
        if id.starts_with("local:")
            || id.starts_with("webdav:")
            || id.starts_with("subsonic:")
            || id.starts_with(am_import::AM_PENDING_ID_PREFIX)
            || tr.audio_traits.iter().any(|a| a == "am-pending-sync")
        {
            return false;
        }
        id.starts_with(crate::custom_sources::CUSTOM_TRACK_ID_PREFIX)
            || id.starts_with("ne:")
            || id.starts_with("qq:")
            || id.starts_with("kg:")
            || id.starts_with("pod:")
            || id.starts_with("bili:")
            || id.starts_with("http://")
            || id.starts_with("https://")
            || matches!(
                self.settings.playback_backend,
                PlaybackBackend::AppleMusicNative
                    | PlaybackBackend::AppleMusicWeb
                    | PlaybackBackend::CustomSource
                    | PlaybackBackend::NetEase
                    | PlaybackBackend::QQMusic
                    | PlaybackBackend::KuGou
                    | PlaybackBackend::Bilibili
                    | PlaybackBackend::ApplePodcasts
            )
            || self.custom_source_ui.registry.active_source().is_some()
    }

    /// Enqueues a background track download for `track` and notifies the UI thread on chunk progress.
    pub(in crate::app_ui) fn enqueue_track_download(&mut self, track: AgentTrackInput) {
        if (track.id.starts_with("ne:") || track.kind.as_deref() == Some("ne-song"))
            && self.custom_source_ui.registry.active_source().is_none()
        {
            let ne_acc = netease_api::inspect_ne_track_access(&track);
            if ne_acc.no_copyright && ne_acc.play == netease_api::NePlayAccess::Unavailable {
                self.set_banner(
                    format!("「{}」在网易云暂无版权，无法下载", track.name),
                    true,
                );
                return;
            }
            if !ne_acc.no_copyright
                && (ne_acc.is_paid_album
                    || (ne_acc.requires_vip && !self.netease_account.is_vip))
            {
                if let Some(reason) = ne_acc.download_blocked_reason(&track.name) {
                    self.set_banner(reason, true);
                    return;
                }
            }
        }
        let target_dir = downloader::resolve_download_dir(&self.settings.download_dir);
        let (ne_ck, _) = runtime_ctx::netease_stream_creds();
        let (qq_ck, _) = runtime_ctx::qq_stream_creds();
        let (kg_ck, _) = runtime_ctx::kugou_stream_creds();
        let (bili_ck, _, bili_cdn, bili_dolby) = runtime_ctx::bili_stream_creds();
        let ne_q = self.settings.download_netease_quality;
        let qq_q = self.settings.download_qq_quality;
        let kg_q = self.settings.download_kugou_quality;
        let bili_q = self.settings.download_bili_quality;
        let am_q = self.settings.download_apple_music_quality;
        let sp_q = self.settings.download_spotify_quality;

        let tid = track.id.trim();
        let cs_platform = crate::custom_sources::parse_custom_track_id(tid)
            .map(|(_, p, _)| p)
            .unwrap_or_else(|| {
                if tid.starts_with("ne:") || track.kind.as_deref() == Some("ne-song") {
                    "wy"
                } else if tid.starts_with("qq:") || track.kind.as_deref() == Some("qq-song") {
                    "tx"
                } else if tid.starts_with("kg:") || track.kind.as_deref() == Some("kg-song") {
                    "kg"
                } else {
                    "custom"
                }
            });
        let cs_q = self
            .settings
            .effective_custom_source_download_quality(cs_platform)
            .to_string();
        let cs_q_label = self
            .custom_source_ui
            .registry
            .active_source()
            .map(|s| s.meta.quality_display_label(&cs_q))
            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&cs_q));
        let (resolve_q, display_quality) = if tid.starts_with("ne:")
            || track.kind.as_deref() == Some("ne-song")
        {
            (
                ne_q.custom_source_fallback_str().to_string(),
                ne_q.label().to_string(),
            )
        } else if tid.starts_with("qq:") || track.kind.as_deref() == Some("qq-song") {
            (
                qq_q.custom_source_fallback_str().to_string(),
                qq_q.label().to_string(),
            )
        } else if tid.starts_with("kg:") || track.kind.as_deref() == Some("kg-song") {
            (
                kg_q.custom_source_fallback_str().to_string(),
                kg_q.label().to_string(),
            )
        } else if tid.starts_with("bili:") || track.kind.as_deref() == Some("bili-audio") {
            (cs_q.clone(), bili_q.label().to_string())
        } else if tid.starts_with("cs:") {
            (cs_q.clone(), cs_q_label)
        } else if tid.starts_with("sp:") {
            (
                sp_q.custom_source_fallback_str().to_string(),
                sp_q.label().to_string(),
            )
        } else if !tid.contains(':') && !tid.is_empty() && tid.bytes().all(|b| b.is_ascii_digit()) {
            (
                am_q.custom_source_fallback_str().to_string(),
                am_q.label().to_string(),
            )
        } else {
            (cs_q.clone(), cs_q_label)
        };
        let spec = downloader::DownloadStreamSpec::ResolveByTrack {
            quality: resolve_q,
            apple_music_quality: am_q,
            netease_cookie: ne_ck,
            netease_quality: ne_q,
            qq_cookie: qq_ck,
            qq_quality: qq_q,
            kugou_cookie: kg_ck,
            kugou_quality: kg_q,
            bili_cookie: bili_ck,
            bili_quality: bili_q,
            bili_cdn_pref: bili_cdn,
            bili_prefer_dolby: bili_dolby,
        };
        let tag_cfg = self.current_download_tag_config();
        let hwnd = self.wake_hwnd;
        let snap = downloader::enqueue_download_task_with_tags(
            self.rt.handle(),
            track.clone(),
            target_dir,
            display_quality,
            spec,
            Some(tag_cfg),
            move || {
                Self::post_ui_wake(hwnd);
            },
        );
        self.sync_custom_download_tasks();
        self.set_banner(format!("已加入下载队列：{}", snap.track.name), false);
    }

    /// Builds the current post-download embedded tag / cover / lyrics configuration from settings.
    pub(in crate::app_ui) fn current_download_tag_config(
        &self,
    ) -> crate::audio_tags::DownloadTagConfig {
        crate::audio_tags::DownloadTagConfig {
            embed_tags: self.settings.download_embed_tags,
            embed_lyrics: self.settings.download_embed_tags && self.settings.download_embed_lyrics,
            export_lrc: self.settings.download_export_lrc,
            lyrics_pref: self.lyrics_view.source_pref,
            storefront: self.settings.storefront.clone(),
            user_token: non_empty_opt(&self.settings.user_token),
        }
    }

    /// Renders the dedicated Home page when `PlaybackBackend::CustomSource` is active.
    pub(in crate::app_ui) fn draw_custom_sources_home_page(
        &mut self,
        r: &mut D2DRenderer,
        x0: f32,
        mut y: f32,
        w: f32,
    ) -> f32 {
        let view_h = r.logical_height();
        let cw = w.min(760.0);
        let cx = x0 + ((w - cw) * 0.5).max(0.0);
        let accent = PlaybackBackend::CustomSource.accent_color();
        let is_light = Theme::is_light();

        // Page Header
        r.draw_text(
            "自定义音源",
            RectF::new(cx, y, (cw - 190.0).max(160.0), 38.0),
            28.0,
            700,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );

        // Active source status pill on top right
        let active_opt = self.custom_source_ui.registry.active_source().cloned();
        let (pill_lbl, pill_bg, pill_fg) = if let Some(ref act) = active_opt {
            (
                format!("当前：{}", act.meta.name),
                if is_light {
                    accent.with_alpha(0.13)
                } else {
                    accent.with_alpha(0.22)
                },
                if is_light {
                    Color::rgb(109, 40, 217)
                } else {
                    Color::rgb(216, 180, 254)
                },
            )
        } else {
            (
                "未启用音源".to_string(),
                Theme::ink(0.08),
                Theme::text_secondary(),
            )
        };
        let status_pill = RectF::new(cx + cw - 182.0, y + 6.0, 182.0, 28.0);
        r.fill_rounded_rect(status_pill, 14.0, pill_bg);
        r.stroke_rounded_rect(status_pill, 14.0, pill_fg.with_alpha(0.28), 0.85);
        r.draw_text(
            &pill_lbl,
            status_pill.inset(10.0, 0.0),
            11.8,
            600,
            pill_fg,
            TextAlign::Center,
            true,
            false,
        );

        y += 38.0;
        y += 12.0;

        y = self.draw_custom_sources_section(r, cx, y, cw, view_h);
        y = self.draw_downloads_section(r, cx, y, cw, view_h);
        y = self.draw_download_quality_card(r, cx, y, cw, view_h);
        self.draw_download_tag_options_card(r, cx, y, cw, view_h)
    }

    /// The link field keeps its place after its page is left, so ask before using that place.
    pub(in crate::app_ui) fn custom_source_url_box_shown(&self) -> bool {
        match self.route {
            PageRoute::Settings => {
                self.settings_nav.active_detail == Some(settings_nav::SettingsDetailPage::CustomSources)
            }
            PageRoute::Home | PageRoute::Browse => {
                self.settings.playback_backend == PlaybackBackend::CustomSource
            }
            _ => false,
        }
    }

    /// Import and list of custom sources, on their home page and in the settings.
    pub(in crate::app_ui) fn draw_custom_sources_section(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let accent = PlaybackBackend::CustomSource.accent_color();
        self.custom_source_ui.url_box_rect = RectF::default();
        self.custom_source_ui.custom_quality_box_rect = RectF::default();

        // --------------------------------------------------------------------
        // 1. Import Card: Online URL + Local .js Picker + Dynamic Quality Catalog
        // --------------------------------------------------------------------
        let active_meta_opt = self
            .custom_source_ui
            .registry
            .active_source()
            .map(|s| (s.id.clone(), s.meta.clone()));
        let catalog_quals: Vec<String> = active_meta_opt
            .as_ref()
            .map(|(_, m)| m.aggregate_catalog_qualities())
            .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
        let cur_q = self.settings.custom_source_quality.clone();
        let mut display_quals = catalog_quals.clone();
        if !cur_q.trim().is_empty()
            && !display_quals
                .iter()
                .any(|x| x.eq_ignore_ascii_case(cur_q.trim()))
        {
            display_quals.push(cur_q.trim().to_string());
        }
        let q_rows = ((display_quals.len() + 3) / 4).max(1);
        let q_grid_h = (q_rows as f32) * 36.0 + 4.0;
        let catalog_platforms: Vec<String> = active_meta_opt
            .as_ref()
            .map(|(_, m)| m.catalog_platforms())
            .unwrap_or_default();
        let show_per_plat_toggle = !catalog_platforms.is_empty();
        let per_plat_expanded = show_per_plat_toggle && self.custom_source_ui.per_platform_expanded;
        let per_plat_body_h = if per_plat_expanded {
            catalog_platforms
                .iter()
                .map(|p| {
                    let qs = active_meta_opt
                        .as_ref()
                        .map(|(_, m)| m.qualities_for_platform(p))
                        .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
                    let mut cnt = qs.len() + 1; // +1 for "跟随统一"
                    if let Some(ov) = self.settings.custom_source_platform_qualities.get(p) {
                        if !ov.trim().is_empty()
                            && !qs.iter().any(|x| x.eq_ignore_ascii_case(ov.trim()))
                        {
                            cnt += 1;
                        }
                    }
                    let rows = ((cnt + 3) / 4).max(1);
                    24.0 + (rows as f32) * 34.0 + 8.0
                })
                .sum::<f32>()
                + 6.0
        } else {
            0.0
        };
        let per_plat_h = if show_per_plat_toggle {
            38.0 + per_plat_body_h
        } else {
            0.0
        };
        {
            let has_status = self.custom_source_ui.importing
                || self.custom_source_ui.status_msg.is_some();
            let import_h = 58.0f32;
            let status_h = if has_status { 28.0 } else { 0.0 };
            let q_header_h = 34.0f32;
            let custom_req_h = 44.0f32;
            let card_h = import_h + q_header_h + q_grid_h + custom_req_h + per_plat_h + status_h + 6.0;
            let footer = "支持洛雪音源 (LX) 和 MusicFree，自动读取平台音质目录并原样透传自定义音质代码。";
            let foot_h = Self::settings_footer_height(r, footer, cw);
            let sec_h = 25.0 + card_h + 6.0 + foot_h + 10.0;
            if settings_widgets::near_view(y, sec_h, view_h) {
                let cy = Self::draw_ipad_section_header(r, cx, y, cw, "导入音源");
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, false);

                // Row 1: URL input box + Online Import + Local Import .js
                let local_btn_w = Self::settings_button_width(r, "导入文件");
                let online_btn_w = Self::settings_button_width(r, "导入链接");
                let gap = 8.0f32;
                let input_w = (cw - 36.0 - local_btn_w - online_btn_w - gap * 2.0).max(150.0);
                let input_r = RectF::new(cx + 18.0, cy + 12.0, input_w, 34.0);
                self.custom_source_ui.url_box_rect = input_r;

                self.draw_settings_field_box(r, input_r, self.custom_source_ui.url_focused);

                if self.custom_source_ui.url_focused {
                    self.draw_focused_text_field(
                        r,
                        TextFieldId::CustomSourceUrl,
                        input_r.inset(11.0, 0.0),
                        FieldTextStyle {
                            size: 12.4,
                            weight: 400,
                            color: Theme::text_primary(),
                            accent,
                            mono: false,
                        },
                    );
                } else {
                    let empty = self.custom_source_ui.url_input.is_empty();
                    r.draw_text(
                        if empty {
                            "粘贴 .js 链接"
                        } else {
                            &self.custom_source_ui.url_input
                        },
                        input_r.inset(11.0, 0.0),
                        12.4,
                        400,
                        if empty { Theme::text_muted() } else { Theme::text_primary() },
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                self.hit_regions.push(HitRegion {
                    rect: input_r,
                    action: UiAction::FocusCustomSourceUrlInput,
                });

                let online_r = RectF::new(input_r.right() + gap, cy + 13.0, online_btn_w, 32.0);
                let import_lbl = if self.custom_source_ui.importing {
                    "正在导入…"
                } else {
                    "导入链接"
                };
                let can_online = !self.custom_source_ui.importing;
                self.draw_ipad_pill_btn(
                    r,
                    online_r,
                    import_lbl,
                    Some(accent),
                    false,
                    can_online.then_some(UiAction::CustomSourceImportUrl),
                );

                let local_r = RectF::new(online_r.right() + gap, cy + 13.0, local_btn_w, 32.0);
                self.draw_ipad_pill_btn(
                    r,
                    local_r,
                    "导入文件",
                    None,
                    false,
                    can_online.then_some(UiAction::CustomSourceImportLocalFile),
                );

                Self::draw_ipad_divider(r, cx, cw, cy + import_h);

                // Row 2: Dynamic Quality Catalog header + Refresh Catalog button
                let mut qy = cy + import_h;
                let catalog_summary = if active_meta_opt.is_some() {
                    format!(
                        "音质（{} 项 · 自动匹配平台）",
                        catalog_quals.len()
                    )
                } else {
                    "音质".to_string()
                };
                let refresh_btn_w = if active_meta_opt.is_some() {
                    Self::settings_button_width(r, "刷新目录")
                } else {
                    0.0
                };
                r.draw_text(
                    &catalog_summary,
                    RectF::new(cx + 18.0, qy + 6.0, (cw - 52.0 - refresh_btn_w).max(120.0), 24.0),
                    13.2,
                    500,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                if let Some((ref act_id, _)) = active_meta_opt {
                    let is_cat_ref = self
                        .custom_source_ui
                        .catalog_refreshing_id
                        .as_deref()
                        == Some(act_id.as_str());
                    self.draw_ipad_pill_btn(
                        r,
                        RectF::new(cx + cw - 18.0 - refresh_btn_w, qy + 5.0, refresh_btn_w, 26.0),
                        if is_cat_ref { "..." } else { "刷新目录" },
                        None,
                        false,
                        (!is_cat_ref).then(|| UiAction::CustomSourceRefreshCatalog(act_id.clone())),
                    );
                }
                qy += q_header_h;

                // Dynamic wrapped rows of up to 4 quality chips
                let chip_gap = 6.0f32;
                let row_w = (cw - 36.0).max(200.0);
                for (ri, chunk) in display_quals.chunks(4).enumerate() {
                    let cols = chunk.len().max(1);
                    let chip_w = (row_w - chip_gap * ((cols - 1) as f32)) / (cols as f32);
                    for (ci, qk) in chunk.iter().enumerate() {
                        let lbl = active_meta_opt
                            .as_ref()
                            .map(|(_, m)| m.quality_display_label(qk))
                            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(qk));
                        let sel = cur_q.eq_ignore_ascii_case(qk);
                        let br = RectF::new(
                            cx + 18.0 + (ci as f32) * (chip_w + chip_gap),
                            qy + (ri as f32) * 36.0,
                            chip_w,
                            30.0,
                        );
                        self.draw_custom_quality_chip(
                            r,
                            br,
                            &lbl,
                            sel,
                            accent,
                            UiAction::SetCustomSourceQuality(qk.clone()),
                        );
                    }
                }
                qy += q_grid_h;

                // Row 3: Custom Raw Quality Request Input
                let tgt_lbl = match self.custom_source_ui.custom_quality_target_platform.as_deref() {
                    Some(p) => format!("自定义请求 ({})", crate::custom_sources::canonical_platform_key(p)),
                    None => "自定义请求".to_string(),
                };
                let apply_w = Self::settings_button_width(r, "应用");
                let tgt_w = 104.0f32;
                let req_in_w = (cw - 36.0 - tgt_w - apply_w - gap * 2.0).max(120.0);
                r.draw_text(
                    &tgt_lbl,
                    RectF::new(cx + 18.0, qy + 6.0, tgt_w, 30.0),
                    12.2,
                    500,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                let req_r = RectF::new(cx + 18.0 + tgt_w + gap, qy + 6.0, req_in_w, 30.0);
                self.custom_source_ui.custom_quality_box_rect = req_r;
                self.draw_settings_field_box(r, req_r, self.custom_source_ui.custom_quality_focused);
                if self.custom_source_ui.custom_quality_focused {
                    self.draw_focused_text_field(
                        r,
                        TextFieldId::CustomSourceCustomQuality,
                        req_r.inset(10.0, 0.0),
                        FieldTextStyle {
                            size: 12.0,
                            weight: 400,
                            color: Theme::text_primary(),
                            accent,
                            mono: true,
                        },
                    );
                } else {
                    let empty = self.custom_source_ui.custom_quality_input.is_empty();
                    r.draw_text(
                        if empty {
                            "输入音质代码，如 master / jymaster / atmos_plus"
                        } else {
                            &self.custom_source_ui.custom_quality_input
                        },
                        req_r.inset(10.0, 0.0),
                        11.8,
                        400,
                        if empty { Theme::text_muted() } else { Theme::text_primary() },
                        TextAlign::Left,
                        true,
                        false,
                    );
                }
                self.hit_regions.push(HitRegion {
                    rect: req_r,
                    action: UiAction::FocusCustomSourceQualityInput,
                });
                self.draw_ipad_pill_btn(
                    r,
                    RectF::new(req_r.right() + gap, qy + 7.0, apply_w, 28.0),
                    "应用",
                    Some(accent),
                    false,
                    Some(UiAction::ApplyCustomSourceQualityInput),
                );
                qy += custom_req_h;

                // Row 4: Expandable Per-Platform Quality Overrides
                if show_per_plat_toggle {
                    Self::draw_ipad_divider(r, cx, cw, qy);
                    let ov_cnt = self
                        .settings
                        .custom_source_platform_qualities
                        .values()
                        .filter(|v| !v.trim().is_empty())
                        .count();
                    let summary = if ov_cnt == 0 {
                        "全部跟随统一".to_string()
                    } else {
                        format!("已单独配置 {ov_cnt} 个平台")
                    };
                    let chevron = if per_plat_expanded { "▾" } else { "▸" };
                    let hdr_r = RectF::new(cx, qy, cw, 38.0);
                    r.draw_text(
                        &format!("{chevron}  按平台独立音质"),
                        RectF::new(cx + 18.0, qy, 200.0, 38.0),
                        12.4,
                        500,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    r.draw_text(
                        &summary,
                        RectF::new(cx + 220.0, qy, (cw - 238.0).max(80.0), 38.0),
                        11.6,
                        400,
                        Theme::text_secondary(),
                        TextAlign::Right,
                        true,
                        false,
                    );
                    self.hit_regions.push(HitRegion {
                        rect: hdr_r,
                        action: UiAction::ToggleCustomSourcePerPlatformExpanded,
                    });
                    qy += 38.0;
                    if per_plat_expanded {
                        for p in &catalog_platforms {
                            let p_lbl = crate::custom_sources::custom_quality_platform_label(p);
                            let is_tgt = self
                                .custom_source_ui
                                .custom_quality_target_platform
                                .as_deref()
                                == Some(p.as_str());
                            let cur_ov = self
                                .settings
                                .custom_source_platform_qualities
                                .get(p)
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let pick_w = Self::settings_button_width(r, if is_tgt { "正在编辑" } else { "自定义" });
                            r.draw_text(
                                &p_lbl,
                                RectF::new(cx + 24.0, qy + 2.0, 180.0, 20.0),
                                11.8,
                                600,
                                Theme::text_primary(),
                                TextAlign::Left,
                                true,
                                false,
                            );
                            self.draw_ipad_pill_btn(
                                r,
                                RectF::new(cx + cw - 18.0 - pick_w, qy, pick_w, 22.0),
                                if is_tgt { "正在编辑" } else { "自定义" },
                                if is_tgt { Some(accent) } else { None },
                                false,
                                Some(UiAction::SelectCustomSourceQualityTargetPlatform(
                                    if is_tgt { None } else { Some(p.clone()) },
                                )),
                            );
                            qy += 24.0;
                            let mut p_quals = active_meta_opt
                                .as_ref()
                                .map(|(_, m)| m.qualities_for_platform(p))
                                .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
                            if let Some(ref ov) = cur_ov {
                                if !p_quals.iter().any(|x| x.eq_ignore_ascii_case(ov)) {
                                    p_quals.push(ov.clone());
                                }
                            }
                            let mut items: Vec<(String, bool, UiAction)> = Vec::with_capacity(p_quals.len() + 1);
                            items.push((
                                "跟随统一".to_string(),
                                cur_ov.is_none(),
                                UiAction::SetCustomSourcePlatformQuality(p.clone(), None),
                            ));
                            for qk in p_quals {
                                let lbl = active_meta_opt
                                    .as_ref()
                                    .map(|(_, m)| m.quality_display_label(&qk))
                                    .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&qk));
                                let sel = cur_ov.as_deref().is_some_and(|ov| ov.eq_ignore_ascii_case(&qk));
                                items.push((
                                    lbl,
                                    sel,
                                    UiAction::SetCustomSourcePlatformQuality(p.clone(), Some(qk)),
                                ));
                            }
                            for (ri, chunk) in items.chunks(4).enumerate() {
                                let cols = chunk.len().max(1);
                                let cw_chip = (row_w - 6.0 - chip_gap * ((cols - 1) as f32)) / (cols as f32);
                                for (ci, (lbl, sel, act)) in chunk.iter().enumerate() {
                                    let br = RectF::new(
                                        cx + 24.0 + (ci as f32) * (cw_chip + chip_gap),
                                        qy + (ri as f32) * 34.0,
                                        cw_chip,
                                        28.0,
                                    );
                                    self.draw_custom_quality_chip(r, br, lbl, *sel, accent, act.clone());
                                }
                            }
                            let rows = ((items.len() + 3) / 4).max(1);
                            qy += (rows as f32) * 34.0 + 8.0;
                        }
                        qy += 6.0;
                    }
                }

                if has_status {
                    Self::draw_ipad_divider(r, cx, cw, qy + 2.0);
                    let (msg_text, msg_col) = if self.custom_source_ui.importing {
                        ("正在导入…", accent)
                    } else if let Some((ref txt, is_err)) = self.custom_source_ui.status_msg {
                        (
                            txt.as_str(),
                            if is_err {
                                if is_light {
                                    Color::rgb(205, 32, 44)
                                } else {
                                    Color::rgb(255, 105, 97)
                                }
                            } else {
                                Theme::signal_green()
                            },
                        )
                    } else {
                        ("", Theme::text_secondary())
                    };
                    r.draw_text(
                        msg_text,
                        RectF::new(cx + 18.0, qy + 5.0, cw - 36.0, 22.0),
                        11.8,
                        500,
                        msg_col,
                        TextAlign::Left,
                        true,
                        false,
                    );
                }

                Self::draw_ipad_section_footer(
                    r,
                    cx,
                    cy + card_h,
                    cw,
                    footer,
                    foot_h,
                );
            }
            y += sec_h;
        }

        // --------------------------------------------------------------------
        // 2. Imported Sources List Card
        // --------------------------------------------------------------------
        {
            let sources_len = self.custom_source_ui.registry.sources.len();
            let row_h = 66.0f32;
            let card_h = if sources_len == 0 {
                68.0f32
            } else {
                (sources_len as f32) * row_h
            };
            let sec_h = 25.0 + card_h + 12.0;
            if settings_widgets::near_view(y, sec_h, view_h) {
                let active_id = self
                    .custom_source_ui
                    .registry
                    .active_source()
                    .map(|s| s.id.clone());
                let sources = std::mem::take(&mut self.custom_source_ui.registry.sources);
                let hdr_title = format!("音源（{}）", sources.len());
                let cy = Self::draw_ipad_section_header(r, cx, y, cw, &hdr_title);
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, sources.len() <= 1);

                if sources.is_empty() {
                    r.draw_text(
                        "暂无音源",
                        RectF::new(cx + 20.0, cy, cw - 40.0, card_h),
                        13.0,
                        400,
                        Theme::text_secondary(),
                        TextAlign::Center,
                        true,
                        false,
                    );
                } else {
                    for (idx, src) in sources.iter().enumerate() {
                        let ry = cy + (idx as f32) * row_h;
                        if !settings_widgets::near_view(ry, row_h, view_h) {
                            continue;
                        }
                        if idx > 0 {
                            Self::draw_ipad_divider(r, cx, cw, ry);
                        }

                        let is_active = active_id.as_deref() == Some(src.id.as_str());
                        let dot_cx = cx + 24.0;
                        let dot_cy = ry + row_h * 0.5;
                        if is_active {
                            r.fill_circle(dot_cx, dot_cy, 5.0, Theme::signal_green());
                        } else if src.enabled {
                            r.stroke_circle(dot_cx, dot_cy, 4.5, Theme::text_muted(), 1.2);
                        } else {
                            r.fill_circle(dot_cx, dot_cy, 4.0, Theme::ink(0.18));
                        }

                        // Format badge (LX / MusicFree / JS)
                        let badge_lbl = src.meta.format.badge_label();
                        let badge_w = if badge_lbl.len() > 4 { 66.0 } else { 34.0 };
                        let badge_r = RectF::new(cx + 38.0, ry + 13.0, badge_w, 20.0);
                        let (b_bg, b_fg) = format_badge_palette(src.meta.format, is_light);
                        r.fill_rounded_rect(badge_r, 6.0, b_bg);
                        r.stroke_rounded_rect(badge_r, 6.0, b_fg.with_alpha(0.32), 0.75);
                        r.draw_text(
                            &i18n::ui_label(badge_lbl),
                            badge_r,
                            10.4,
                            700,
                            b_fg,
                            TextAlign::Center,
                            true,
                            false,
                        );

                        // Right action buttons
                        let has_url = src.source_url.is_some();
                        let del_w = Self::settings_button_width(r, "删除");
                        let upd_w = if has_url {
                            Self::settings_button_width(r, "更新")
                        } else {
                            0.0
                        };
                        let en_w = Self::settings_button_width(
                            r,
                            if src.enabled { "已启用" } else { "已停用" },
                        );
                        let act_w = Self::settings_button_width(
                            r,
                            if is_active { "使用中" } else { "使用" },
                        );
                        let cat_w = Self::settings_button_width(r, "刷新目录");
                        let btn_gap = 6.0f32;
                        let mut rx = cx + cw - 16.0 - del_w;
                        let btn_y = ry + (row_h - 28.0) * 0.5;

                        self.draw_ipad_pill_btn(
                            r,
                            RectF::new(rx, btn_y, del_w, 28.0),
                            "删除",
                            None,
                            true,
                            Some(UiAction::AskBefore(Box::new(
                                UiAction::CustomSourceDelete(src.id.clone()),
                            ))),
                        );

                        rx -= btn_gap + cat_w;
                        let is_cat_ref = self
                            .custom_source_ui
                            .catalog_refreshing_id
                            .as_deref()
                            == Some(src.id.as_str());
                        self.draw_ipad_pill_btn(
                            r,
                            RectF::new(rx, btn_y, cat_w, 28.0),
                            if is_cat_ref { "..." } else { "刷新目录" },
                            None,
                            false,
                            (!is_cat_ref)
                                .then(|| UiAction::CustomSourceRefreshCatalog(src.id.clone())),
                        );

                        if has_url {
                            rx -= btn_gap + upd_w;
                            let is_ref = self
                                .custom_source_ui
                                .refreshing_id
                                .as_deref()
                                == Some(src.id.as_str());
                            self.draw_ipad_pill_btn(
                                r,
                                RectF::new(rx, btn_y, upd_w, 28.0),
                                if is_ref { "..." } else { "更新" },
                                None,
                                false,
                                (!is_ref)
                                    .then(|| UiAction::CustomSourceRefreshOnline(src.id.clone())),
                            );
                        }

                        rx -= btn_gap + en_w;
                        self.draw_ipad_pill_btn(
                            r,
                            RectF::new(rx, btn_y, en_w, 28.0),
                            if src.enabled { "已启用" } else { "已停用" },
                            if src.enabled {
                                Some(Theme::signal_green())
                            } else {
                                None
                            },
                            false,
                            Some(UiAction::CustomSourceToggleEnabled(
                                src.id.clone(),
                                !src.enabled,
                            )),
                        );

                        rx -= btn_gap + act_w;
                        self.draw_ipad_pill_btn(
                            r,
                            RectF::new(rx, btn_y, act_w, 28.0),
                            if is_active { "使用中" } else { "使用" },
                            if is_active { Some(accent) } else { None },
                            false,
                            (!is_active)
                                .then(|| UiAction::CustomSourceSetActive(src.id.clone())),
                        );

                        let text_left = badge_r.right() + 10.0;
                        let text_w = (rx - 12.0 - text_left).max(40.0);

                        // Line 1: Name + version + author
                        let mut title_line = src.meta.name.clone();
                        if !src.meta.version.is_empty() {
                            title_line.push_str(&format!("  v{}", src.meta.version));
                        }
                        if !src.meta.author.is_empty() {
                            title_line.push_str(&format!(" · {}", src.meta.author));
                        }
                        r.draw_text(
                            &title_line,
                            RectF::new(text_left, ry + 12.0, text_w, 22.0),
                            13.8,
                            600,
                            if src.enabled {
                                Theme::text_primary()
                            } else {
                                Theme::text_muted()
                            },
                            TextAlign::Left,
                            true,
                            false,
                        );

                        // Line 2: Origin + platforms + supported qualities
                        let origin = if src.source_url.is_some() {
                            "链接"
                        } else {
                            "文件"
                        };
                        let plats = if src.meta.supported_platforms.is_empty() {
                            String::new()
                        } else {
                            format!(" · 平台：{}", src.meta.supported_platforms.join("/"))
                        };
                        let quals = if src.meta.supported_qualities.is_empty() {
                            String::new()
                        } else {
                            format!(" · 音质：{}", src.meta.supported_qualities.join(" / "))
                        };
                        let sub_line = format!("{}{plats}{quals}", i18n::ui_label(origin));
                        r.draw_text(
                            &sub_line,
                            RectF::new(cx + 38.0, ry + 36.0, (rx - 12.0 - (cx + 38.0)).max(40.0), 20.0),
                            11.5,
                            400,
                            Theme::text_secondary(),
                            TextAlign::Left,
                            true,
                            false,
                        );
                    }
                }
                self.custom_source_ui.registry.sources = sources;
            }
            y += sec_h;
        }

        y
    }

    /// Reusable chip button used by dynamic Custom Source playback and download quality grids.
    pub(in crate::app_ui) fn draw_custom_quality_chip(
        &mut self,
        r: &mut D2DRenderer,
        rect: RectF,
        label: &str,
        selected: bool,
        accent: Color,
        action: UiAction,
    ) {
        let is_light = Theme::is_light();
        let bg = if selected {
            if is_light {
                accent.with_alpha(0.16)
            } else {
                accent.with_alpha(0.28)
            }
        } else {
            Theme::ink(if is_light { 0.045 } else { 0.065 })
        };
        let fg = if selected {
            if is_light {
                Color::rgb(109, 40, 217)
            } else {
                Color::rgb(233, 213, 255)
            }
        } else {
            Theme::text_primary()
        };
        let border = if selected {
            accent.with_alpha(0.55)
        } else {
            Theme::ink(0.10)
        };
        r.fill_rounded_rect(rect, 8.0, bg);
        r.stroke_rounded_rect(rect, 8.0, border, if selected { 1.1 } else { 0.75 });
        let display = crate::i18n::translate_ui_text(label);
        r.draw_text(
            &display,
            rect.inset(6.0, 0.0),
            11.4,
            if selected { 600 } else { 500 },
            fg,
            TextAlign::Center,
            true,
            false,
        );
        self.hit_regions.push(HitRegion { rect, action });
    }

    /// Computes height needed for the dynamic Custom Source download quality body (chips + custom
    /// raw request box + optional expandable per-platform override section).
    pub(in crate::app_ui) fn custom_source_download_quality_height(&self) -> f32 {
        let active_meta = self.custom_source_ui.registry.active_source().map(|s| &s.meta);
        let mut quals = active_meta
            .map(|m| m.aggregate_catalog_qualities())
            .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
        let cur = self.settings.download_custom_source_quality.trim();
        if !cur.is_empty() && !quals.iter().any(|x| x.eq_ignore_ascii_case(cur)) {
            quals.push(cur.to_string());
        }
        let rows = ((quals.len() + 3) / 4).max(1);
        let grid_h = 10.0 + (rows as f32) * 36.0 + 4.0;
        let custom_h = 42.0;
        let plats = active_meta.map(|m| m.catalog_platforms()).unwrap_or_default();
        let per_plat_h = if plats.is_empty() {
            0.0
        } else if !self.custom_source_ui.dl_per_platform_expanded {
            36.0
        } else {
            let body: f32 = plats
                .iter()
                .map(|p| {
                    let p_qs = active_meta
                        .map(|m| m.qualities_for_platform(p))
                        .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
                    let mut cnt = p_qs.len() + 1;
                    if let Some(ov) = self.settings.download_custom_source_platform_qualities.get(p)
                    {
                        if !ov.trim().is_empty()
                            && !p_qs.iter().any(|x| x.eq_ignore_ascii_case(ov.trim()))
                        {
                            cnt += 1;
                        }
                    }
                    let pr = ((cnt + 3) / 4).max(1);
                    22.0 + (pr as f32) * 34.0 + 8.0
                })
                .sum();
            36.0 + body + 6.0
        };
        grid_h + custom_h + per_plat_h + 6.0
    }

    /// Draws the dynamic Custom Source download quality picker directly inside an existing card
    /// (without adding a nested `draw_ipad_row` so Settings row budget stays unchanged).
    pub(in crate::app_ui) fn draw_custom_source_download_quality_body(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
    ) {
        let accent = PlaybackBackend::CustomSource.accent_color();
        let active_meta_opt = self
            .custom_source_ui
            .registry
            .active_source()
            .map(|s| s.meta.clone());
        let mut quals = active_meta_opt
            .as_ref()
            .map(|m| m.aggregate_catalog_qualities())
            .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
        let cur = self.settings.download_custom_source_quality.clone();
        if !cur.trim().is_empty()
            && !quals.iter().any(|x| x.eq_ignore_ascii_case(cur.trim()))
        {
            quals.push(cur.trim().to_string());
        }
        let chip_gap = 6.0f32;
        let row_w = (cw - 36.0).max(200.0);
        y += 10.0;
        for (ri, chunk) in quals.chunks(4).enumerate() {
            let cols = chunk.len().max(1);
            let chip_w = (row_w - chip_gap * ((cols - 1) as f32)) / (cols as f32);
            for (ci, qk) in chunk.iter().enumerate() {
                let lbl = active_meta_opt
                    .as_ref()
                    .map(|m| m.quality_display_label(qk))
                    .unwrap_or_else(|| crate::custom_sources::custom_quality_label(qk));
                let sel = cur.eq_ignore_ascii_case(qk);
                let br = RectF::new(
                    cx + 18.0 + (ci as f32) * (chip_w + chip_gap),
                    y + (ri as f32) * 36.0,
                    chip_w,
                    30.0,
                );
                self.draw_custom_quality_chip(
                    r,
                    br,
                    &lbl,
                    sel,
                    accent,
                    UiAction::SetDownloadCustomSourceQuality(qk.clone()),
                );
            }
        }
        let rows = ((quals.len() + 3) / 4).max(1);
        y += (rows as f32) * 36.0 + 4.0;

        // Custom raw quality request input row
        let gap = 8.0f32;
        let tgt_lbl = match self
            .custom_source_ui
            .dl_custom_quality_target_platform
            .as_deref()
        {
            Some(p) => format!("自定义请求 ({})", crate::custom_sources::canonical_platform_key(p)),
            None => "自定义请求".to_string(),
        };
        let apply_w = Self::settings_button_width(r, "应用");
        let tgt_w = 104.0f32;
        let req_in_w = (cw - 36.0 - tgt_w - apply_w - gap * 2.0).max(120.0);
        r.draw_text(
            &tgt_lbl,
            RectF::new(cx + 18.0, y + 5.0, tgt_w, 30.0),
            12.0,
            500,
            Theme::text_secondary(),
            TextAlign::Left,
            true,
            false,
        );
        let req_r = RectF::new(cx + 18.0 + tgt_w + gap, y + 5.0, req_in_w, 30.0);
        self.custom_source_ui.dl_custom_quality_box_rect = req_r;
        self.draw_settings_field_box(r, req_r, self.custom_source_ui.dl_custom_quality_focused);
        if self.custom_source_ui.dl_custom_quality_focused {
            self.draw_focused_text_field(
                r,
                TextFieldId::CustomSourceDownloadCustomQuality,
                req_r.inset(10.0, 0.0),
                FieldTextStyle {
                    size: 12.0,
                    weight: 400,
                    color: Theme::text_primary(),
                    accent,
                    mono: true,
                },
            );
        } else {
            let empty = self.custom_source_ui.dl_custom_quality_input.is_empty();
            r.draw_text(
                if empty {
                    "输入音质代码，如 master / jymaster / atmos_plus"
                } else {
                    &self.custom_source_ui.dl_custom_quality_input
                },
                req_r.inset(10.0, 0.0),
                11.6,
                400,
                if empty {
                    Theme::text_muted()
                } else {
                    Theme::text_primary()
                },
                TextAlign::Left,
                true,
                false,
            );
        }
        self.hit_regions.push(HitRegion {
            rect: req_r,
            action: UiAction::FocusDownloadCustomSourceQualityInput,
        });
        self.draw_ipad_pill_btn(
            r,
            RectF::new(req_r.right() + gap, y + 6.0, apply_w, 28.0),
            "应用",
            Some(accent),
            false,
            Some(UiAction::ApplyDownloadCustomSourceQualityInput),
        );
        y += 42.0;

        let catalog_platforms = active_meta_opt
            .as_ref()
            .map(|m| m.catalog_platforms())
            .unwrap_or_default();
        if !catalog_platforms.is_empty() {
            Self::draw_ipad_divider(r, cx, cw, y);
            let ov_cnt = self
                .settings
                .download_custom_source_platform_qualities
                .values()
                .filter(|v| !v.trim().is_empty())
                .count();
            let summary = if ov_cnt == 0 {
                "全部跟随统一".to_string()
            } else {
                format!("已单独配置 {ov_cnt} 个平台")
            };
            let chevron = if self.custom_source_ui.dl_per_platform_expanded {
                "▾"
            } else {
                "▸"
            };
            r.draw_text(
                &format!("{chevron}  按平台独立下载音质"),
                RectF::new(cx + 18.0, y, 210.0, 36.0),
                12.2,
                500,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                &summary,
                RectF::new(cx + 228.0, y, (cw - 246.0).max(80.0), 36.0),
                11.4,
                400,
                Theme::text_secondary(),
                TextAlign::Right,
                true,
                false,
            );
            self.hit_regions.push(HitRegion {
                rect: RectF::new(cx, y, cw, 36.0),
                action: UiAction::ToggleDownloadCustomSourcePerPlatformExpanded,
            });
            y += 36.0;
            if self.custom_source_ui.dl_per_platform_expanded {
                for p in &catalog_platforms {
                    let p_lbl = crate::custom_sources::custom_quality_platform_label(p);
                    let is_tgt = self
                        .custom_source_ui
                        .dl_custom_quality_target_platform
                        .as_deref()
                        == Some(p.as_str());
                    let cur_ov = self
                        .settings
                        .download_custom_source_platform_qualities
                        .get(p)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let pick_w =
                        Self::settings_button_width(r, if is_tgt { "正在编辑" } else { "自定义" });
                    r.draw_text(
                        &p_lbl,
                        RectF::new(cx + 24.0, y + 1.0, 180.0, 20.0),
                        11.6,
                        600,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );
                    self.draw_ipad_pill_btn(
                        r,
                        RectF::new(cx + cw - 18.0 - pick_w, y, pick_w, 20.0),
                        if is_tgt { "正在编辑" } else { "自定义" },
                        if is_tgt { Some(accent) } else { None },
                        false,
                        Some(UiAction::SelectDownloadCustomSourceQualityTargetPlatform(
                            if is_tgt { None } else { Some(p.clone()) },
                        )),
                    );
                    y += 22.0;
                    let mut p_quals = active_meta_opt
                        .as_ref()
                        .map(|m| m.qualities_for_platform(p))
                        .unwrap_or_else(crate::custom_sources::default_catalog_qualities);
                    if let Some(ref ov) = cur_ov {
                        if !p_quals.iter().any(|x| x.eq_ignore_ascii_case(ov)) {
                            p_quals.push(ov.clone());
                        }
                    }
                    let mut items: Vec<(String, bool, UiAction)> =
                        Vec::with_capacity(p_quals.len() + 1);
                    items.push((
                        "跟随统一".to_string(),
                        cur_ov.is_none(),
                        UiAction::SetDownloadCustomSourcePlatformQuality(p.clone(), None),
                    ));
                    for qk in p_quals {
                        let lbl = active_meta_opt
                            .as_ref()
                            .map(|m| m.quality_display_label(&qk))
                            .unwrap_or_else(|| crate::custom_sources::custom_quality_label(&qk));
                        let sel = cur_ov
                            .as_deref()
                            .is_some_and(|ov| ov.eq_ignore_ascii_case(&qk));
                        items.push((
                            lbl,
                            sel,
                            UiAction::SetDownloadCustomSourcePlatformQuality(p.clone(), Some(qk)),
                        ));
                    }
                    for (ri, chunk) in items.chunks(4).enumerate() {
                        let cols = chunk.len().max(1);
                        let cw_chip =
                            (row_w - 6.0 - chip_gap * ((cols - 1) as f32)) / (cols as f32);
                        for (ci, (lbl, sel, act)) in chunk.iter().enumerate() {
                            let br = RectF::new(
                                cx + 24.0 + (ci as f32) * (cw_chip + chip_gap),
                                y + (ri as f32) * 34.0,
                                cw_chip,
                                28.0,
                            );
                            self.draw_custom_quality_chip(r, br, lbl, *sel, accent, act.clone());
                        }
                    }
                    let pr = ((items.len() + 3) / 4).max(1);
                    y += (pr as f32) * 34.0 + 8.0;
                }
            }
        }
    }

    /// Download folder and running downloads, on the custom source home page and in the settings.
    pub(in crate::app_ui) fn draw_downloads_section(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        mut y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let is_light = Theme::is_light();
        let accent = PlaybackBackend::CustomSource.accent_color();
        self.sync_custom_download_tasks();
        {
            let task_len = self.custom_source_ui.download_tasks.len();
            let dir_row_h = SETTINGS_NOTE_ROW_H;
            let task_row_h = 60.0f32;
            let body_h = (task_len as f32) * task_row_h;
            let card_h = dir_row_h + body_h;
            let sec_h = 27.0 + card_h + 24.0;

            if settings_widgets::near_view(y, sec_h, view_h) {
                let tasks = std::mem::take(&mut self.custom_source_ui.download_tasks);
                let active_cnt = tasks.iter().filter(|t| t.status.is_active()).count();
                let done_cnt = tasks.len().saturating_sub(active_cnt);
                let hdr_title = if active_cnt > 0 {
                    format!("下载 · {active_cnt}")
                } else {
                    "下载".to_string()
                };
                let cy = Self::draw_ipad_section_header(r, cx, y, cw, &hdr_title);
                let card = RectF::new(cx, cy, cw, card_h);
                Self::draw_ipad_card_box(r, card, false);

                // Directory header row
                let dir_path = downloader::resolve_download_dir(&self.settings.download_dir);
                let dir_str = dir_path.to_string_lossy().to_string();
                let row = RectF::new(cx, cy, cw, dir_row_h);
                let pick = ("更改位置", Some(UiAction::PickDownloadDir));
                let open = ("打开文件夹", Some(UiAction::OpenTrackDownloadDir));
                if done_cnt > 0 {
                    let clear = ("清空已完成", Some(UiAction::ClearFinishedDownloads));
                    self.draw_settings_button_row(
                        r,
                        row,
                        RowKind::First,
                        "下载目录",
                        &dir_str,
                        [clear, pick, open],
                    );
                } else {
                    self.draw_settings_button_row(
                        r,
                        row,
                        RowKind::First,
                        "下载目录",
                        &dir_str,
                        [pick, open],
                    );
                }

                for (idx, task) in tasks.iter().enumerate() {
                    let ty = cy + dir_row_h + (idx as f32) * task_row_h;
                    if !settings_widgets::near_view(ty, task_row_h, view_h) {
                        continue;
                    }
                    Self::draw_ipad_divider(r, cx, cw, ty);

                    // Action pill on right
                    let act_w = Self::settings_button_width(
                        r,
                        match &task.status {
                            DownloadTaskStatus::Queued
                            | DownloadTaskStatus::Downloading { .. } => "取消",
                            DownloadTaskStatus::Completed { .. } => "在文件资源管理器中显示",
                            _ => "重试",
                        },
                    );
                    let act_r = RectF::new(cx + cw - 16.0 - act_w, ty + 16.0, act_w, 28.0);
                    match &task.status {
                        DownloadTaskStatus::Queued
                        | DownloadTaskStatus::Downloading { .. }
                        | DownloadTaskStatus::Tagging => {
                            self.draw_ipad_pill_btn(
                                r,
                                act_r,
                                "取消",
                                None,
                                true,
                                Some(UiAction::CancelDownloadTask(task.task_id)),
                            );
                        }
                        DownloadTaskStatus::Completed { path } => {
                            self.draw_ipad_pill_btn(
                                r,
                                act_r,
                                "在文件资源管理器中显示",
                                Some(Theme::signal_green()),
                                false,
                                Some(UiAction::RevealDownloadedFile(path.clone())),
                            );
                        }
                        DownloadTaskStatus::Failed { .. } | DownloadTaskStatus::Cancelled => {
                            self.draw_ipad_pill_btn(
                                r,
                                act_r,
                                "重试",
                                Some(accent),
                                false,
                                Some(UiAction::RetryDownloadTask(task.task_id)),
                            );
                        }
                    }

                    let info_w = (act_r.x - 14.0 - (cx + 18.0)).max(140.0);
                    let title_str = if task.track.artist_name.trim().is_empty() {
                        task.track.name.clone()
                    } else {
                        format!("{} — {}", task.track.name, task.track.artist_name)
                    };
                    r.draw_text(
                        &title_str,
                        RectF::new(cx + 18.0, ty + 8.0, info_w, 20.0),
                        13.2,
                        600,
                        Theme::text_primary(),
                        TextAlign::Left,
                        true,
                        false,
                    );

                    let (status_lbl, status_col) = match &task.status {
                        DownloadTaskStatus::Queued => {
                            ("等待下载".to_string(), Theme::text_secondary())
                        }
                        DownloadTaskStatus::Downloading {
                            received_bytes,
                            total_bytes: Some(total),
                        } if *total > 0 => {
                            let pct = ((*received_bytes as f64 / *total as f64) * 100.0)
                                .clamp(0.0, 100.0);
                            (
                                format!(
                                    "{} / {}（{:.0}%）· {}",
                                    format_bytes_human(*received_bytes),
                                    format_bytes_human(*total),
                                    pct,
                                    task.quality
                                ),
                                accent,
                            )
                        }
                        DownloadTaskStatus::Downloading { received_bytes, .. } => (
                            format!(
                                "已下载 {} · {}",
                                format_bytes_human(*received_bytes),
                                task.quality
                            ),
                            accent,
                        ),
                        DownloadTaskStatus::Tagging => (
                            "正在写入标签与封面…".to_string(),
                            accent,
                        ),
                        DownloadTaskStatus::Completed { .. } => {
                            let label = if let Some(ref note) = task.tag_note {
                                format!("已完成 · {} · {note}", task.file_name)
                            } else {
                                format!("已完成 · {}", task.file_name)
                            };
                            (label, Theme::signal_green())
                        }
                        DownloadTaskStatus::Failed { error } => (
                            format!("失败 · {error}"),
                            if is_light {
                                Color::rgb(205, 32, 44)
                            } else {
                                Color::rgb(255, 105, 97)
                            },
                        ),
                        DownloadTaskStatus::Cancelled => {
                            ("已取消".to_string(), Theme::text_muted())
                        }
                    };

                    r.draw_text(
                        &status_lbl,
                        RectF::new(cx + 18.0, ty + 29.0, info_w, 17.0),
                        11.3,
                        500,
                        status_col,
                        TextAlign::Left,
                        true,
                        false,
                    );

                    // Crisp linear progress bar for active & completed tasks
                    let bar_r = RectF::new(cx + 18.0, ty + 47.0, info_w, 5.0);
                    let frac = task.status.progress_fraction();
                    r.fill_rounded_rect(bar_r, 2.5, Theme::ink(0.10));
                    if frac > 0.005 {
                        let fill_col = match &task.status {
                            DownloadTaskStatus::Completed { .. } => Theme::signal_green(),
                            _ => accent,
                        };
                        r.fill_rounded_rect(
                            RectF::new(bar_r.x, bar_r.y, (bar_r.w * frac).max(6.0), bar_r.h),
                            2.5,
                            fill_col,
                        );
                    }
                }
                self.custom_source_ui.download_tasks = tasks;
            }
            y += sec_h;
        }

        y
    }

    /// Post-download audio tagging & `.lrc` sidecar toggles (shown in Settings > Library and Custom Source Home).
    pub(in crate::app_ui) fn draw_download_tag_options_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let embed_tags = self.settings.download_embed_tags;
        let embed_lyrics = self.settings.download_embed_lyrics;
        let export_lrc = self.settings.download_export_lrc;
        let h = SETTINGS_NOTE_ROW_H
            + if embed_tags {
                SETTINGS_DEPENDENT_ROW_H
            } else {
                0.0
            }
            + SETTINGS_NOTE_ROW_H;
        let total = 27.0 + h + 24.0;
        if settings_widgets::near_view(y, total, view_h) {
            let cy = Self::draw_settings_card(r, cx, y, cw, "音频标签", h);
            let mut ry = cy;
            let row1 = RectF::new(cx, ry, cw, SETTINGS_NOTE_ROW_H);
            self.draw_settings_toggle_row(
                r,
                row1,
                RowKind::First,
                SettingsToggleId::LibraryDownloadEmbedTags,
                "下载时自动内嵌标签与封面",
                "自动写入歌名、艺人、专辑与高清封面至音频文件",
                embed_tags,
                UiAction::ToggleDownloadEmbedTags,
            );
            ry += SETTINGS_NOTE_ROW_H;
            if embed_tags {
                let row2 = RectF::new(cx, ry, cw, SETTINGS_DEPENDENT_ROW_H);
                self.draw_settings_toggle_row(
                    r,
                    row2,
                    RowKind::Dependent,
                    SettingsToggleId::LibraryDownloadEmbedLyrics,
                    "同时内嵌同步歌词",
                    "",
                    embed_lyrics,
                    UiAction::ToggleDownloadEmbedLyrics,
                );
                ry += SETTINGS_DEPENDENT_ROW_H;
            }
            let row3 = RectF::new(cx, ry, cw, SETTINGS_NOTE_ROW_H);
            self.draw_settings_toggle_row(
                r,
                row3,
                RowKind::Next,
                SettingsToggleId::LibraryDownloadExportLrc,
                "同步保存 .lrc 歌词文件",
                "在音频同目录导出同名 .lrc 歌词文件",
                export_lrc,
                UiAction::ToggleDownloadExportLrc,
            );
        }
        y + total
    }
}

#[cfg(test)]
pub(in crate::app_ui) mod tests {
    use super::*;
    use crate::custom_sources::{CustomSourceMeta, CustomSourceRecord};

    pub(in crate::app_ui) fn demo_registry() -> CustomSourceRegistry {
        CustomSourceRegistry {
        active_source_id: Some("src_lx_demo".to_string()),
        sources: vec![
            CustomSourceRecord {
                id: "src_lx_demo".to_string(),
                meta: CustomSourceMeta {
                    name: "洛雪无损聚合源".to_string(),
                    description: "多平台无损解析".to_string(),
                    version: "2.4.1".to_string(),
                    author: "CommunityLX".to_string(),
                    homepage: "https://example.com/lx".to_string(),
                    format: CustomSourceFormat::LxMusic,
                    supported_platforms: vec![
                        "wy".to_string(),
                        "tx".to_string(),
                        "kw".to_string(),
                    ],
                    supported_qualities: vec![
                        "128k".to_string(),
                        "320k".to_string(),
                        "flac".to_string(),
                        "flac24bit".to_string(),
                    ],
                    has_search: false,
                    has_media_source: true,
                    has_lyric: false,
                    ..Default::default()
                },
                enabled: true,
                source_url: Some("https://cdn.example.com/lx-hi-res-source-v2.js".to_string()),
                local_origin_name: None,
                script_file: "src_lx_demo.js".to_string(),
                imported_at_unix: 1_700_000_000,
                updated_at_unix: 1_700_000_100,
            },
            CustomSourceRecord {
                id: "src_mf_demo".to_string(),
                meta: CustomSourceMeta {
                    name: "MusicFree 全网搜索插件".to_string(),
                    description: "支持搜索、播放与歌词".to_string(),
                    version: "1.8.0".to_string(),
                    author: "MFAuthor".to_string(),
                    homepage: String::new(),
                    format: CustomSourceFormat::MusicFree,
                    supported_platforms: vec!["musicfree".to_string()],
                    supported_qualities: vec![
                        "128k".to_string(),
                        "320k".to_string(),
                        "flac".to_string(),
                    ],
                    has_search: true,
                    has_media_source: true,
                    has_lyric: true,
                    ..Default::default()
                },
                enabled: true,
                source_url: None,
                local_origin_name: Some("musicfree_plugin.js".to_string()),
                script_file: "src_mf_demo.js".to_string(),
                imported_at_unix: 1_700_000_200,
                updated_at_unix: 1_700_000_200,
            },
        ],
    }
    }

    pub(in crate::app_ui) fn demo_tasks() -> Vec<DownloadTaskSnapshot> {
        vec![
        DownloadTaskSnapshot {
            task_id: 101,
            track: AgentTrackInput {
                id: "cs:src_lx_demo:wy:186016".to_string(),
                name: "晴天".to_string(),
                artist_name: "周杰伦".to_string(),
                album_name: "叶惠美".to_string(),
                duration_sec: 269.0,
                ..Default::default()
            },
            quality: "flac".to_string(),
            target_dir: r"C:\Users\Demo\Music\AM-Light Downloads".to_string(),
            file_name: "周杰伦 - 晴天.flac".to_string(),
            status: DownloadTaskStatus::Completed {
                path: r"C:\Users\Demo\Music\AM-Light Downloads\周杰伦 - 晴天.flac".to_string(),
            },
            tag_note: Some("已内嵌标签·封面·歌词".to_string()),
            created_at_unix: 1_700_000_300,
        },
        DownloadTaskSnapshot {
            task_id: 102,
            track: AgentTrackInput {
                id: "cs:src_mf_demo:musicfree:mf_202".to_string(),
                name: "夜曲 (Hi-Res Master)".to_string(),
                artist_name: "周杰伦".to_string(),
                album_name: "十一月的萧邦".to_string(),
                duration_sec: 226.0,
                ..Default::default()
            },
            quality: "flac24bit".to_string(),
            target_dir: r"C:\Users\Demo\Music\AM-Light Downloads".to_string(),
            file_name: "周杰伦 - 夜曲 (Hi-Res Master).flac".to_string(),
            status: DownloadTaskStatus::Downloading {
                received_bytes: 28_400_000,
                total_bytes: Some(42_600_000),
            },
            tag_note: None,
            created_at_unix: 1_700_000_310,
        },
    ]
    }

    #[test]
    fn custom_sources_panel_renders_dark_and_light_offscreen_d2d_proofs_with_zero_errors() {
        let _sandbox = crate::paths::ScopedTestDataDir::temp_unique("cs_ui_proof");
        let mut ui = AppUi::new(0);
        ui.settings.playback_backend = PlaybackBackend::CustomSource;
        ui.settings.custom_source_quality = "flac".to_string();
        ui.settings.download_dir = r"C:\Users\Demo\Music\AM-Light Downloads".to_string();
        ui.route = PageRoute::Home;
        ui.custom_source_ui.url_input =
            "https://cdn.example.com/lx-hi-res-source-v2.js".to_string();
        ui.custom_source_ui.status_msg = Some((
            "已导入 2 个音源，当前活跃：洛雪无损聚合源 (LX)".to_string(),
            false,
        ));
        ui.custom_source_ui.registry = demo_registry();
        downloader::set_tasks_for_preview(demo_tasks());
        ui.sync_custom_download_tasks();

        let (hwnd, com_init) = unsafe {
            use windows::core::w;
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, WS_EX_TOOLWINDOW, WS_POPUP,
            };
            let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("AMLightCustomSourceProof"),
                WS_POPUP,
                -32000,
                -32000,
                1280,
                820,
                None,
                None,
                None,
                None,
            )
            .expect("CreateWindowExW");
            (hwnd, com_init)
        };
        let mut renderer = D2DRenderer::new(hwnd, 1280, 820, 1.0).expect("D2DRenderer::new");
        renderer.resize(1280, 820, 1.0);
        ui.settings.reduce_motion = true;
        ui.settings.sidebar_collapsed = false;
        ui.sidebar_open_spring.snap(1.0);
        ui.smtc.active = true;
        ui.smtc.status = "Playing".to_string();
        ui.smtc.title = "晴天".to_string();
        ui.smtc.artist = "周杰伦".to_string();
        ui.smtc.album = "叶惠美".to_string();
        ui.smtc.audio_quality = Some("洛雪无损聚合源 · flac".to_string());
        ui.smtc.duration_sec = 269.0;
        ui.smtc.position_sec = 94.0;
        let proof_dir = std::env::var("AM_LIGHT_CUSTOM_SOURCE_PROOF_DIR").ok();

        // Dark mode render
        ui.settings.theme_mode = AppThemeMode::Dark;
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        assert!(
            ui.hit_regions
                .iter()
                .any(|h| matches!(h.action, UiAction::CustomSourceImportUrl)),
            "Online import button hit region must be registered"
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|h| matches!(h.action, UiAction::CustomSourceImportLocalFile)),
            "Local .js import button hit region must be registered"
        );
        assert!(
            ui.hit_regions
                .iter()
                .any(|h| matches!(h.action, UiAction::CancelDownloadTask(102))),
            "Active download task cancel button must be registered"
        );
        if let Some(ref dir) = proof_dir {
            let dir_path = std::path::PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir_path);
            let out = dir_path.join("01_custom_sources_panel_dark_1280x820.png");
            renderer
                .save_backbuffer_to_png(&out)
                .expect("save dark proof PNG");
        }

        // Light mode render
        ui.settings.theme_mode = AppThemeMode::Light;
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        assert_eq!(renderer.total_d2d_end_draw_errors(), 0);
        if let Some(ref dir) = proof_dir {
            let dir_path = std::path::PathBuf::from(dir);
            let out = dir_path.join("02_custom_sources_panel_light_1280x820.png");
            renderer
                .save_backbuffer_to_png(&out)
                .expect("save light proof PNG");
        }

        // Verify track context menu exposes `下载歌曲` (`UiAction::DownloadTrack`) for CustomSource track
        let demo_track = AgentTrackInput {
            id: "cs:src_lx_demo:wy:186016".to_string(),
            name: "晴天".to_string(),
            artist_name: "周杰伦".to_string(),
            ..Default::default()
        };
        ui.execute_action(UiAction::OpenTrackContextMenu {
            track: demo_track,
            anchor: RectF::new(600.0, 300.0, 28.0, 28.0),
        });
        ui.step_and_render_ex(&mut renderer, 0.016, false);
        assert!(
            ui.hit_regions
                .iter()
                .any(|h| matches!(h.action, UiAction::DownloadTrack(_))),
            "Track context menu must expose UiAction::DownloadTrack"
        );

        // Clean up global preview tasks & offscreen HWND so other tests stay spotless
        downloader::set_tasks_for_preview(Vec::new());
        drop(renderer);
        unsafe {
            use windows::Win32::System::Com::CoUninitialize;
            use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
            let _ = DestroyWindow(hwnd);
            if com_init {
                CoUninitialize();
            }
        }
    }
}

