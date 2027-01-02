use super::*;
use settings_nav::{SettingsDetailPage as Detail, SettingsSectionId as Section};
use UiAction::*;

pub(super) struct Setting {
    pub section: Section,
    pub page: Option<Detail>,
    pub label: &'static str,
    keywords: &'static str,
    needs: &'static [Need],
    matches: fn(&UiAction) -> bool,
}

/// What has to hold for a row to be drawn.
enum Need {
    /// Another setting or source, named by the text shown in the search results.
    Only(&'static str, fn(&AppUi) -> bool),
    /// The switch with this label.
    On(&'static str, fn(&AppUi) -> bool),
}
use Need::*;

const AM: &[Need] = &[Only("仅适用于 Apple Music", |ui| ui.settings.playback_backend.is_apple_music())];
const AM_NATIVE: &[Need] = &[AM_NATIVE_ONLY];
const AM_NATIVE_ONLY: Need = Only("仅适用于 Apple Music 原生", |ui| {
    ui.settings.playback_backend == PlaybackBackend::AppleMusicNative
});
const AM_WEB: &[Need] = &[Only("仅适用于 Apple Music 网页/内置", |ui| {
    ui.settings.playback_backend == PlaybackBackend::AppleMusicWeb
})];
const NETEASE: &[Need] = &[Only("仅适用于网易云音乐", |ui| {
    ui.settings.playback_backend == PlaybackBackend::NetEase
})];
const BILI: &[Need] = &[Only("仅适用于 B 站", |ui| {
    ui.settings.playback_backend == PlaybackBackend::Bilibili
})];
fn has_own_account(ui: &AppUi) -> bool {
    matches!(
        ui.settings.playback_backend,
        PlaybackBackend::NetEase
            | PlaybackBackend::QQMusic
            | PlaybackBackend::KuGou
            | PlaybackBackend::Bilibili
            | PlaybackBackend::Spotify
    )
}
const ACCOUNT: &[Need] = &[Only("不适用于当前音源", |ui| {
    ui.settings.playback_backend.is_apple_music() || has_own_account(ui)
})];
const QUALITY: &[Need] = &[Only("不适用于当前音源", has_own_account)];
const EXCLUSIVE: &[Need] = &[
    AM_NATIVE_ONLY,
    On("WASAPI 独占输出 (绕过 SRC)", |ui| ui.settings.am_exclusive_enabled),
];
const DOLBY_ON: &[Need] = &[On("杜比双耳渲染", |ui| ui.settings.web_am_dolby_binaural)];
const BITPERFECT: &[Need] = &[Only("不适用于当前音源", |ui| {
    ui.settings.playback_backend.uses_native_stream_player()
})];
const GLASS: &[Need] = &[Only("仅适用于液态玻璃", |ui| {
    ui.surface_style() == UiSurfaceStyle::LiquidGlass
})];
const FROSTED: &[Need] = &[Only("仅适用于毛玻璃", |ui| {
    ui.surface_style() == UiSurfaceStyle::FrostedGlass
})];
const NOT_SOLID: &[Need] = &[Only("不适用于 Solid", |ui| {
    ui.surface_style() != UiSurfaceStyle::Solid
})];
const BG_COLOR: &[Need] = &[BG_COLOR_ONLY];
const BG_COLOR_ONLY: Need = Only("仅适用于纯色 / 渐变背景", |ui| {
    ui.settings.custom_bg_mode == CustomBgMode::SolidColor
});
const GRADIENT: &[Need] = &[
    BG_COLOR_ONLY,
    On("渐变", |ui| ui.settings.custom_bg_gradient_enabled),
];
const BG_FILE: &[Need] = &[Only("仅适用于图片 / 矢量背景", |ui| {
    ui.settings.custom_bg_mode == CustomBgMode::CustomMedia
})];
const BG_ANY: &[Need] = &[Only("不适用于默认背景", |ui| {
    ui.settings.custom_bg_mode != CustomBgMode::Default
})];
const BLOSSOM_MOTION: &[Need] = &[On("新版歌词", |ui| ui.settings.lyrics_blossom_motion)];
const LEGACY_LYRICS: &[Need] = &[Only("需关闭“新版歌词”后可用", |ui| !ui.settings.lyrics_blossom_motion)];
const BLOSSOM_BACKDROP: &[Need] = &[Only("仅在封面流光背景时可用", |ui| {
    ui.settings.lyrics_backdrop_style == d2d_renderer::LyricsBackdropStyle::Blossom
})];
const NON_LIGHTWEIGHT_BACKDROP: &[Need] = &[Only("轻量背景不支持音频律动", |ui| {
    ui.settings.lyrics_backdrop_style != d2d_renderer::LyricsBackdropStyle::Lightweight
})];
const BLOSSOM_AUDIO: &[Need] = &[
    Only("仅在封面流光背景时可用", |ui| {
        ui.settings.lyrics_backdrop_style == d2d_renderer::LyricsBackdropStyle::Blossom
    }),
    On("音频律动", |ui| ui.settings.lyrics_backdrop.audio_reactivity),
];
const BLOSSOM_MANUAL_SCRIM: &[Need] = &[
    Only("仅在封面流光背景时可用", |ui| {
        ui.settings.lyrics_backdrop_style == d2d_renderer::LyricsBackdropStyle::Blossom
    }),
    Only("需关闭“自动压暗强度”", |ui| !ui.settings.lyrics_backdrop.auto_scrim),
];
const BLOSSOM_MANUAL_BLUR: &[Need] = &[
    Only("仅在封面流光背景时可用", |ui| {
        ui.settings.lyrics_backdrop_style == d2d_renderer::LyricsBackdropStyle::Blossom
    }),
    Only("需关闭“自动模糊半径”", |ui| !ui.settings.lyrics_backdrop.auto_blur),
];
const BLUR_ON: &[Need] = &[Only("需关闭“关闭歌词模糊”", |ui| !ui.settings.lyrics_disable_blur)];
const LEGACY_AUTO_EMPHASIS: &[Need] = &[
    Only("需关闭“新版歌词”后可用", |ui| !ui.settings.lyrics_blossom_motion),
    On("自动强调歌词", |ui| ui.settings.lyrics_auto_emphasis),
];
const ANTIALIASING: &[Need] = &[On("歌词页抗锯齿", |ui| ui.settings.lyrics_antialiasing_enabled)];
const BADGE: &[Need] = &[BADGE_ON];
const BADGE_ON: Need = On("显示音质标识", |ui| ui.settings.lyrics_audio_quality_badge.enabled);
const BADGE_ICON: &[Need] = &[
    BADGE_ON,
    On("显示音质图标", |ui| ui.settings.lyrics_audio_quality_badge.show_icon),
];
const DESKTOP_GLOW: &[Need] = &[On("逐字发光", |ui| ui.settings.desktop_lyrics_glow_enabled)];
const HOTKEYS: &[Need] = &[On("全局媒体快捷键", |ui| ui.settings.global_hotkeys_enabled)];
const AUTO_CHECK: &[Need] = &[On("启动时自动检查更新", |ui| ui.settings.auto_check_updates)];

// Search and cross-links share the actual control action. Never execute it during a jump. A master
// switch stands above its dependent rows, which is also their order among the results.
macro_rules! index {
    (@page ()) => { None };
    (@page ($page:ident)) => { Some(Detail::$page) };
    (@needs) => { &[] };
    (@needs $needs:ident) => { $needs };
    (@matches) => { |_| false };
    (@matches $action:pat) => { |a| matches!(a, $action) };
    ($($section:ident $page:tt => {$( $label:literal, $aliases:literal $([$needs:ident])? $(=> $action:pat)? ),* $(,)? })*) => {
        pub(super) static SETTINGS: &[Setting] = &[
            $($(Setting {
                section: Section::$section,
                page: index!(@page $page),
                label: $label,
                keywords: $aliases,
                needs: index!(@needs $($needs)?),
                matches: index!(@matches $($action)?),
            },)*)*
        ];
    };
}

index! {
    General () => {
        "常规", "通用",
        "界面语言", "language 中文 繁体 english 日本語 한국어" => SetAppLanguage(_),
        "关闭主窗口", "关闭窗口时 关闭行为 退出 最小化到托盘 tray close" => SetCloseWindowAction(_),
        "启动时自动检查更新", "启动 自动更新 升级" => ToggleAutoCheckUpdates,
        "自动下载更新，下次启动时安装", "自动更新 静默更新 静默安装 升级" [AUTO_CHECK] => ToggleAutoDownloadSilentInstall,
    }
    General (Hotkeys) => {
        "全局媒体快捷键", "热键 组合键 hotkey keyboard shortcut",
        "启用全局媒体快捷键", "热键 组合键 hotkey" => ToggleGlobalHotkeys,
        "播放 / 暂停", "全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::PlayPause) | SelectGlobalHotkeySlot(GlobalHotkeySlot::PlayPause),
        "下一首", "全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::NextTrack) | SelectGlobalHotkeySlot(GlobalHotkeySlot::NextTrack),
        "上一首", "全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::PrevTrack) | SelectGlobalHotkeySlot(GlobalHotkeySlot::PrevTrack),
        "再听一遍", "重播 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::RestartTrack) | SelectGlobalHotkeySlot(GlobalHotkeySlot::RestartTrack),
        "音量 +", "增大音量 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::VolumeUp) | SelectGlobalHotkeySlot(GlobalHotkeySlot::VolumeUp),
        "音量 -", "减小音量 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::VolumeDown) | SelectGlobalHotkeySlot(GlobalHotkeySlot::VolumeDown),
        "静音/取消静音", "静音 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleMute) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleMute),
        "喜欢当前歌曲", "红心 收藏 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::LikeCurrentTrack) | SelectGlobalHotkeySlot(GlobalHotkeySlot::LikeCurrentTrack),
        "显示/隐藏窗口", "托盘 最小化 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleWindow) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleWindow),
        "桌面歌词 开/关", "悬浮歌词 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleDesktopLyrics) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleDesktopLyrics),
        "桌面歌词 锁定/解锁", "锁词 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleDesktopLyricsLock) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleDesktopLyricsLock),
        "迷你窗口 开/关", "精简模式 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleMinimalMode) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleMinimalMode),
        "歌词页 开/关", "全屏歌词 全局媒体快捷键 热键 hotkey" [HOTKEYS] => StartRecordGlobalHotkey(GlobalHotkeySlot::ToggleLyricsOverlay) | SelectGlobalHotkeySlot(GlobalHotkeySlot::ToggleLyricsOverlay),
    }
    General (Proxy) => {
        "网络代理", "proxy",
        "播放代理服务器", "网络 HTTP HTTPS proxy 音频流" => TogglePlaybackProxy,
        "播放代理地址", "网络 URL proxy" => FocusNetworkProxyUrl(NetworkProxyTarget::Playback),
        "检查更新使用代理", "网络 HTTP HTTPS proxy 下载更新" => ToggleUpdateProxy,
        "更新代理地址", "网络 URL proxy" => FocusNetworkProxyUrl(NetworkProxyTarget::Updates),
    }
    Sources () => {
        "音源与账号", "",
        "音源", "播放后端切换 音乐源 Apple Music 网易云 QQ 酷狗 B站 哔哩哔哩 bilibili Spotify 本地 外部播放器" => SetPlaybackBackend(_),
        "账号", "登录 扫码 二维码 token cookie 退出登录 注销 微信 QQ登录 原装客户端账号" [ACCOUNT] => SyncOfficialClientAccount | StartWebAmLogin | StartNetEaseQrLogin | StartQQQrLogin(_)
                | StartKuGouQrLogin(_) | StartBiliQrLogin | StartSpotifyLogin,
        "音质", "音频质量 音频音质档位 网易云音质 QQ 音乐音质 酷狗音乐音质 Spotify 音质 无损 quality" [QUALITY] => SetNetEaseQuality(_) | SetQQQuality(_) | SetKuGouQuality(_) | SetBiliQuality(_) | SetSpotifyQuality(_),
        "音频质量", "Apple Music 无损 Hi-Res AAC lossless quality" [AM_WEB] => SetStreamingQuality { .. },
        "上报听歌记录", "Scrobble 听歌记录上报 历史记录 网易云" [NETEASE] => ToggleNetEaseScrobble,
        "内容地区", "地区 storefront 国区 美区" [AM] => SetStorefront(_),
        "个人资料库授权", "Media-User-Token cookie 资料库 播放列表" [AM_NATIVE] => PasteUserToken,
    }
    Sources (BiliPlayback) => {
        "B 站播放选项", "哔哩哔哩 B站 bilibili 播放音质及选项" [BILI],
        "CDN 节点", "B站 CDN 节点优选 卡顿" [BILI] => SetBiliCdnPref(_),
        "优先使用杜比音轨", "B站 Dolby" [BILI] => ToggleBiliPreferDolby,
        "同步观看历史", "B站 历史记录" [BILI] => ToggleBiliReportHistory,
        "视频硬件加速", "B站 硬件加速 硬件解码 GPU" [BILI] => ToggleBiliVideoHwAccel,
        "视频编码", "B站 AV1 HEVC H.264 AVC" [BILI] => SetBiliVideoCodecPref(_),
        "空降助手", "B站 广告 跳过 赞助 片头 片尾 sponsorblock" [BILI] => ToggleBiliSponsorBlock,
        "弹幕屏蔽词", "B站 弹幕 屏蔽 过滤 正则 关键词 danmaku" [BILI] => ToggleBiliDanmakuBlocklist,
    }
    Sources (Diagnostics) => {
        "诊断与修复", "播放故障 没声音 无法播放" [AM_NATIVE],
        "修复 Apple Music 播放", "播放故障诊断与 DRM 修复 检查" [AM_NATIVE] => CheckDrmHealth,
        "Apple Music 版本", "内核版本与命令表 AMPLibraryAgent 兼容性" [AM_NATIVE] => VerifyAmpCommandTable,
    }
    Sources (CustomSources) => {
        "自定义音源", "自定义音源与下载 音源脚本 js 洛雪 LX MusicFree 偏好音质",
        "导入音源", "在线导入 本地导入 音源脚本 js 洛雪 LX MusicFree" => FocusCustomSourceUrlInput,
    }
    Audio () => {
        "播放", "播放与音频",
        "音频输出设备", "耳机 扬声器 默认设备 声卡 声音 没声音 output device" => ToggleOutputDevicePopover,
        "无损直通", "bit-perfect 比特完美 独占 原样输出" [BITPERFECT] => ToggleLocalBitPerfect,
        "系统媒体控制发布 (SMTC)", "耳机播控 媒体键 系统媒体卡片" => ToggleSmtcPublish,
        "音频质量", "音质 无损 Hi-Res AAC lossless" [AM_NATIVE] => SetStreamingQuality { .. },
        "播放方式", "内置播放服务 Apple Music 应用" [AM_NATIVE] => SetUseBuiltinService(_),
        "WASAPI 独占输出 (绕过 SRC)", "独占模式 重采样" [AM_NATIVE] => ToggleAmExclusiveMode,
        "允许兼容转换", "WASAPI 重采样" [EXCLUSIVE] => ToggleAmExclusiveAllowResampling,
        "独占硬件缓冲区", "WASAPI 延迟" [EXCLUSIVE] => SetAmExclusiveHardwareBufferMs(_),
        "音量平衡", "响度 音量忽大忽小 sound check" [AM_NATIVE] => ToggleSoundCheck,
        "歌曲交叉渐入渐出", "淡入淡出 crossfade" [AM_NATIVE] => ToggleCrossfade,
    }
    Audio (SpatialAudio) => {
        "空间音频", "空间音频与声场选项 音效 环绕 耳机",
        "杜比双耳渲染", "Dolby Atmos 杜比全景声 双耳 HRTF 空间音频 网页版" => ToggleWebAmDolbyBinaural,
        "杜比输出模式", "双耳渲染 扬声器 7.1.4 直通 HDMI 杜比全景声 耳机 空间音频 AirPods" [DOLBY_ON] => SetDolbyOutputMode(_),
    }
    Library () => {
        "资料库", "曲库",
        "音乐文件夹", "本地曲库与歌词目录 添加本地文件夹 扫描 导入音乐 添加音乐 本地音乐" => PickLocalFolder,
        "打开音频文件", "导入音乐 添加音乐 本地音乐" => PickLocalAudioFiles,
        "网络位置", "添加网络源 NAS 网络共享 SMB WebDAV Subsonic Navidrome" => ToggleNasEditor,
        "重新扫描", "重新扫描曲库 刷新 本地音乐" => RescanLocalLibrary,
        "歌词文件夹", "歌词库 本地歌词 歌词目录 lrc ttml" => PickLyricsLibraryDir,
        "下载目录", "下载位置 路径 更改目录 保存位置" => PickDownloadDir,
        "下载音质", "下载音质选择 音质 音频质量 无损 Hi-Res FLAC MP3 AAC 平台 download quality" => SetDownloadQualitySettingsBackend(_) | SetDownloadAppleMusicQuality(_) | SetDownloadNetEaseQuality(_) | SetDownloadQQQuality(_) | SetDownloadKuGouQuality(_) | SetDownloadBiliQuality(_) | SetDownloadSpotifyQuality(_) | SetDownloadCustomSourceQuality(_) | SetDownloadCustomSourcePlatformQuality(_, _) | ToggleDownloadCustomSourcePerPlatformExpanded | FocusDownloadCustomSourceQualityInput | ApplyDownloadCustomSourceQualityInput | SelectDownloadCustomSourceQualityTargetPlatform(_),
        "下载时自动内嵌标签与封面", "音频标签 元数据 封面 歌词 MusicTag ID3 Vorbis FLAC MP3 M4A" => ToggleDownloadEmbedTags,
        "同时内嵌同步歌词", "音频标签 内嵌歌词 同步歌词 USLT LYRICS" => ToggleDownloadEmbedLyrics,
        "同步保存 .lrc 歌词文件", "音频标签 lrc 歌词导出 同目录 歌词文件" => ToggleDownloadExportLrc,
    }
    Appearance () => {
        "外观", "外观与主题",
        "外观模式", "浅色 深色 跟随系统 夜间 黑夜模式 暗色 dark light" => SetThemeMode(_),
        "表面材质", "液态玻璃 毛玻璃 纯色 Solid 透明 glass" => SetUiSurfaceStyle(_),
        "主题预设", "配色 皮肤 主题" => ApplyThemePreset(_),
        "强调色", "主题色 颜色 高亮色 accent" => ToggleThemeColorRgb(ThemeColorTarget::Accent),
    }
    Appearance (CustomColors) => {
        "自定义配色", "背景 表面 文字 主文字 画布色 表面色 颜色 RGB 皮肤" => SetActiveThemeRole(_),
        "主题包", "导入 导出 theme amtheme.json 皮肤 默认主题包 恢复默认主题 重置主题" => ImportThemePackFile,
    }
    Appearance (AppBackground) => {
        "应用背景", "自定义壁纸 纯色 渐变 图片 矢量 视频" => SetCustomBgMode(_),
        "渐变", "启用自定义渐变 渐变颜色 色标 背景" [BG_COLOR] => ToggleCustomBgGradient,
        "渐变角度", "方向 背景" [GRADIENT] => SetCustomBgGradientAngle(_),
        "背景文件", "选择图片 壁纸 GIF 视频 SVG" [BG_FILE] => PickCustomBgFile,
        "背景模糊", "背景柔和模糊 blur" [BG_FILE] => ScrubCustomBgBlur(_),
        "显示模式", "原图 拉伸 背景比例 适应" [BG_FILE] => SetCustomBgFitMode(_),
        "缩放", "背景缩放 放大 缩小" [BG_FILE] => ScrubCustomBgScale(_),
        "X 轴", "背景水平位置 左右偏移" [BG_FILE] => ScrubCustomBgOffsetX(_),
        "Y 轴", "背景垂直位置 上下偏移" [BG_FILE] => ScrubCustomBgOffsetY(_),
        "侧边栏透明度", "侧栏 透明 不透明度 sidebar transparency" => ScrubSidebarTransparency(_),
        "背景变暗", "背景压暗强度 亮度" [BG_ANY] => ScrubCustomBgDim(_),
    }
    Appearance (Material) => {
        "材质与窗口", "高级显示与动效",
        "视觉渲染档位", "画质 节能 渲染质量 省电 GPU" [GLASS] => SetVisualRenderTier(_),
        "液态玻璃风格", "清透 磨砂 清澈通透 柔和磨砂" [GLASS] => SetLiquidGlassStyle(_),
        "液态玻璃不透明度", "透明度 不透明度 通透 着色 液态玻璃 Apple Park opacity transparency" [GLASS] => ScrubLiquidGlassOpacity(_),
        "背景模糊", "液态玻璃 背景模糊 模糊半径 模糊强度 blur radius" [GLASS] => ScrubLiquidGlassBlur(_),
        "背景模糊散光", "散光 环境散光 模糊散光 通透 锐利 scatter bloom blur fill" [GLASS] => ToggleLiquidGlassScatter,
        "折射强度", "光学折射强度 液态玻璃" [GLASS] => ScrubLiquidGlassRefraction(_),
        "色散强度", "边缘色散强度 液态玻璃" [GLASS] => ScrubLiquidGlassDispersion(_),
        "液态玻璃底色", "底色浓度 染色" [GLASS] => ToggleThemeColorRgb(ThemeColorTarget::GlassTint),
        "液态玻璃阴影", "液态玻璃边缘阴影 shadow" [GLASS] => ToggleLiquidGlassShadow,
        "液态玻璃悬停效果", "液态玻璃按钮悬停效果 鼠标悬停 hover 缩放 光斑" [GLASS] => ToggleLiquidGlassButtonHover,
        "毛玻璃不透明度", "透明度" [FROSTED] => ScrubFrostedGlassOpacity(_),
        "毛玻璃分辨率", "精细度" [FROSTED] => ScrubFrostedGlassResolution(_),
        "深色模式描边", "毛玻璃边框" [FROSTED] => SetFrostedGlassBorderLightInDark(_),
        "浅色模式描边", "毛玻璃边框" [FROSTED] => SetFrostedGlassBorderLightInLight(_),
        "侧栏按钮凹陷样式", "侧栏 凹 凸 recessed" => ToggleSidebarButtonsRecessed,
        "搜索栏使用材质效果", "搜索栏开启液态玻璃 / 毛玻璃" [NOT_SOLID] => ToggleSearchBarGlass,
        "搜索栏凹陷样式", "凹 凸 recessed" => ToggleSearchBarRecessed,
        "侧栏底部显示头像与昵称", "侧栏 账号 昵称 profile avatar" => ToggleSidebarFooterShowUserProfile,
        "侧栏底部按钮使用胶囊样式", "侧栏 胶囊 圆形 pill capsule" => ToggleSidebarFooterCapsuleButton,
        "窗口圆角", "沉浸式窗口边框圆角 直角" => SetWindowCornerRadius(_),
        "动画速度", "动效速度 过渡速度 弹簧 speed animation" => SetAnimationSpeed(_),
        "任务栏缩略图显示专辑封面", "任务栏 缩略图 预览 封面 专辑封面 Alt+Tab 切换器 taskbar thumbnail preview cover album art" => ToggleTaskbarAlbumArtPreview,
        "进度条两侧显示时间", "播放控制栏 进度条 时间 播放时间 剩余时间 progress time" => TogglePlayerBarShowProgressTime,
        "音量调节默认展开", "播放控制栏 音量 展开 折叠 浮窗 volume slider popover" => TogglePlayerBarVolumeExpanded,
        "发光", "播放控制栏 开关 样式 白色 发光 glow" => TogglePlayerBarToggleGlow,
        "使用星标替代红心收藏", "收藏 喜欢 红心 星星 星标 star heart favorite like" => ToggleUseStarLikeIcon,
    }
    Lyrics () => {
        "歌词", "歌词与桌面歌词",
        "字号", "歌词字体大小 歌词大小 歌词字号 字体大小 缩放" => ScrubLyricsFontScale(_),
        "沉浸模式", "歌词页沉浸模式 隐藏控件" => ToggleLyricsImmersiveMode,
        "歌词视图引擎", "Canvas WebView 插件" => SetLyricsViewEngine(_),
        "歌词预设", "导入 导出 preset amlyrics.json" => ImportLyricsPresetFile,
    }
    Lyrics (Typography) => {
        "字体与排版", "排版与字体 歌词字体 fonts",
        "字重", "歌词字体粗细 粗体 字体" => SetLyricsFontWeight(_),
        "斜体", "歌词斜体显示 italic 字体" => ToggleLyricsFontItalic,
        "中文字体", "中文歌词字体 自定义 导入字体" => ImportLyricsCustomFont,
        "西文字体", "西文歌词字体 英文字体 拉丁" => ImportLyricsLatinCustomFont,
        "按语种设置字体", "多语种 语言 日文 日语 韩文 韩语 字体 font Japanese Korean" => ToggleLyricsLanguageFontPicker,
        "西文字间距", "英文歌词字间距 字距" => SetLyricsLatinLetterSpacing(_),
        "繁体歌词隐藏翻译", "繁体歌词自动隐藏翻译 繁中" => ToggleLyricsAutoHideTradZhTranslation,
    }
    Lyrics (Motion) => {
        "动效", "歌词动画 动效与刷新率",
        "启用 Blossom 动效", "LyricsBlossom 解析弹簧 上浮 高光 残影" => ToggleLyricsBlossomMotion,
        "上浮档位", "LyricsBlossom 歌词上浮 2dp 3dp 4dp 5dp 6dp" [BLOSSOM_MOTION] => SetLyricsBlossomLiftLevel(_),
        "强调上浮版本", "LyricsBlossom v0 v1 强调上浮 叠加高潮" [BLOSSOM_MOTION] => SetLyricsBlossomEmphasisVersion(_),
        "高光强度", "LyricsBlossom HDR+ 外发光 高光强度" [BLOSSOM_MOTION] => ScrubLyricsBlossomGlowBoost(_),
        "基础文字发光", "LyricsBlossom 普通歌词 发光 HDR+ 基础发光" [BLOSSOM_MOTION] => ToggleLyricsBlossomBaseGlow,
        "80 帧运动残影", "LyricsBlossom 残影 echo 环形缓冲" [BLOSSOM_MOTION] => SetLyricsBlossomEchoMode(_),
        "标注强调的效果", "歌词标注强调效果 发光 放大 浮动 飘动" [LEGACY_LYRICS] => ToggleLyricsEmphasisFx { auto_detected: false, .. },
        "自动强调歌词", "自动检测歌词强调 长音" [LEGACY_LYRICS] => ToggleLyricsAutoEmphasis,
        "自动强调的效果", "自动检测强调效果 发光 放大 浮动 飘动" [LEGACY_AUTO_EMPHASIS] => ToggleLyricsEmphasisFx { auto_detected: true, .. },
        "非强调歌词效果", "非强调歌词附加发光 / 放大 特效" [LEGACY_LYRICS] => SetLyricsNonEmphasisEffect(_),
        "上浮距离", "歌词上浮距离 飘动" [LEGACY_LYRICS] => SetLyricsLiftDistance(_),
        "西文按词律动", "西文歌词按词律动 逐字 英文" [LEGACY_LYRICS] => ToggleLyricsLatinByWord,
        "长单词逐字母浮动", "英文长词单字符飘动 上浮" [LEGACY_LYRICS] => ToggleLyricsLatinLongWordFloat,
        "进度波浪效果", "歌词进度边界弹性波浪" [LEGACY_LYRICS] => ToggleLyricsFrontierWave,
        "中日文字形变", "中文/日文等方块字扭曲动效 波浪" [LEGACY_LYRICS] => ToggleLyricsCjkWaveShear,
        "行末单词渐亮", "末尾停留整词渐亮 发光" [LEGACY_LYRICS] => ToggleLyricsEndHoldGlow,
        "背景样式", "封面流光 轻量背景 像素矩阵 AudioLink 歌词背景" => SetLyricsBackdropStyle(_),
        "音频律动", "LyricsBlossom 背景 律动 音频律动 节奏 频谱" [NON_LIGHTWEIGHT_BACKDROP] => ToggleLyricsBackdropAudio,
        "音量归一化 (AGC)", "LyricsBlossom AGC 自动增益 音量归一化 音频律动" [BLOSSOM_AUDIO] => ToggleLyricsBackdropVolumeNorm,
        "律动灵敏度", "LyricsBlossom 灵敏度 缩放 脉冲 音频律动" [BLOSSOM_AUDIO] => ScrubLyricsBackdropSensitivity(_),
        "阶段视图", "LyricsBlossom 最终 模糊 三层 对比 调试 视图" [BLOSSOM_BACKDROP] => SetLyricsBackdropStage(_),
        "网格预设", "LyricsBlossom 网格 预设 自动 P1 P2 P3 P4 P5" [BLOSSOM_BACKDROP] => SetLyricsBackdropPreset(_),
        "旋转速度倍率", "LyricsBlossom 旋转 速度 倍率 流速" [BLOSSOM_BACKDROP] => ScrubLyricsBackdropSpeed(_),
        "基础饱和度", "LyricsBlossom 饱和度 颜色 鲜艳" [BLOSSOM_BACKDROP] => ScrubLyricsBackdropSaturation(_),
        "自动压暗强度", "LyricsBlossom 压暗 遮罩 自动 Scrim" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropAutoScrim,
        "手动压暗强度", "LyricsBlossom 手动 压暗 遮罩 Scrim" [BLOSSOM_MANUAL_SCRIM] => ScrubLyricsBackdropManualScrim(_),
        "自动模糊半径", "LyricsBlossom 模糊 半径 自动 BroadBlur" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropAutoBlur,
        "手动模糊半径", "LyricsBlossom 手动 模糊 半径 BroadBlur" [BLOSSOM_MANUAL_BLUR] => ScrubLyricsBackdropManualBlur(_),
        "复古横屏风格", "LyricsBlossom 复古 横屏 风格 Retro" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropRetro,
        "减弱背景动态", "LyricsBlossom 减弱动态 背景 动态" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropReduceMotion,
        "竖屏渐变遮罩", "LyricsBlossom 竖屏 渐变 遮罩 Scrim" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropPortraitScrim,
        "显示网格线框", "LyricsBlossom 网格 线框 Wireframe 调试" [BLOSSOM_BACKDROP] => ToggleLyricsBackdropWireframe,
        "恢复背景默认参数", "LyricsBlossom 恢复默认 重置 背景参数" [BLOSSOM_BACKDROP] => ResetLyricsBackdropDefaults,
        "关闭歌词模糊", "歌词 模糊 景深 省电 显卡" => ToggleLyricsDisableBlur,
        "降低未唱歌词清晰度", "未唱歌词轻度降采样节能 模糊 省电" [BLUR_ON] => ToggleLyricsBlurDownsample,
        "歌词页抗锯齿", "歌词 锯齿 平滑 清晰 MSAA TAA" => ToggleLyricsAntialiasing,
        "抗锯齿性能档位", "歌词 锯齿 MSAA TAA" [ANTIALIASING] => SetLyricsAntialiasingMode(_),
    }
    Lyrics (QualityBadge) => {
        "音质标识", "音质 编码 码率 badge",
        "显示音质标识", "音质 无损 高解析度 Hi-Res 编码 码率 badge" => ToggleLyricsAudioQualityBadge,
        "显示内容", "音质显示内容 编码格式 规格 码率 codec bitrate" [BADGE] => ToggleLyricsQualityField(_),
        "显示音质图标", "音质标识显示图标 icon" [BADGE] => ToggleLyricsQualityShowIcon,
        "无损图标样式", "音质图标 lossless icon" [BADGE_ICON] => SetLyricsLosslessIconStyle(_),
        "高解析度无损图标样式", "Hi-Res 音质图标 hires icon" [BADGE_ICON] => SetLyricsHiResIconStyle(_),
        "高解析度无损图标使用金色", "金色 纯白 Hi-Res gold" [BADGE_ICON] => ToggleLyricsHiResIconGold,
        "显示边框", "音质标识显示边框 无边框 胶囊 border" [BADGE] => ToggleLyricsQualityShowBorder,
        "填充", "音质标识填充透明度 半透明 fill opacity" [BADGE] => SetLyricsQualityFillOpacity(_),
        "边框与填充颜色", "音质标识填充颜色 边框颜色 color" [BADGE] => SetLyricsQualityFillColor(_),
    }
    Lyrics (DesktopLyrics) => {
        "桌面歌词", "桌面悬浮歌词 置顶" => ToggleDesktopLyrics,
        "锁定桌面歌词", "鼠标穿透 解锁" => ToggleDesktopLyricsLocked,
        "置于任务栏上方", "桌面歌词" => ToggleDesktopLyricsAboveTaskbar,
        "重置位置", "重置桌面歌词位置" => ResetDesktopLyricsPos,
        "字号", "桌面歌词字号 大小" => SetDesktopLyricsFontSize(_),
        "字重", "桌面歌词 字体粗细 粗体" => SetDesktopLyricsFontWeight(_),
        "显示模式", "桌面歌词 单行 双行" => SetDesktopLyricsSingleLine(_),
        "对齐方式", "桌面歌词 居中" => SetDesktopLyricsAlign(_),
        "显示翻译", "桌面歌词 显示歌词翻译" => ToggleDesktopLyricsShowTranslation,
        "不透明度", "桌面歌词 透明度" => ScrubDesktopLyricsOpacity(_),
        "文字描边与阴影", "桌面歌词" => ToggleDesktopLyricsOutline,
        "已唱歌词颜色", "桌面歌词" => ToggleThemeColorRgb(ThemeColorTarget::DesktopLyricsSung),
        "未唱歌词颜色", "桌面歌词" => ToggleThemeColorRgb(ThemeColorTarget::DesktopLyricsUnsung),
        "切换动画", "桌面歌词 歌词切换过渡动画 滑动淡入 柔和淡化" => SetDesktopLyricsLineTransition(_),
        "逐字上浮", "桌面歌词 样式与特效" => ToggleDesktopLyricsFloat,
        "逐字发光", "桌面歌词 逐字光学发光 样式与特效" => ToggleDesktopLyricsGlow,
        "发光强度", "桌面歌词 逐字发光" [DESKTOP_GLOW] => ScrubDesktopLyricsGlowIntensity(_),
        "显示和声", "桌面歌词 多声部与和声显示" => ToggleDesktopLyricsMultiVocal,
    }
    Advanced () => {
        "高级", "性能与缓存",
        "性能策略", "自动均衡 极致视觉 省电轻量 省电 卡顿 掉帧 硬件负载 流畅 CPU GPU 显存" => SetPerfPolicyMode(_),
        "增强内存释放", "内存优化 占内存 内存 显存 卡顿" => ToggleAggressiveMemoryRelease,
        "减弱动态效果", "减少动画 减弱动效 省电 reduce motion" => ToggleReduceMotion,
        "性能监视窗口", "性能监视 监控 浮窗 独立窗口 fps cpu gpu 内存 显存 磁盘 网络 HUD" => TogglePerfMonitorOverlay,
    }
    Advanced (Cache) => {
        "缓存", "各平台缓存状态与空间占用 占空间 缓存大小 磁盘占用 清理缓存 清空缓存 清空全部 cache" => RefreshCacheStats | AskBefore(_) | ClearPlatformCache(_),
        "刷新当前页面", "刷新当前页 重新加载" => RefreshCurrentView,
    }
    Advanced (RefreshRates) => {
        "刷新率与动态封面", "可视化与动态封面 帧率 fps",
        "歌词页面刷新率", "帧率 fps 省电" => SetLyricsFpsCap(_),
        "在后台时降低刷新率", "后台失焦时歌词页自动降频 后台帧率 省电" => ToggleLyricsLimitUnfocusedFps,
        "可视化页面刷新率", "帧率 fps 省电" => SetVizFpsCap(_),
        "实时频谱图标", "实时频谱播放图标" => ToggleLiveEqIconSpectrum,
        "动态封面（实验性）", "动态专辑封面 motion" [AM] => ToggleMotionArtwork,
        "歌词页封面清晰度", "分辨率 压缩" => SetLyricsCoverClarity(_),
    }
    Advanced (Plugins) => {
        "插件", "插件中心 扩展",
        "导入插件", "导入与管理 安装 本地文件 文件夹 URL 重扫" => PluginImportUrl | PluginImportFile,
        "界面布局", "界面槽位布局 layout.json 重载布局 恢复默认" => LayoutOpenFile,
        "本地挂件接口", "启用本地挂件网关 外部挂件与直播接口 OBS 令牌 companion" => ToggleCompanionGateway,
    }
    About () => {
        "关于", "关于与更新",
        "检查更新", "版本 升级 更新 GitHub Releases" => CheckForUpdates,
        "更新通道", "稳定版 抢鲜体验 预发布 prerelease dev 关于" => SetUpdateChannel(_),
        "更新日志", "版本 更新概要 新功能 changelog whats new" => OpenWhatsNewModal,
        "运行与崩溃日志", "日志目录 log 崩溃" => OpenLogsFolder,
        "GitHub 仓库", "项目主页 源代码 反馈 帮助 问题" => OpenUrl(_),
    }
    About (Supporters) => {
        "支持者与贡献者", "赞助 捐款 爱发电 supporters contributors" => RefreshSupporters,
    }
}

impl Setting {
    /// A page as a whole; it has no row to scroll to.
    pub(super) fn is_page(&self) -> bool {
        self.label == self.page_title()
    }

    fn page_title(&self) -> &'static str {
        self.page.map_or_else(|| self.section.full_title(), Detail::title)
    }

    /// Where the setting is, for the line under its name.
    pub fn place(&self) -> String {
        let section = self.section.title_text();
        match self.page {
            Some(page) if !self.is_page() => format!("{section} › {}", page.title_text()),
            Some(_) => section.into_owned(),
            None if self.is_page() => i18n::translate_ui_text("设置").into_owned(),
            None => section.into_owned(),
        }
    }

    pub fn label_text(&self) -> std::borrow::Cow<'static, str> {
        if self.is_page() {
            self.page
                .map_or_else(|| self.section.title_text(), Detail::title_text)
        } else {
            i18n::ui_label(self.label)
        }
    }

    /// Why the row is not drawn at the moment, or `None` if it is.
    pub fn unavailable(&self, ui: &AppUi) -> Option<String> {
        self.needs.iter().find_map(|need| match need {
            Only(text, met) => (!met(ui)).then(|| i18n::translate_ui_text(text).into_owned()),
            On(switch, met) => (!met(ui)).then(|| {
                let switch = i18n::ui_label(switch);
                i18n::translate_ui_text(&format!("需开启“{switch}”")).into_owned()
            }),
        })
    }

    pub fn anchor(&self, hits: &[HitRegion]) -> Option<RectF> {
        hits.iter()
            .find(|hit| (self.matches)(&hit.action))
            .map(|hit| hit.rect)
    }
}

/// Exact names first, then names that contain the query, then other words for the setting.
pub(super) fn results(query: &str) -> Vec<&'static Setting> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(u8, &'static Setting)> = Vec::new();
    for item in SETTINGS {
        let shown = item.label_text().to_lowercase();
        let source = item.label.to_lowercase();
        let rank = if shown == query || source == query {
            u8::from(!item.is_page())
        } else if shown.contains(&query) || source.contains(&query) {
            2
        } else {
            let text = format!("{shown} {source} {}", item.keywords.to_lowercase());
            if !query.split_whitespace().all(|term| text.contains(term)) {
                continue;
            }
            3
        };
        found.push((rank, item));
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, item)| item).collect()
}
