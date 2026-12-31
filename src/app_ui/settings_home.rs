use super::settings_nav::{
    BackendFaqItem, BackendOnboardingPlan, BackendOnboardingStep, OnboardingStepStatus,
    SettingsDetailPage, SettingsNavState, SettingsSectionId, SETTINGS_HOME_CARD_RADIUS,
    SETTINGS_SUBPAGE_HEADER_H,
};
use super::*;

impl AppUi {
    /// Single source of truth for the active playback backend's live connection / login readiness.
    /// Returns `(is_ready, compact_status_pill, concise_detail)`.
    pub(in crate::app_ui) fn active_backend_connection_status(
        &self,
    ) -> (bool, &'static str, String) {
        match self.settings.playback_backend {
            PlaybackBackend::AppleMusicNative => {
                if self.official_account.signed_in {
                    let mut parts = Vec::new();
                    if let Some(ref n) = self.official_account.display_name {
                        if !n.trim().is_empty() {
                            parts.push(n.clone());
                        }
                    }
                    if let Some(ref sf) = self.official_account.storefront {
                        let region = crate::am_native::storefront::region_from_storefront(sf);
                        if !region.is_empty() {
                            parts.push(format!("{} 区", region.to_uppercase()));
                        }
                    }
                    if self.has_am_user_token() {
                        parts.push(i18n::translate_ui_text("云端歌单已同步").into_owned());
                    } else if self.official_account.subscription_active {
                        parts.push(i18n::translate_ui_text("可播放无损").into_owned());
                    }
                    let detail = if parts.is_empty() {
                        i18n::translate_ui_text("已连接 Apple Music 应用").into_owned()
                    } else {
                        parts.join(" · ")
                    };
                    (true, "已连接", detail)
                } else if self.agent_status.connected {
                    (
                        true,
                        "已连接",
                        i18n::translate_ui_text("已连接").into_owned(),
                    )
                } else {
                    (
                        false,
                        "待配置",
                        i18n::translate_ui_text("同步 Apple Music 应用账号后可播放完整歌曲")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::AppleMusicWeb => {
                if let Some(account) = self.native_am_login.current_account() {
                    (
                        true,
                        "已登录",
                        native_am_login::account_status_text(account),
                    )
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("应用内登录 Apple ID 后可播放完整歌曲")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::NetEase => {
                if self.netease_account.logged_in {
                    let badge = if !self.netease_account.vip_label.trim().is_empty() {
                        self.netease_account.vip_label.as_str()
                    } else if self.netease_account.is_vip {
                        "黑胶 VIP"
                    } else {
                        "普通用户"
                    };
                    let detail = if !self.netease_account.nickname.trim().is_empty() {
                        format!("{} · {}", self.netease_account.nickname.trim(), badge)
                    } else {
                        self.netease_account.message.clone()
                    };
                    (true, "已登录", detail)
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("登录后可同步歌单")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::QQMusic => {
                if self.qq_account.logged_in {
                    let detail = if !self.qq_account.nickname.trim().is_empty() {
                        self.qq_account.nickname.trim().to_string()
                    } else {
                        self.qq_account.message.clone()
                    };
                    (true, "已登录", detail)
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("登录后可同步歌单")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::KuGou => {
                if self.kugou_account.logged_in {
                    let detail = if !self.kugou_account.nickname.trim().is_empty() {
                        if self.kugou_account.is_vip
                            && !self.kugou_account.vip_label.trim().is_empty()
                        {
                            format!(
                                "{} · {}",
                                self.kugou_account.nickname.trim(),
                                self.kugou_account.vip_label.trim()
                            )
                        } else {
                            self.kugou_account.nickname.trim().to_string()
                        }
                    } else {
                        self.kugou_account.message.clone()
                    };
                    (true, "已登录", detail)
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("登录后可同步歌单")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::ApplePodcasts => (
                true,
                "已就绪",
                i18n::translate_ui_text("官方公开源 · 无需登录").into_owned(),
            ),
            PlaybackBackend::Bilibili => {
                if self.bili_account.logged_in {
                    let detail = if !self.bili_account.nickname.trim().is_empty() {
                        if self.bili_account.is_vip {
                            format!("{} · 大会员", self.bili_account.nickname.trim())
                        } else {
                            self.bili_account.nickname.trim().to_string()
                        }
                    } else {
                        self.bili_account.message.clone()
                    };
                    (true, "已登录", detail)
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("登录后可同步收藏夹")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::Spotify => {
                let logged_in = self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
                    || self.spotify_status.logged_in;
                if logged_in {
                    let name = self.settings.spotify_display_name.trim();
                    let detail = if !name.is_empty() {
                        name.to_string()
                    } else if self.settings.spotify_is_premium {
                        "Spotify Premium".to_string()
                    } else {
                        "Spotify".to_string()
                    };
                    (true, "已登录", detail)
                } else {
                    (
                        false,
                        "未登录",
                        i18n::translate_ui_text("登录后可同步资料库")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::Local => {
                let cnt = self.settings.local_sources.len();
                if cnt > 0 {
                    (
                        true,
                        "已添加",
                        i18n::translate_ui_text(&format!("{cnt} 个音乐位置")).into_owned(),
                    )
                } else {
                    (
                        false,
                        "待添加",
                        i18n::translate_ui_text("添加文件夹或 NAS")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::CustomSource => {
                let active_bid = get_active_playback_backend_id();
                if active_bid.is_plugin() {
                    if let Some(handle) = backends::backend_by_id(active_bid) {
                        return (true, "插件音源", handle.display_name().to_string());
                    }
                }
                if let Some(active) = self.custom_source_ui.registry.active_source() {
                    (
                        true,
                        "已就绪",
                        format!("{} ({})", active.meta.name, active.meta.format.badge_label()),
                    )
                } else if !self.custom_source_ui.registry.sources.is_empty() {
                    (
                        false,
                        "未启用",
                        i18n::translate_ui_text("已导入，未启用")
                            .into_owned(),
                    )
                } else {
                    (
                        false,
                        "待导入",
                        i18n::translate_ui_text("导入 .js 音源后可播放和下载")
                            .into_owned(),
                    )
                }
            }
            PlaybackBackend::ExternalSmtc => {
                if self.smtc.active && !self.smtc.title.is_empty() {
                    (
                        true,
                        "正在使用",
                        format!("{} — {}", self.smtc.title, self.smtc.artist),
                    )
                } else {
                    (
                        true,
                        "等待播放",
                        i18n::translate_ui_text("在其他播放器中开始播放")
                            .into_owned(),
                    )
                }
            }
        }
    }

    /// Builds the unified 3-step visual onboarding & troubleshooting plan for the active backend.
    pub(in crate::app_ui) fn build_backend_onboarding_plan(&self) -> BackendOnboardingPlan {
        let be = self.settings.playback_backend;
        match be {
            PlaybackBackend::AppleMusicNative => {
                let s1 = self.amp_compat.as_ref().is_some_and(|rep| rep.installed)
                    || self.official_account.signed_in
                    || self.agent_status.connected;
                let s2 = self.official_account.signed_in;
                let s3 = self.has_am_user_token();
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: if s1 {
                        i18n::translate_ui_text("已安装 Apple Music")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text(
                            "从 Microsoft Store 安装 Apple Music，并播放任意歌曲 1 秒",
                        )
                        .into_owned()
                    },
                    status: if s1 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s1).then_some("打开商店"),
                    action: (!s1).then_some(UiAction::OpenAppleMusicStore),
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        let sf = self
                            .official_account
                            .storefront
                            .as_deref()
                            .map(crate::am_native::storefront::region_from_storefront)
                            .filter(|region| !region.is_empty())
                            .map(|region| format!(" ({})", region.to_uppercase()))
                            .unwrap_or_default();
                        format!(
                            "{}{}",
                            i18n::translate_ui_text("已同步账号与地区"),
                            sf
                        )
                    } else {
                        i18n::translate_ui_text(
                            "在 Apple Music 应用中登录订阅账号，然后同步",
                        )
                        .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else if s1 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: (!s2).then_some("同步账号"),
                    action: (!s2).then_some(UiAction::SyncOfficialClientAccount),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("可同步播放列表与收藏")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text(
                            "粘贴网页版的授权令牌，可同步播放列表与收藏（可选）",
                        )
                        .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else if s2 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: (!s3).then_some("粘贴"),
                    action: (!s3).then_some(UiAction::PasteUserToken),
                };
                let completed = usize::from(s1) + usize::from(s2) + usize::from(s3);
                let (cta_lbl, cta_act) = if !s1 {
                    (Some("打开商店"), Some(UiAction::OpenAppleMusicStore))
                } else if !s2 {
                    (Some("同步账号"), Some(UiAction::SyncOfficialClientAccount))
                } else if !s3 {
                    (Some("粘贴"), Some(UiAction::PasteUserToken))
                } else {
                    (None, None)
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "设置 Apple Music",
                    ready: s1 && s2 && s3,
                    completed_steps: completed,
                    steps: [step1, step2, step3],
                    primary_cta_label: cta_lbl,
                    primary_cta_action: cta_act,
                    faqs: vec![
                        BackendFaqItem {
                            question: "切换歌曲后没有声音？",
                            answer: "在 Apple Music 应用中播放任意歌曲 1 秒。仍无声音时，使用“诊断与修复”。",
                        },
                        BackendFaqItem {
                            question: "不粘贴令牌能否播放？",
                            answer: "可以。令牌仅用于同步播放列表与收藏。",
                        },
                        BackendFaqItem {
                            question: "地区不正确或内容为空？",
                            answer: "点击“同步账号”，或选择内容地区。",
                        },
                    ],
                }
            }
            PlaybackBackend::AppleMusicWeb => {
                let account = self.native_am_login.current_account();
                let signed_in =
                    account.is_some() || native_am_login::has_stored_native_account();
                let token_ready = signed_in && !self.am_user_token().trim().is_empty();
                let detail = account
                    .map(native_am_login::account_status_text)
                    .unwrap_or_else(|| i18n::translate_ui_text("尚未登录 Apple ID").into_owned());
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "原生登录",
                    detail: if signed_in {
                        detail.clone()
                    } else {
                        i18n::translate_ui_text("应用内原生登录，无需浏览器窗口").into_owned()
                    },
                    status: if signed_in {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!signed_in).then_some("登录"),
                    action: (!signed_in).then_some(UiAction::StartWebAmLogin),
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "会话",
                    detail: if signed_in {
                        i18n::translate_ui_text("已保存本机会话与设备配置").into_owned()
                    } else {
                        i18n::translate_ui_text("登录成功后自动保存") .into_owned()
                    },
                    status: if signed_in {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "媒体令牌",
                    detail: if signed_in {
                        i18n::translate_ui_text("登录后自动获取（仅保存在内存）").into_owned()
                    } else {
                        i18n::translate_ui_text("用于无损/高解析度播放").into_owned()
                    },
                    status: if token_ready {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "设置 Apple ID 原生登录",
                    ready: token_ready,
                    completed_steps: if token_ready {
                        3
                    } else if signed_in {
                        2
                    } else {
                        0
                    },
                    steps: [step1, step2, step3],
                    primary_cta_label: (!token_ready).then_some(if signed_in {
                        "重新登录"
                    } else {
                        "登录 Apple ID"
                    }),
                    primary_cta_action: (!token_ready).then_some(UiAction::StartWebAmLogin),
                    faqs: vec![
                        BackendFaqItem {
                            question: "点击登录后在哪里输入密码？",
                            answer: "应用内会弹出 Apple ID 登录与双重认证验证码输入框。",
                        },
                        BackendFaqItem {
                            question: "密码会被保存吗？",
                            answer: "不会。密码与验证码只保留在内存中，设置文件和日志都不会写入。",
                        },
                        BackendFaqItem {
                            question: "无损/高解析度何时可用？",
                            answer: "认证、FairPlay 解密与播放链路均已完成，可直接播放无损和高解析度音频。",
                        },
                    ],
                }
            }
            PlaybackBackend::NetEase => {
                let s1 = true;
                let s2 = self.netease_account.logged_in;
                let s3 = self.netease_account.logged_in;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("已就绪")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        self.netease_account.message.clone()
                    } else {
                        i18n::translate_ui_text("使用网易云音乐 App 扫码，或粘贴 Cookie")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("扫码登录"),
                    action: (!s2).then_some(UiAction::StartNetEaseQrLogin),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已同步歌单与推荐")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text("登录后自动同步")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "登录网易云音乐",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("扫码登录"),
                    primary_cta_action: (!s2).then_some(UiAction::StartNetEaseQrLogin),
                    faqs: vec![
                        BackendFaqItem {
                            question: "二维码无效或扫码后无反应？",
                            answer: "点击“刷新二维码”，或改用“粘贴 Cookie”。",
                        },
                        BackendFaqItem {
                            question: "如何获取 Cookie？",
                            answer: "在浏览器中登录网易云音乐，按 F12，从网络请求头中复制完整 Cookie。",
                        },
                    ],
                }
            }
            PlaybackBackend::QQMusic => {
                let s1 = true;
                let s2 = self.qq_account.logged_in;
                let s3 = self.qq_account.logged_in;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("已就绪")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        self.qq_account.message.clone()
                    } else {
                        i18n::translate_ui_text("使用手机 QQ 或微信扫码，或粘贴 Cookie")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("QQ 扫码登录"),
                    action: (!s2).then_some(UiAction::StartQQQrLogin(qq_api::QQQrLoginMode::QQ)),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已同步歌单")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text("登录后自动同步")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "登录 QQ 音乐",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("QQ 扫码登录"),
                    primary_cta_action: (!s2)
                        .then_some(UiAction::StartQQQrLogin(qq_api::QQQrLoginMode::QQ)),
                    faqs: vec![
                        BackendFaqItem {
                            question: "提示缺少 qm_keyst？",
                            answer: "建议扫码登录，或从浏览器网络请求头中复制完整 Cookie。",
                        },
                        BackendFaqItem {
                            question: "二维码无效？",
                            answer: "点击“刷新二维码”。",
                        },
                    ],
                }
            }
            PlaybackBackend::KuGou => {
                let s1 = true;
                let s2 = self.kugou_account.logged_in;
                let s3 = self.kugou_account.logged_in;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("已就绪")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        self.kugou_account.message.clone()
                    } else {
                        i18n::translate_ui_text("使用酷狗音乐 App 扫码，或粘贴 Cookie")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("扫码登录"),
                    action: (!s2).then_some(UiAction::StartKuGouQrLogin(kugou_api::KuGouQrLoginMode::Standard)),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已同步歌单与推荐")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text("未登录时可播放免费歌曲")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "登录酷狗音乐",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("扫码登录"),
                    primary_cta_action: (!s2).then_some(UiAction::StartKuGouQrLogin(kugou_api::KuGouQrLoginMode::Standard)),
                    faqs: vec![
                        BackendFaqItem {
                            question: "支持哪些登录方式？",
                            answer: "使用酷狗音乐 / 酷狗概念版 App 扫码，或粘贴包含 userid 和 token 的 Cookie。",
                        },
                        BackendFaqItem {
                            question: "未登录能否播放？",
                            answer: "可播放免费歌曲，VIP 和付费歌曲仅可试听。",
                        },
                    ],
                }
            }
            PlaybackBackend::ApplePodcasts => {
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("官方公开源 · 无需登录").into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "浏览",
                    detail: i18n::translate_ui_text("可浏览热门播客榜单并搜索节目").into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "订阅",
                    detail: i18n::translate_ui_text("订阅状态保存在本机，支持单集播放与下载").into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "Apple 播客",
                    ready: true,
                    completed_steps: 3,
                    steps: [step1, step2, step3],
                    primary_cta_label: None,
                    primary_cta_action: None,
                    faqs: vec![BackendFaqItem {
                        question: "是否需要登录？",
                        answer: "无需登录，直接使用 Apple 官方公开榜单、检索与节目 RSS 订阅源。",
                    }],
                }
            }
            PlaybackBackend::Bilibili => {
                let s1 = true;
                let s2 = self.bili_account.logged_in;
                let s3 = self.bili_account.logged_in;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("无需登录即可播放")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        self.bili_account.message.clone()
                    } else {
                        i18n::translate_ui_text("扫码或粘贴 Cookie，可同步收藏夹（可选）")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("扫码登录"),
                    action: (!s2).then_some(UiAction::StartBiliQrLogin),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已同步收藏夹").into_owned()
                    } else {
                        i18n::translate_ui_text("登录后可同步收藏夹，大会员可播放无损和杜比音频")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "登录 B 站",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("扫码登录"),
                    primary_cta_action: (!s2).then_some(UiAction::StartBiliQrLogin),
                    faqs: vec![
                        BackendFaqItem {
                            question: "不登录能否播放？",
                            answer: "可以。登录后可读取收藏夹，大会员可播放无损音频。",
                        },
                        BackendFaqItem {
                            question: "Cookie 需要包含哪些内容？",
                            answer: "需包含 SESSDATA。在浏览器中登录 B 站，按 F12，从网络请求头中复制完整 Cookie。",
                        },
                    ],
                }
            }
            PlaybackBackend::Spotify => {
                let logged_in = self.spotify_account.as_ref().is_some_and(|a| a.logged_in)
                    || self.spotify_status.logged_in;
                let has_tok = !self.settings.spotify_token.trim().is_empty()
                    || self.spotify_status.token_captured
                    || spotify_api::has_saved_session();
                let s1 = self.spotify_status.running || logged_in || has_tok;
                let s2 = logged_in;
                let s3 = logged_in && has_tok;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: if s1 {
                        i18n::translate_ui_text("已就绪").into_owned()
                    } else {
                        i18n::ui_label("登录").into_owned()
                    },
                    status: if s1 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s1).then_some("登录"),
                    action: (!s1).then_some(UiAction::StartSpotifyLogin),
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "登录",
                    detail: if s2 {
                        i18n::translate_ui_text("已连接 Spotify 账号").into_owned()
                    } else {
                        i18n::translate_ui_text("登录 Spotify，或粘贴 sp_dc")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else if s1 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: (!s2).then_some("登录"),
                    action: (!s2).then_some(UiAction::StartSpotifyLogin),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已同步歌单与收藏")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text("登录后点击“同步登录状态”")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else if s2 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: (!s3).then_some("同步登录状态"),
                    action: (!s3).then_some(UiAction::SyncSpotifyToken),
                };
                let completed = usize::from(s1) + usize::from(s2) + usize::from(s3);
                let (cta_lbl, cta_act) = if !s2 {
                    (
                        Some("登录"),
                        Some(UiAction::StartSpotifyLogin),
                    )
                } else if !s3 {
                    (Some("同步登录状态"), Some(UiAction::SyncSpotifyToken))
                } else {
                    (None, None)
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "登录 Spotify",
                    ready: s1 && s2 && s3,
                    completed_steps: completed,
                    steps: [step1, step2, step3],
                    primary_cta_label: cta_lbl,
                    primary_cta_action: cta_act,
                    faqs: vec![
                        BackendFaqItem {
                            question: "登录页面无法打开？",
                            answer: "请确认当前网络可以访问 Spotify。",
                        },
                        BackendFaqItem {
                            question: "Free 与 Premium 有何区别？",
                            answer: "Premium 可点播全部歌曲；Free 可浏览和同步歌单，点播受限。",
                        },
                    ],
                }
            }
            PlaybackBackend::Local => {
                let s1 = true;
                let s2 = !self.settings.local_sources.is_empty();
                let s3 = s2 && !self.local_scanning;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text(
                        "支持本机、SMB、WebDAV 和 Subsonic",
                    )
                    .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "添加音乐",
                    detail: if s2 {
                        let count = self.settings.local_sources.len();
                        i18n::translate_ui_text(&format!("{count} 个音乐位置")).into_owned()
                    } else {
                        i18n::translate_ui_text("选择音乐文件夹或 NAS")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("添加音乐文件夹"),
                    action: (!s2).then_some(UiAction::PickLocalFolder),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::translate_ui_text("已就绪")
                            .into_owned()
                    } else if self.local_scanning {
                        i18n::translate_ui_text("正在扫描…").into_owned()
                    } else {
                        i18n::translate_ui_text(
                            "添加后自动扫描",
                        )
                        .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else if s2 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "设置本地与 NAS",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("添加音乐文件夹"),
                    primary_cta_action: (!s2).then_some(UiAction::PickLocalFolder),
                    faqs: vec![
                        BackendFaqItem {
                            question: "歌词存放在其他文件夹？",
                            answer: "在“资料库”中添加歌词文件夹，歌词按歌名匹配。",
                        },
                        BackendFaqItem {
                            question: "新增的歌曲未显示？",
                            answer: "在“资料库”中重新扫描。",
                        },
                    ],
                }
            }
            PlaybackBackend::CustomSource => {
                let s1 = true;
                let has_any = !self.custom_source_ui.registry.sources.is_empty();
                let active_name = self
                    .custom_source_ui
                    .registry
                    .active_source()
                    .map(|src| src.meta.name.clone());
                let s2 = has_any;
                let s3 = active_name.is_some();
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("已就绪")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "导入 .js 音源",
                    detail: if s2 {
                        format!("已导入 {} 个音源", self.custom_source_ui.registry.sources.len())
                    } else {
                        i18n::translate_ui_text("粘贴 .js 链接或导入文件")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: (!s2).then_some("导入文件"),
                    action: (!s2).then_some(UiAction::CustomSourceImportLocalFile),
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "使用",
                    detail: if let Some(ref name) = active_name {
                        format!("当前音源：{name}")
                    } else {
                        i18n::translate_ui_text("启用音源后可搜索、播放和下载")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else if s2 {
                        OnboardingStepStatus::Active
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "设置自定义音源",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: (!s2).then_some("导入文件"),
                    primary_cta_action: (!s2).then_some(UiAction::CustomSourceImportLocalFile),
                    faqs: vec![
                        BackendFaqItem {
                            question: "支持哪些音源？",
                            answer: "洛雪音源 (LX) 和 MusicFree 的 .js 文件。",
                        },
                        BackendFaqItem {
                            question: "歌曲下载到哪里？",
                            answer: "默认为音乐文件夹中的 AM-Light Downloads，可在“资料库”中更改。",
                        },
                    ],
                }
            }
            PlaybackBackend::ExternalSmtc => {
                let s1 = true;
                let s2 = self.smtc.active && !self.smtc.title.is_empty();
                let s3 = s2;
                let step1 = BackendOnboardingStep {
                    step_num: 1,
                    title: "准备",
                    detail: i18n::translate_ui_text("已启用")
                        .into_owned(),
                    status: OnboardingStepStatus::Completed,
                    action_label: None,
                    action: None,
                };
                let step2 = BackendOnboardingStep {
                    step_num: 2,
                    title: "启动外部播放",
                    detail: if s2 {
                        format!("{} — {}", self.smtc.title, self.smtc.artist)
                    } else {
                        i18n::translate_ui_text("在其他播放器或浏览器中播放音乐")
                            .into_owned()
                    },
                    status: if s2 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Active
                    },
                    action_label: None,
                    action: None,
                };
                let step3 = BackendOnboardingStep {
                    step_num: 3,
                    title: "同步",
                    detail: if s3 {
                        i18n::ui_label("正在同步")
                            .into_owned()
                    } else {
                        i18n::translate_ui_text("播放后自动显示歌曲信息和歌词")
                            .into_owned()
                    },
                    status: if s3 {
                        OnboardingStepStatus::Completed
                    } else {
                        OnboardingStepStatus::Pending
                    },
                    action_label: None,
                    action: None,
                };
                BackendOnboardingPlan {
                    backend: be,
                    headline: "设置外置 SMTC",
                    ready: s1 && s2 && s3,
                    completed_steps: usize::from(s1) + usize::from(s2) + usize::from(s3),
                    steps: [step1, step2, step3],
                    primary_cta_label: None,
                    primary_cta_action: None,
                    faqs: vec![BackendFaqItem {
                        question: "未检测到播放器？",
                        answer: "请确认播放器正在播放，并已开启系统媒体控制 (SMTC)。",
                    }],
                }
            }
        }
    }

    /// Concise live value summary rendered inside each Settings Home category card.
    pub(in crate::app_ui) fn settings_section_summary(&self, sec: SettingsSectionId) -> String {
        match sec {
            SettingsSectionId::General => {
                let language = i18n::translate_ui_text(self.settings.language.autonym());
                let close = match self.settings.close_window_action {
                    CloseWindowAction::Ask => "每次询问",
                    CloseWindowAction::MinimizeToTray => "最小化到托盘",
                    CloseWindowAction::Exit => "直接退出",
                };
                format!("{} · {}", language, i18n::translate_ui_text(close))
            }
            SettingsSectionId::Sources => {
                let (_, status_lbl, _) = self.active_backend_connection_status();
                format!(
                    "{} · {}",
                    i18n::translate_ui_text(self.settings.playback_backend.short_label()),
                    i18n::ui_label(status_lbl)
                )
            }
            SettingsSectionId::Appearance => {
                let mode_zh = match self.settings.theme_mode {
                    AppThemeMode::Dark => "深色",
                    AppThemeMode::Light => "浅色",
                    AppThemeMode::System => "跟随系统",
                };
                let surf_zh = self.settings.effective_surface_style().label();
                format!(
                    "{} · {}",
                    i18n::translate_ui_text(mode_zh),
                    i18n::translate_ui_text(surf_zh)
                )
            }
            SettingsSectionId::Audio => {
                let dev = if self.settings.follow_system_default_output {
                    i18n::translate_ui_text("系统默认").into_owned()
                } else {
                    let pref_id = self.settings.preferred_output_device_id.trim();
                    let found = if !pref_id.is_empty() {
                        self.devices.iter().find(|d| d.id == pref_id)
                    } else {
                        None
                    };
                    if let Some(d) = found {
                        let name = d.name.trim();
                        if name.chars().count() > 14 {
                            let short: String = name.chars().take(13).collect();
                            format!("{short}…")
                        } else if !name.is_empty() {
                            name.to_string()
                        } else {
                            i18n::translate_ui_text("自定义设备").into_owned()
                        }
                    } else {
                        i18n::translate_ui_text("自定义设备").into_owned()
                    }
                };
                if self.settings.playback_backend == PlaybackBackend::AppleMusicNative
                    && self.settings.am_exclusive_enabled
                {
                    format!("{} · {dev}", i18n::translate_ui_text("独占输出"))
                } else if self.is_local_bitperfect_ui_eligible()
                    && self.settings.local_bitperfect_enabled
                {
                    format!("{} · {dev}", i18n::translate_ui_text("无损直通"))
                } else {
                    let q_zh = if !self.audio_prefs.lossless_enabled {
                        "AAC"
                    } else if self.audio_prefs.streaming_audio_quality >= 20 {
                        "Hi-Res"
                    } else {
                        "无损"
                    };
                    format!("{} · {dev}", i18n::translate_ui_text(q_zh))
                }
            }
            SettingsSectionId::Lyrics => {
                let mode_zh = if self.settings.lyrics_auto_emphasis {
                    "自动强调"
                } else {
                    "逐字同步"
                };
                let dl_zh = if self.settings.desktop_lyrics_enabled {
                    "桌面歌词：开"
                } else {
                    "桌面歌词：关"
                };
                format!(
                    "{} · {}",
                    i18n::translate_ui_text(mode_zh),
                    i18n::ui_label(dl_zh)
                )
            }
            SettingsSectionId::Library => {
                let folders = self.settings.local_sources.len();
                if folders == 0 {
                    i18n::ui_label("未添加").into_owned()
                } else {
                    i18n::translate_ui_text(&format!("{folders} 个音乐位置")).into_owned()
                }
            }
            SettingsSectionId::Advanced => {
                i18n::translate_ui_text(match self.settings.perf_policy.mode {
                    PerfPolicyMode::AutoBalanced => "自动均衡",
                    PerfPolicyMode::MaxVisuals => "极致视觉",
                    PerfPolicyMode::PowerSaver => "省电轻量",
                })
                .into_owned()
            }
            SettingsSectionId::About => {
                if let Some(ref rel) = self.latest_release_info {
                    format!(
                        "{} · {} {}",
                        updater::current_display_version(),
                        i18n::translate_ui_text("发现新版本"),
                        rel.tag
                    )
                } else {
                    format!(
                        "AM Light {} · {}",
                        updater::current_display_version(),
                        i18n::translate_ui_text(if self.settings.auto_check_updates {
                            "自动检查更新"
                        } else {
                            "手动检查更新"
                        })
                    )
                }
            }
        }
    }

    /// Level 1 Settings Home: Playback Backend Switcher Card ONLY (no inline sub-page controls).
    pub(in crate::app_ui) fn draw_settings_home_backend_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let active_be = self.settings.playback_backend;
        let active_bid = get_active_playback_backend_id();
        let active_is_plugin = active_bid.is_plugin();
        let plugin_backends = crate::plugins::bridge::list_active_plugin_backends();
        let be_accent = if active_is_plugin {
            plugin_backends
                .iter()
                .find(|(id, _, _, _)| *id == active_bid)
                .map(|(_, _, _, c)| *c)
                .unwrap_or_else(|| active_be.accent_color())
        } else {
            active_be.accent_color()
        };
        let is_light = Theme::is_light();
        let extra_pill_row_h = 38.0f32;
        let card_h = 152.0f32 + extra_pill_row_h;
        let sec_h = 27.0 + card_h + 18.0;
        if settings_widgets::near_view(y, sec_h, view_h) {
            let cy = Self::draw_ipad_section_header(r, cx, y, cw, "音源");
            let card = RectF::new(cx, cy, cw, card_h);
            Self::draw_ipad_card_box(r, card, false);

            // Row 1: Streaming Platforms (5 symmetrical segments)
            let be_row1: [PlaybackBackend; 5] = [
                PlaybackBackend::AppleMusicNative,
                PlaybackBackend::AppleMusicWeb,
                PlaybackBackend::NetEase,
                PlaybackBackend::QQMusic,
                PlaybackBackend::KuGou,
            ];
            let row1_items: [(&str, bool, UiAction); 5] = std::array::from_fn(|i| {
                let be = be_row1[i];
                (
                    be.short_label(),
                    !active_is_plugin && active_be == be,
                    UiAction::SetPlaybackBackend(be),
                )
            });

            // Row 2: Local & NAS / Bilibili Audio / Spotify / Custom Source / External SMTC
            let be_row2: [PlaybackBackend; 5] = [
                PlaybackBackend::Local,
                PlaybackBackend::Bilibili,
                PlaybackBackend::Spotify,
                PlaybackBackend::CustomSource,
                PlaybackBackend::ExternalSmtc,
            ];
            let row2_items: [(&str, bool, UiAction); 5] = std::array::from_fn(|i| {
                let be = be_row2[i];
                (
                    be.short_label(),
                    !active_is_plugin && active_be == be,
                    UiAction::SetPlaybackBackend(be),
                )
            });
            // Both lines in the size that suits the longest name.
            let room = (cw - 32.0 - 6.0) / 5.0 - 6.0;
            let size = be_row1.iter().chain(&be_row2).fold(11.8, |size, be| {
                Self::fitting_size(r, &i18n::ui_label(be.short_label()), size, 600, room, 8.8)
            });
            for (dy, items) in [(10.0, row1_items), (52.0, row2_items)] {
                let rect = RectF::new(cx + 16.0, cy + dy, cw - 32.0, 36.0);
                self.draw_ipad_segmented(r, rect, items, size, false);
            }

            {
                let mut px = cx + 16.0;
                let py = cy + 96.0;
                let max_x = cx + cw - 16.0;
                let pod_lbl = i18n::ui_label(PlaybackBackend::ApplePodcasts.short_label());
                let pod_tw = r.measure_single_line_text_width(&pod_lbl, 11.8, 550).ceil();
                let pod_pw = (pod_tw + 26.0).clamp(88.0, 180.0).min(max_x - px);
                let pod_r = RectF::new(px, py, pod_pw, 30.0);
                let pod_sel = !active_is_plugin && active_be == PlaybackBackend::ApplePodcasts;
                self.draw_ipad_pill_btn(
                    r,
                    pod_r,
                    PlaybackBackend::ApplePodcasts.short_label(),
                    pod_sel.then_some(PlaybackBackend::ApplePodcasts.accent_color()),
                    false,
                    Some(UiAction::SetPlaybackBackend(PlaybackBackend::ApplePodcasts)),
                );
                px += pod_r.w + 8.0;
                for (bid, _pid, name, accent) in &plugin_backends {
                    let tw = r.measure_single_line_text_width(name, 11.8, 550).ceil();
                    let pw = (tw + 26.0).clamp(72.0, 180.0);
                    if px + pw > max_x && px > cx + 16.0 {
                        break;
                    }
                    let pill_r = RectF::new(px, py, pw.min(max_x - px), 30.0);
                    let selected = *bid == active_bid;
                    self.draw_ipad_pill_btn(
                        r,
                        pill_r,
                        name,
                        selected.then_some(*accent),
                        false,
                        Some(UiAction::SelectPluginBackend(*bid)),
                    );
                    px += pill_r.w + 8.0;
                }
            }

            Self::draw_ipad_divider(r, cx, cw, cy + 98.0 + extra_pill_row_h);

            // Row 3: Live active backend connection status pill + one-click jump into Sources sub-page
            let (ready, status_lbl, detail) = self.active_backend_connection_status();
            let row_y = cy + 98.0 + extra_pill_row_h;
            let row_h = 54.0;

            let badge_txt = i18n::ui_label(status_lbl);
            let badge_text_w = r.measure_single_line_text_width(&badge_txt, 11.2, 600);
            let badge_w = (badge_text_w + 26.0).max(62.0);
            let badge_r = RectF::new(cx + 18.0, row_y + (row_h - 24.0) * 0.5, badge_w, 24.0);
            let (dot_col, pill_bg, pill_border, pill_fg) = if ready {
                (
                    Theme::signal_green(),
                    Theme::signal_green().with_alpha(if is_light { 0.12 } else { 0.18 }),
                    Theme::signal_green().with_alpha(if is_light { 0.30 } else { 0.42 }),
                    if is_light {
                        Color::rgb(21, 128, 61)
                    } else {
                        Color::rgb(134, 239, 172)
                    },
                )
            } else {
                (
                    Theme::signal_amber(),
                    Theme::signal_amber().with_alpha(if is_light { 0.13 } else { 0.18 }),
                    Theme::signal_amber().with_alpha(if is_light { 0.34 } else { 0.44 }),
                    if is_light {
                        Color::rgb(161, 98, 7)
                    } else {
                        Color::rgb(253, 224, 71)
                    },
                )
            };
            r.fill_rounded_rect(badge_r, 12.0, pill_bg);
            r.stroke_rounded_rect(badge_r, 12.0, pill_border, 1.0);
            r.fill_circle(badge_r.x + 11.0, badge_r.center_y(), 3.2, dot_col);
            r.draw_text(
                &i18n::ui_label(status_lbl),
                RectF::new(badge_r.x + 18.0, badge_r.y, badge_r.w - 22.0, badge_r.h),
                11.2,
                600,
                pill_fg,
                TextAlign::Left,
                true,
                false,
            );

            let detail_x = badge_r.right() + 10.0;
            let detail_w = if self.settings_window_view {
                (cx + cw - detail_x - 18.0).max(80.0)
            } else {
                let cta_lbl = if ready {
                    "账号"
                } else {
                    "登录"
                };
                let cta_w = if ready { 96.0f32 } else { 112.0f32 };
                let cta_r = RectF::new(
                    cx + cw - 18.0 - cta_w,
                    row_y + (row_h - 30.0) * 0.5,
                    cta_w,
                    30.0,
                );
                self.draw_ipad_pill_btn(
                    r,
                    cta_r,
                    cta_lbl,
                    (!ready).then_some(be_accent),
                    false,
                    Some(UiAction::SettingsJumpSection(SettingsSectionId::Sources)),
                );
                (cta_r.x - 10.0 - detail_x).max(80.0)
            };
            r.draw_text(
                &detail,
                RectF::new(detail_x, row_y, detail_w, row_h),
                12.4,
                400,
                if is_light {
                    Theme::text_secondary()
                } else {
                    Color::rgba(255, 255, 255, 0.68)
                },
                TextAlign::Left,
                true,
                false,
            );
        }
        y + sec_h
    }

    /// Level 1 Settings Home: 2-Column Bento Grid of Category Cards covering every settings domain.
    pub(in crate::app_ui) fn draw_settings_home_category_grid(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let cy = Self::draw_ipad_section_header(r, cx, y, cw, "设置分类");
        let (rects, grid_h) = SettingsNavState::compute_category_grid_layout(cx, cy, cw);
        self.settings_nav.sync_category_grid_layout(rects, grid_h);

        let guard_y = self.settings_top_guard_y();
        let is_light = Theme::is_light();
        let allow_shadow = is_light && self.surface_style() != UiSurfaceStyle::FrostedGlass;
        let (backend_ready, _, _) = self.active_backend_connection_status();

        for sec in SettingsSectionId::ALL {
            let card = rects[sec.index()];
            if card.bottom() < -40.0 || card.y > view_h + 40.0 {
                continue;
            }
            let hov =
                self.mouse_pos.1 >= guard_y && card.contains(self.mouse_pos.0, self.mouse_pos.1);
            let pressed = hov && self.mouse_down;
            let key = fnv1a_hover_key("settings_cat", sec.full_title());
            let hov_t = self.eval_hover_alpha(key, hov);

            if allow_shadow {
                r.draw_light_ambient_shadow(
                    card,
                    SETTINGS_HOME_CARD_RADIUS,
                    0.0,
                    0.0,
                    0.58 + 0.18 * hov_t,
                );
            }

            let base_fill = Theme::card_surface();
            let hover_fill = if is_light {
                if pressed {
                    Color::rgba(235, 239, 246, 0.98)
                } else {
                    Color::rgba(255, 255, 255, 1.0)
                }
            } else if pressed {
                Color::rgba(46, 46, 54, 0.96)
            } else {
                Color::rgba(38, 38, 45, 0.94)
            };
            let fill = if pressed {
                hover_fill
            } else {
                base_fill.lerp(hover_fill, hov_t)
            };
            r.fill_rounded_rect(card, SETTINGS_HOME_CARD_RADIUS, fill);
            if !is_light {
                let rim = Theme::card_border().lerp(Theme::ink(0.18), hov_t);
                r.stroke_rounded_rect_inset(card, SETTINGS_HOME_CARD_RADIUS, rim, 1.0);
            }

            // Left tinted squircle icon chip
            let chip_sz = 38.0f32;
            let chip = RectF::new(
                card.x + 15.0,
                card.center_y() - chip_sz * 0.5,
                chip_sz,
                chip_sz,
            );
            let accent = sec.badge_accent(is_light);
            r.fill_rounded_rect(
                chip,
                11.0,
                accent.with_alpha(if is_light {
                    0.11 + 0.05 * hov_t
                } else {
                    0.16 + 0.06 * hov_t
                }),
            );
            let icon_sz = 17.5f32;
            r.draw_icon(
                sec.icon(),
                RectF::new(
                    chip.center_x() - icon_sz * 0.5,
                    chip.center_y() - icon_sz * 0.5,
                    icon_sz,
                    icon_sz,
                ),
                accent,
            );

            // Title + concise live value summary
            let tx = chip.right() + 13.0;
            let right_reserve = 32.0;
            let tw = (card.right() - right_reserve - tx).max(40.0);
            r.draw_text(
                &sec.title_text(),
                RectF::new(tx, card.center_y() - 19.0, tw, 20.0),
                14.5,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let sub = self.settings_section_summary(sec);
            let sub_col = if sec == SettingsSectionId::About && self.latest_release_info.is_some()
            {
                Theme::signal_green()
            } else if is_light {
                Theme::text_secondary()
            } else {
                Color::rgba(255, 255, 255, 0.62)
            };
            r.draw_text(
                &sub,
                RectF::new(tx, card.center_y() + 2.0, tw, 17.0),
                11.8,
                400,
                sub_col,
                TextAlign::Left,
                true,
                false,
            );

            // Subtle amber dot indicator on Sources when active backend needs setup
            if sec == SettingsSectionId::Sources && !backend_ready {
                r.fill_circle(
                    card.right() - 34.0,
                    card.center_y(),
                    3.6,
                    Theme::signal_amber(),
                );
            }

            // Right chevron
            r.draw_icon(
                SfIcon::ChevronRight,
                RectF::new(card.right() - 24.0, card.center_y() - 6.5, 13.0, 13.0),
                Theme::ink(0.32 + 0.34 * hov_t),
            );

            self.hit_regions.push(HitRegion {
                rect: card,
                action: UiAction::SettingsJumpSection(sec),
            });
        }

        cy + grid_h
    }

    pub(in crate::app_ui) fn settings_back_pill_width(r: &mut D2DRenderer, back_txt: &str) -> f32 {
        (r.measure_single_line_text_width(back_txt, 13.2, 600) + 36.0).clamp(74.0, 220.0)
    }

    /// Back control of a settings page. Returns its right edge.
    pub(in crate::app_ui) fn draw_settings_back_pill(
        &mut self,
        r: &mut D2DRenderer,
        x: f32,
        mid_y: f32,
        back_txt: &str,
        action: UiAction,
    ) -> f32 {
        let is_light = Theme::is_light();
        let back_w = Self::settings_back_pill_width(r, back_txt);
        let back_r = RectF::new(x, mid_y - 16.0, back_w, 32.0);
        let hov = (self.settings_window_view || self.mouse_pos.1 >= self.settings_top_guard_y())
            && back_r.contains(self.mouse_pos.0, self.mouse_pos.1);
        let pressed = hov && self.mouse_down;
        let hov_t = self.eval_hover_alpha(fnv1a_hover_key("settings_back", "root"), hov);
        let pill_bg = if is_light {
            if pressed {
                Color::rgba(226, 232, 240, 0.96)
            } else {
                Color::rgba(238, 242, 247, 0.92).lerp(Color::rgb(255, 255, 255), hov_t)
            }
        } else if pressed {
            Color::rgba(255, 255, 255, 0.16)
        } else {
            Color::rgba(255, 255, 255, 0.08 + 0.06 * hov_t)
        };
        r.fill_rounded_rect(back_r, 16.0, pill_bg);
        if !is_light {
            r.stroke_rounded_rect_inset(
                back_r,
                16.0,
                Color::rgba(255, 255, 255, 0.12 + 0.08 * hov_t),
                1.0,
            );
        }
        r.draw_icon(
            SfIcon::ChevronLeft,
            RectF::new(back_r.x + 10.0, back_r.center_y() - 6.0, 12.0, 12.0),
            Theme::text_primary(),
        );
        r.draw_text_raw(
            back_txt,
            RectF::new(back_r.x + 25.0, back_r.y, back_r.w - 31.0, back_r.h),
            13.2,
            600,
            Theme::text_primary(),
            TextAlign::Left,
            true,
            false,
        );
        self.hit_regions.push(HitRegion {
            rect: back_r,
            action,
        });
        back_r.right()
    }

    /// Header of a page on the Settings route: a pill that goes back one level + category icon & bold title.
    pub(in crate::app_ui) fn draw_settings_subpage_header(
        &mut self,
        r: &mut D2DRenderer,
        subpage: SettingsSectionId,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let sec_h = SETTINGS_SUBPAGE_HEADER_H + 10.0;
        if y + sec_h >= -40.0 && y <= view_h + 40.0 {
            let is_light = Theme::is_light();

            let detail = self.settings_nav.active_detail;
            let (back_txt, back_action) = if detail.is_some() {
                (subpage.title_text(), UiAction::CloseSettingsDetail)
            } else {
                (
                    i18n::translate_ui_text("设置"),
                    UiAction::SettingsNavigateRoot,
                )
            };
            let mid_y = y + SETTINGS_SUBPAGE_HEADER_H * 0.5;
            let back_right = self.draw_settings_back_pill(r, cx, mid_y, &back_txt, back_action);

            // Small tinted icon chip + sub-page title
            let chip_sz = 28.0f32;
            let chip = RectF::new(
                back_right + 14.0,
                y + (SETTINGS_SUBPAGE_HEADER_H - chip_sz) * 0.5,
                chip_sz,
                chip_sz,
            );
            let accent = subpage.badge_accent(is_light);
            r.fill_rounded_rect(
                chip,
                8.5,
                accent.with_alpha(if is_light { 0.12 } else { 0.18 }),
            );
            r.draw_icon(
                subpage.icon(),
                RectF::new(chip.center_x() - 7.5, chip.center_y() - 7.5, 15.0, 15.0),
                accent,
            );

            let title_x = chip.right() + 10.0;
            let title_w = (cx + cw - title_x).max(80.0);
            r.draw_text(
                &detail.map_or_else(|| subpage.title_text(), |page| page.title_text()),
                RectF::new(title_x, y, title_w, SETTINGS_SUBPAGE_HEADER_H),
                19.5,
                700,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
        }
        y + sec_h
    }

    /// Unified 3-step visual Login & Setup Onboarding Guide card rendered at top of `Sources` sub-page.
    pub(in crate::app_ui) fn draw_backend_onboarding_guide_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let plan = self.build_backend_onboarding_plan();
        let is_light = Theme::is_light();
        let accent = plan.backend.accent_color();

        let header_h = 44.0f32;
        let stepper_h = 74.0f32;
        let callout_h = 66.0f32;
        let card_h = header_h + stepper_h + callout_h;
        let sec_h = card_h + 18.0;

        if settings_widgets::near_view(y, sec_h, view_h) {
            let card = RectF::new(cx, y, cw, card_h);
            Self::draw_ipad_card_box(r, card, false);
            let mut py = y;

            r.draw_text(
                &i18n::ui_label(plan.headline),
                RectF::new(cx + 18.0, py, (cw - 170.0).max(120.0), header_h),
                14.5,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            let prog_txt = format!(
                "{} {}/3",
                i18n::ui_label("进度"),
                plan.completed_steps
            );
            let prog_tw = r.measure_single_line_text_width(&prog_txt, 11.2, 600);
            let prog_w = (prog_tw + 20.0).clamp(70.0, 148.0);
            let prog_r = RectF::new(
                cx + cw - 18.0 - prog_w,
                py + (header_h - 24.0) * 0.5,
                prog_w,
                24.0,
            );
            let p_bg = accent.with_alpha(if is_light { 0.12 } else { 0.20 });
            let p_fg = if is_light { accent } else { Theme::text_primary() };
            r.fill_rounded_rect(prog_r, 12.0, p_bg);
            r.draw_text(
                &prog_txt,
                prog_r,
                11.2,
                600,
                p_fg,
                TextAlign::Center,
                true,
                false,
            );
            py += header_h;
            Self::draw_ipad_divider(r, cx, cw, py);

            let step_cy = py + 24.0;
            let node_r = 12.0f32;
            let col_w = (cw - 36.0) / 3.0;
            let centers = [
                cx + 18.0 + col_w * 0.5,
                cx + 18.0 + col_w * 1.5,
                cx + 18.0 + col_w * 2.5,
            ];

            // Connecting progress lines
            for i in 0..2 {
                let x0 = centers[i] + node_r + 6.0;
                let x1 = centers[i + 1] - node_r - 6.0;
                if x1 > x0 {
                    let line_col = if plan.steps[i].status == OnboardingStepStatus::Completed {
                        Theme::signal_green().with_alpha(0.65)
                    } else {
                        Theme::ink(0.14)
                    };
                    r.draw_line(x0, step_cy, x1, step_cy, line_col, 2.0);
                }
            }

            for (i, step) in plan.steps.iter().enumerate() {
                let ncx = centers[i];
                match step.status {
                    OnboardingStepStatus::Completed => {
                        r.fill_circle(ncx, step_cy, node_r, Theme::signal_green());
                        r.draw_icon(
                            SfIcon::Check,
                            RectF::new(ncx - 6.0, step_cy - 6.0, 12.0, 12.0),
                            Color::rgb(255, 255, 255),
                        );
                    }
                    OnboardingStepStatus::Active => {
                        r.fill_circle(
                            ncx,
                            step_cy,
                            node_r,
                            accent.with_alpha(if is_light { 0.14 } else { 0.24 }),
                        );
                        r.stroke_circle(ncx, step_cy, node_r, accent, 1.8);
                        r.draw_mono_text(
                            &step.step_num.to_string(),
                            RectF::new(ncx - node_r, step_cy - node_r, node_r * 2.0, node_r * 2.0),
                            12.0,
                            700,
                            if is_light {
                                accent
                            } else {
                                Color::rgb(255, 255, 255)
                            },
                            TextAlign::Center,
                            true,
                        );
                    }
                    OnboardingStepStatus::Pending => {
                        r.fill_circle(ncx, step_cy, node_r, Theme::control_fill());
                        r.stroke_circle(ncx, step_cy, node_r, Theme::ink(0.16), 1.0);
                        r.draw_mono_text(
                            &step.step_num.to_string(),
                            RectF::new(ncx - node_r, step_cy - node_r, node_r * 2.0, node_r * 2.0),
                            11.8,
                            500,
                            Theme::text_muted(),
                            TextAlign::Center,
                            true,
                        );
                    }
                }
                let lbl_col = match step.status {
                    OnboardingStepStatus::Completed => Theme::text_primary(),
                    OnboardingStepStatus::Active => Theme::text_primary(),
                    OnboardingStepStatus::Pending => Theme::text_muted(),
                };
                r.draw_text(
                    &i18n::ui_label(step.title),
                    RectF::new(ncx - col_w * 0.48, step_cy + node_r + 7.0, col_w * 0.96, 18.0),
                    12.0,
                    if step.status == OnboardingStepStatus::Active {
                        600
                    } else {
                        500
                    },
                    lbl_col,
                    TextAlign::Center,
                    true,
                    false,
                );
            }
            py += stepper_h;

            let active_step = plan
                .steps
                .iter()
                .find(|s| s.status == OnboardingStepStatus::Active)
                .unwrap_or(&plan.steps[1]);
            let box_r = RectF::new(cx + 16.0, py + 2.0, cw - 32.0, 54.0);
            r.fill_rounded_rect(
                box_r,
                11.0,
                if is_light {
                    Color::rgba(238, 242, 247, 0.72)
                } else {
                    Color::rgba(255, 255, 255, 0.05)
                },
            );
            r.stroke_rounded_rect(box_r, 11.0, accent.with_alpha(0.28), 1.0);

            let cta_w = if let Some(lbl) = plan.primary_cta_label {
                let tw = r.measure_single_line_text_width(&i18n::ui_label(lbl), 12.0, 600);
                (tw + 28.0).clamp(92.0, 168.0)
            } else {
                0.0
            };
            if let (Some(lbl), Some(act)) = (plan.primary_cta_label, plan.primary_cta_action.clone()) {
                let cta_r = RectF::new(
                    box_r.right() - 12.0 - cta_w,
                    box_r.center_y() - 15.0,
                    cta_w,
                    30.0,
                );
                self.draw_ipad_pill_btn(r, cta_r, lbl, Some(accent), false, Some(act));
            }
            let text_right = if cta_w > 0.0 {
                box_r.right() - 22.0 - cta_w
            } else {
                box_r.right() - 14.0
            };
            let tx = box_r.x + 14.0;
            let tw = (text_right - tx).max(100.0);
            let step_heading = format!(
                "{} {}. {}",
                i18n::translate_ui_text("当前步骤"),
                active_step.step_num,
                i18n::ui_label(active_step.title)
            );
            r.draw_text(
                &step_heading,
                RectF::new(tx, box_r.y + 7.0, tw, 18.0),
                12.6,
                600,
                Theme::text_primary(),
                TextAlign::Left,
                true,
                false,
            );
            r.draw_text(
                &active_step.detail,
                RectF::new(tx, box_r.y + 26.0, tw, 24.0),
                11.6,
                400,
                Theme::text_secondary(),
                TextAlign::Left,
                true,
                false,
            );
        }
        y + sec_h
    }

    /// Answers for a source that is not set up yet.
    pub(in crate::app_ui) fn draw_backend_faq_card(
        &mut self,
        r: &mut D2DRenderer,
        cx: f32,
        y: f32,
        cw: f32,
        view_h: f32,
    ) -> f32 {
        let faqs = self.build_backend_onboarding_plan().faqs;
        if faqs.is_empty() {
            return y;
        }
        let card_h = faqs.len() as f32 * 62.0;
        let sec_h = 27.0 + card_h + 22.0;
        if settings_widgets::near_view(y, sec_h, view_h) {
            let mut py = Self::draw_ipad_section_header(r, cx, y, cw, "常见问题");
            Self::draw_ipad_card_box(r, RectF::new(cx, py, cw, card_h), false);
            for (i, faq) in faqs.iter().enumerate() {
                if i > 0 {
                    Self::draw_ipad_divider(r, cx, cw, py);
                }
                r.draw_text(
                    faq.question,
                    RectF::new(cx + 18.0, py + 7.0, cw - 36.0, 19.0),
                    12.6,
                    600,
                    Theme::text_primary(),
                    TextAlign::Left,
                    true,
                    false,
                );
                r.draw_text(
                    faq.answer,
                    RectF::new(cx + 18.0, py + 27.0, cw - 36.0, 32.0),
                    11.5,
                    400,
                    Theme::text_secondary(),
                    TextAlign::Left,
                    false,
                    true,
                );
                py += 62.0;
            }
        }
        y + sec_h
    }
}

impl AppUi {
    /// Loads what a settings page shows, before it is drawn for the first time.
    pub(in crate::app_ui) fn prepare_settings_page(
        &mut self,
        section: SettingsSectionId,
        detail: Option<SettingsDetailPage>,
    ) {
        match (section, detail) {
            (SettingsSectionId::Appearance | SettingsSectionId::Lyrics, _)
            | (_, Some(SettingsDetailPage::Plugins)) => self.ensure_plugins_loaded(),
            (SettingsSectionId::Advanced, _) => {
                self.ensure_plugins_loaded();
                self.request_cache_stats_refresh(false);
            }
            (SettingsSectionId::About, _) => self.request_supporters_refresh(false),
            _ => {}
        }
    }

    /// The question to ask before a settings action that removes something, or `None` if there is
    /// nothing to remove.
    pub(in crate::app_ui) fn settings_confirm_prompt(
        &self,
        action: &UiAction,
    ) -> Option<ConfirmPrompt> {
        const SIGN_OUT: &str = "登录信息将从本机删除。";
        let prompt = |title, subject: String, note, confirm_label| {
            Some(ConfirmPrompt {
                title,
                subject,
                note,
                confirm_label,
                destructive: true,
                action: ConfirmAction::Run(Box::new(action.clone())),
            })
        };
        let sign_out = |name: &str| prompt("退出登录？", name.to_string(), SIGN_OUT, "退出登录");
        match action {
            UiAction::ClearNetEaseAuth => sign_out(&self.netease_account.nickname),
            UiAction::ClearQQAuth => sign_out(&self.qq_account.nickname),
            UiAction::ClearKuGouAuth => sign_out(&self.kugou_account.nickname),
            UiAction::ClearBiliAuth => sign_out(&self.bili_account.nickname),
            UiAction::LogoutSpotify => sign_out(&self.settings.spotify_display_name),
            UiAction::ClearUserToken => prompt(
                "清除个人资料库授权？",
                String::new(),
                "播放列表与收藏将停止同步。",
                "清除",
            ),
            UiAction::RemoveContainerFromLibrary { kind, id, title } => {
                if kind == "ne-playlist" && self.is_owned_netease_playlist(id) {
                    prompt(
                        "删除歌单？",
                        title.clone(),
                        "此操作将从网易云音乐删除该自建歌单。",
                        "删除",
                    )
                } else {
                    prompt(
                        "从资料库移除？",
                        title.clone(),
                        "将从当前平台的资料库或收藏中移除。",
                        "移除",
                    )
                }
            }
            UiAction::RemoveLocalSource(id) => {
                let source = self.settings.local_sources.iter().find(|s| s.id == *id)?;
                let (title, note) = if source.kind == LocalSourceKind::LocalFolder {
                    (
                        "移除此音乐文件夹？",
                        "仅从资料库中移除，不会删除磁盘上的文件。",
                    )
                } else {
                    (
                        "移除此网络位置？",
                        "仅从资料库中移除，不会删除服务器上的文件。",
                    )
                };
                prompt(title, source.name.clone(), note, "移除")
            }
            UiAction::RemoveLyricsLibraryDir(dir) => prompt(
                "移除此歌词文件夹？",
                dir.clone(),
                "仅从资料库中移除，不会删除磁盘上的文件。",
                "移除",
            ),
            UiAction::CustomSourceDelete(id) => {
                let sources = &self.custom_source_ui.registry.sources;
                let source = sources.iter().find(|s| s.id == *id)?;
                prompt(
                    "删除此音源？",
                    source.meta.name.clone(),
                    "导入的脚本文件将被删除。",
                    "删除",
                )
            }
            UiAction::PluginRemove(id) => {
                let plugin = self.plugins_ui.plugins.iter().find(|p| p.id == *id)?;
                prompt(
                    "移除此插件？",
                    plugin.name.clone(),
                    "插件文件将从磁盘中删除。",
                    "移除",
                )
            }
            UiAction::LayoutResetDefault if self.ui_layout.path().is_some_and(|p| p.exists()) => {
                prompt(
                    "恢复默认布局？",
                    String::new(),
                    "layout.json 将被删除。",
                    "恢复默认",
                )
            }
            UiAction::ClearPlatformCache("all") => prompt(
                "清空全部缓存？",
                String::new(),
                "不会删除登录信息和已下载的歌曲。",
                "清空",
            ),
            _ => None,
        }
    }
}
