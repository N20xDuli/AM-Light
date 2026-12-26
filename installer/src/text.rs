//! Interface text of the installer in the app's five languages.

use super::{json_read_top_level_string, settings_json_paths};
use std::sync::OnceLock;

#[link(name = "kernel32")]
extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    ZhCn,
    ZhTw,
    En,
    Ja,
    Ko,
}

impl Lang {
    pub const ALL: [Self; 5] = [Self::ZhCn, Self::ZhTw, Self::En, Self::Ja, Self::Ko];

    /// Same mapping as the app's `i18n::map_win32_langid`.
    pub fn from_langid(id: u16) -> Self {
        match (id & 0x03FF, (id >> 10) & 0x3F) {
            (0x04, 0x01 | 0x03 | 0x05) => Self::ZhTw,
            (0x04, _) => Self::ZhCn,
            (0x11, _) => Self::Ja,
            (0x12, _) => Self::Ko,
            _ => Self::En,
        }
    }

    /// The `language` value of the app's settings file; `None` for "Auto".
    pub fn from_setting(name: &str) -> Option<Self> {
        match name {
            "ZhCn" => Some(Self::ZhCn),
            "ZhTw" => Some(Self::ZhTw),
            "En" => Some(Self::En),
            "Ja" => Some(Self::Ja),
            "Ko" => Some(Self::Ko),
            _ => None,
        }
    }

    /// Interface font with the right glyph shapes for the language.
    pub fn font_face(self) -> &'static str {
        match self {
            Self::ZhCn => "Microsoft YaHei UI",
            Self::ZhTw => "Microsoft JhengHei UI",
            Self::En => "Segoe UI",
            Self::Ja => "Yu Gothic UI",
            Self::Ko => "Malgun Gothic",
        }
    }

    /// Picks from `[简体, 繁體, English, 日本語, 한국어]`.
    pub fn pick(self, s: [&'static str; 5]) -> &'static str {
        s[self as usize]
    }
}

/// The language chosen in an installed AM Light, otherwise the display language of Windows.
pub fn ui_lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(|| {
        settings_json_paths()
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .find_map(|txt| json_read_top_level_string(&txt, "language"))
            .and_then(|name| Lang::from_setting(&name))
            .unwrap_or_else(|| Lang::from_langid(unsafe { GetUserDefaultUILanguage() }))
    })
}

/// [`Lang::pick`] in the interface language.
pub fn tr(s: [&'static str; 5]) -> &'static str {
    ui_lang().pick(s)
}

pub const WINDOW_TITLE: [&str; 5] = [
    "AM Light 安装程序",
    "AM Light 安裝程式",
    "AM Light Setup",
    "AM Light セットアップ",
    "AM Light 설치",
];
pub const TAGLINE: [&str; 5] = [
    "原生 Direct2D Apple Music 桌面客户端",
    "原生 Direct2D Apple Music 桌面用戶端",
    "Native Direct2D client for Apple Music",
    "ネイティブ Direct2D 製 Apple Music クライアント",
    "네이티브 Direct2D Apple Music 클라이언트",
];
pub const INSTALL_DIR: [&str; 5] = ["安装位置", "安裝位置", "Install location", "インストール先", "설치 위치"];
pub const BROWSE: [&str; 5] = ["浏览…", "瀏覽…", "Browse…", "参照…", "찾아보기…"];
pub const PICK_DIR: [&str; 5] = [
    "选择 AM Light 的安装位置",
    "選擇 AM Light 的安裝位置",
    "Choose where to install AM Light",
    "AM Light のインストール先を選択",
    "AM Light 설치 위치 선택",
];
pub const DESKTOP_SHORTCUT: [&str; 5] = [
    "创建桌面快捷方式",
    "建立桌面捷徑",
    "Create a desktop shortcut",
    "デスクトップにショートカットを作成",
    "바탕 화면 바로 가기 만들기",
];
pub const START_MENU_SHORTCUT: [&str; 5] = [
    "创建开始菜单快捷方式",
    "建立開始功能表捷徑",
    "Add to the Start menu",
    "スタートメニューに追加",
    "시작 메뉴에 추가",
];
pub const LAUNCH_AFTER: [&str; 5] = [
    "安装完成后打开 AM Light",
    "安裝完成後開啟 AM Light",
    "Open AM Light when finished",
    "完了後に AM Light を開く",
    "설치 후 AM Light 열기",
];
pub const AUTO_UPDATE: [&str; 5] = [
    "自动下载更新，并在下次启动时安装",
    "自動下載更新，並在下次啟動時安裝",
    "Download updates automatically and install them at the next start",
    "アップデートを自動でダウンロードし、次回起動時にインストール",
    "업데이트를 자동으로 다운로드하고 다음 실행 시 설치",
];
pub const READY: [&str; 5] = [
    "安装到当前用户的目录，不需要管理员权限。",
    "安裝到目前使用者的目錄，不需要系統管理員權限。",
    "Installs for the current user. No administrator rights needed.",
    "現在のユーザー用にインストールします。管理者権限は不要です。",
    "현재 사용자용으로 설치합니다. 관리자 권한이 필요하지 않습니다.",
];
/// Shown instead of `READY` for a folder such as Program Files.
pub const READY_ADMIN: [&str; 5] = [
    "安装到此文件夹需要管理员权限。",
    "安裝到此資料夾需要系統管理員權限。",
    "Administrator rights are needed to install in this folder.",
    "このフォルダへのインストールには管理者権限が必要です。",
    "이 폴더에 설치하려면 관리자 권한이 필요합니다.",
];
pub const INSTALLING: [&str; 5] = ["正在安装…", "正在安裝…", "Installing…", "インストール中…", "설치 중…"];
pub const INSTALLED: [&str; 5] = ["安装完成", "安裝完成", "Installed", "インストール完了", "설치 완료"];
/// Followed by the folder on the next line.
pub const INSTALLED_AT: [&str; 5] = [
    "已安装到：",
    "已安裝到：",
    "Installed in:",
    "インストール先:",
    "설치 위치:",
];
pub const INSTALL: [&str; 5] = ["安装", "安裝", "Install", "インストール", "설치"];
pub const CANCEL: [&str; 5] = ["取消", "取消", "Cancel", "キャンセル", "취소"];
pub const INSTALL_FAILED: [&str; 5] = [
    "安装失败",
    "安裝失敗",
    "Installation failed",
    "インストールできませんでした",
    "설치하지 못했습니다",
];
pub const LAUNCH_FAILED: [&str; 5] = [
    "无法打开 AM Light",
    "無法開啟 AM Light",
    "AM Light could not be opened",
    "AM Light を開けませんでした",
    "AM Light를 열 수 없습니다",
];
pub const NEED_FULL_PATH: [&str; 5] = [
    "请输入完整路径，例如 D:\\Apps\\AM-Light",
    "請輸入完整路徑，例如 D:\\Apps\\AM-Light",
    "Enter a full path, such as D:\\Apps\\AM-Light",
    "D:\\Apps\\AM-Light のように完全なパスを入力してください",
    "D:\\Apps\\AM-Light처럼 전체 경로를 입력하세요",
];
pub const OPEN_STORE: [&str; 5] = [
    "打开 Microsoft Store",
    "開啟 Microsoft Store",
    "Open Microsoft Store",
    "Microsoft Store を開く",
    "Microsoft Store 열기",
];
pub const AM_MISSING: [&str; 5] = [
    "未检测到 Apple Music。用它播放时需要 Microsoft Store 中的 1.1792 或更高版本，也可以稍后再装。",
    "未偵測到 Apple Music。用它播放時需要 Microsoft Store 中的 1.1792 或更新版本，也可以稍後再裝。",
    "Apple Music was not found. Playing through it needs version 1.1792 or later from the Microsoft Store. You can also install it later.",
    "Apple Music が見つかりません。Apple Music で再生するには Microsoft Store のバージョン 1.1792 以降が必要です。後からでもインストールできます。",
    "Apple Music을 찾을 수 없습니다. Apple Music으로 재생하려면 Microsoft Store의 1.1792 이상 버전이 필요합니다. 나중에 설치해도 됩니다.",
];
/// Follows the installed version number.
pub const AM_OLD: [&str; 5] = [
    "已安装旧版 Apple Music（{}）。仍可使用，建议从 Microsoft Store 更新到 1.1792 或更高版本。",
    "已安裝舊版 Apple Music（{}）。仍可使用，建議從 Microsoft Store 更新到 1.1792 或更新版本。",
    "An older Apple Music ({}) is installed. It still works, but updating to 1.1792 or later from the Microsoft Store is recommended.",
    "古いバージョンの Apple Music（{}）がインストールされています。使用できますが、Microsoft Store で 1.1792 以降へのアップデートをおすすめします。",
    "이전 버전의 Apple Music({})이 설치되어 있습니다. 사용할 수 있지만 Microsoft Store에서 1.1792 이상으로 업데이트하는 것이 좋습니다.",
];
pub const UNINSTALL: [&str; 5] = ["卸载", "解除安裝", "Uninstall", "アンインストール", "제거"];
pub const UNINSTALL_TITLE: [&str; 5] = [
    "卸载 AM Light",
    "解除安裝 AM Light",
    "Uninstall AM Light",
    "AM Light のアンインストール",
    "AM Light 제거",
];
pub const UNINSTALL_QUESTION: [&str; 5] = [
    "要卸载 AM Light 吗？",
    "要解除安裝 AM Light 嗎？",
    "Uninstall AM Light?",
    "AM Light をアンインストールしますか？",
    "AM Light를 제거할까요?",
];
pub const DELETE_DATA: [&str; 5] = [
    "同时删除设置、登录信息、本地歌单、导入的歌词与缓存",
    "同時刪除設定、登入資訊、本機播放列表、匯入的歌詞與快取",
    "Also delete settings, sign-ins, local playlists, imported lyrics and caches",
    "設定、サインイン情報、ローカルプレイリスト、読み込んだ歌詞、キャッシュも削除",
    "설정, 로그인 정보, 로컬 플레이리스트, 가져온 가사, 캐시도 삭제",
];
pub const DELETE_DATA_AND_SONGS: [&str; 5] = [
    "同时删除设置、登录信息、本地歌单、导入的歌词、等待同步到 Apple Music 的歌曲与缓存",
    "同時刪除設定、登入資訊、本機播放列表、匯入的歌詞、等待同步到 Apple Music 的歌曲與快取",
    "Also delete settings, sign-ins, local playlists, imported lyrics, songs waiting to sync to Apple Music, and caches",
    "設定、サインイン情報、ローカルプレイリスト、読み込んだ歌詞、Apple Music への同期待ちの曲、キャッシュも削除",
    "설정, 로그인 정보, 로컬 플레이리스트, 가져온 가사, Apple Music 동기화를 기다리는 노래, 캐시도 삭제",
];
pub const DELETE_DATA_NOTE: [&str; 5] = [
    "删除后无法恢复。不勾选则保留这些数据；已下载的歌曲不受影响。",
    "刪除後無法復原。不勾選則保留這些資料；已下載的歌曲不受影響。",
    "Deleted data cannot be restored. Leave the box empty to keep it. Downloaded songs are never touched.",
    "削除したデータは元に戻せません。チェックしなければ残ります。ダウンロードした曲には影響しません。",
    "삭제한 데이터는 복구할 수 없습니다. 선택하지 않으면 그대로 남습니다. 다운로드한 노래는 영향을 받지 않습니다.",
];
pub const UNINSTALLED: [&str; 5] = [
    "AM Light 已卸载。",
    "AM Light 已解除安裝。",
    "AM Light has been uninstalled.",
    "AM Light をアンインストールしました。",
    "AM Light를 제거했습니다.",
];
pub const UNINSTALLED_DATA_LEFT: [&str; 5] = [
    "AM Light 已卸载，部分数据未能删除。",
    "AM Light 已解除安裝，部分資料未能刪除。",
    "AM Light has been uninstalled, but some data could not be deleted.",
    "AM Light をアンインストールしましたが、一部のデータを削除できませんでした。",
    "AM Light를 제거했지만 일부 데이터는 삭제하지 못했습니다.",
];
pub const UNINSTALL_FAILED: [&str; 5] = [
    "卸载失败",
    "解除安裝失敗",
    "Uninstall failed",
    "アンインストールできませんでした",
    "제거하지 못했습니다",
];

// Reasons for a failed installation, each followed by the file and the system's own message.
pub const ERR_PACKAGE: [&str; 5] = [
    "安装包不完整，请重新下载。",
    "安裝檔不完整，請重新下載。",
    "This installer is incomplete. Download it again.",
    "インストーラーが壊れています。もう一度ダウンロードしてください。",
    "설치 파일이 완전하지 않습니다. 다시 다운로드하세요.",
];
pub const ERR_FOLDER: [&str; 5] = [
    "无法创建文件夹，请换一个安装位置：",
    "無法建立資料夾，請換一個安裝位置：",
    "This folder could not be created. Choose another location:",
    "フォルダを作成できません。別の場所を選んでください:",
    "폴더를 만들 수 없습니다. 다른 위치를 선택하세요.",
];
pub const ERR_NEEDS_ADMIN: [&str; 5] = [
    "未获得管理员权限，未作任何更改。请重试，或换一个安装位置：",
    "未取得系統管理員權限，未作任何變更。請再試一次，或換一個安裝位置：",
    "Administrator rights were not granted, and nothing was changed. Try again or choose another location:",
    "管理者権限が得られなかったため、何も変更していません。もう一度試すか、別の場所を選んでください:",
    "관리자 권한을 얻지 못해 아무것도 변경하지 않았습니다. 다시 시도하거나 다른 위치를 선택하세요.",
];
pub const ERR_UNINSTALL_NEEDS_ADMIN: [&str; 5] = [
    "未获得管理员权限，AM Light 没有卸载：",
    "未取得系統管理員權限，AM Light 沒有解除安裝：",
    "Administrator rights were not granted, and AM Light was not uninstalled:",
    "管理者権限が得られなかったため、AM Light はアンインストールされていません:",
    "관리자 권한을 얻지 못해 AM Light를 제거하지 않았습니다.",
];
pub const ERR_WRITE: [&str; 5] = [
    "无法写入文件：",
    "無法寫入檔案：",
    "This file could not be written:",
    "ファイルを書き込めません:",
    "파일을 쓸 수 없습니다.",
];
pub const ERR_IN_USE: [&str; 5] = [
    "文件仍在使用或没有写入权限。请退出 AM Light 后重试：",
    "檔案仍在使用或沒有寫入權限。請結束 AM Light 後再試一次：",
    "This file is in use or cannot be changed. Quit AM Light and try again:",
    "ファイルが使用中か、変更できません。AM Light を終了してからもう一度お試しください:",
    "파일이 사용 중이거나 변경할 수 없습니다. AM Light를 종료한 후 다시 시도하세요.",
];
pub const ERR_SHORTCUT: [&str; 5] = [
    "无法创建快捷方式。",
    "無法建立捷徑。",
    "The shortcut could not be created.",
    "ショートカットを作成できません。",
    "바로 가기를 만들 수 없습니다.",
];
