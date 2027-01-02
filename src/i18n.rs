use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AppLanguage {
    #[default]
    Auto,
    ZhCn,
    ZhTw,
    En,
    Ja,
    Ko,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedLang {
    ZhCn = 0,
    ZhTw = 1,
    En = 2,
    Ja = 3,
    Ko = 4,
}

impl AppLanguage {
    pub const ALL: [AppLanguage; 6] = [
        AppLanguage::Auto,
        AppLanguage::ZhCn,
        AppLanguage::ZhTw,
        AppLanguage::En,
        AppLanguage::Ja,
        AppLanguage::Ko,
    ];

    /// Native autonym displayed on the language selector pill so users of any locale can
    /// always recognize and switch back to their own language immediately.
    pub fn autonym(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
            Self::En => "English",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
        }
    }

    pub fn resolve(self) -> ResolvedLang {
        match self {
            Self::Auto => detect_system_language(),
            Self::ZhCn => ResolvedLang::ZhCn,
            Self::ZhTw => ResolvedLang::ZhTw,
            Self::En => ResolvedLang::En,
            Self::Ja => ResolvedLang::Ja,
            Self::Ko => ResolvedLang::Ko,
        }
    }

    fn to_u8(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::ZhCn => 1,
            Self::ZhTw => 2,
            Self::En => 3,
            Self::Ja => 4,
            Self::Ko => 5,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ZhCn,
            2 => Self::ZhTw,
            3 => Self::En,
            4 => Self::Ja,
            5 => Self::Ko,
            _ => Self::Auto,
        }
    }
}

impl ResolvedLang {
    pub fn am_api_locale(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-Hans-CN",
            Self::ZhTw => "zh-Hant-TW",
            Self::En => "en-US",
            Self::Ja => "ja-JP",
            Self::Ko => "ko-KR",
        }
    }

    pub(crate) fn idx(self) -> Option<usize> {
        match self {
            Self::ZhCn => None,
            Self::ZhTw => Some(0),
            Self::En => Some(1),
            Self::Ja => Some(2),
            Self::Ko => Some(3),
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ZhTw,
            2 => Self::En,
            3 => Self::Ja,
            4 => Self::Ko,
            _ => Self::ZhCn,
        }
    }
}

#[cfg(target_os = "windows")]
extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

pub fn detect_system_language() -> ResolvedLang {
    #[cfg(target_os = "windows")]
    {
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        map_win32_langid(lang_id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        ResolvedLang::En
    }
}

/// Maps a Win32 `LANGID` returned by `GetUserDefaultUILanguage()` to a supported `ResolvedLang`.
pub fn map_win32_langid(lang_id: u16) -> ResolvedLang {
    let primary = lang_id & 0x03FF;
    let sub = (lang_id >> 10) & 0x003F;
    match primary {
        0x04 => {
            // Chinese: sublang 0x01 (TW), 0x03 (HK), 0x05 (MO) -> Traditional; 0x02 (CN), 0x04 (SG) -> Simplified
            match sub {
                0x01 | 0x03 | 0x05 => ResolvedLang::ZhTw,
                _ => ResolvedLang::ZhCn,
            }
        }
        0x11 => ResolvedLang::Ja,
        0x12 => ResolvedLang::Ko,
        _ => ResolvedLang::En,
    }
}

static ACTIVE_APP_LANG: AtomicU8 = AtomicU8::new(0); // AppLanguage::Auto
static ACTIVE_RESOLVED_LANG: AtomicU8 = AtomicU8::new(255); // 255 = uninitialized

pub fn set_active_language(lang: AppLanguage) {
    ACTIVE_APP_LANG.store(lang.to_u8(), Ordering::Release);
    ACTIVE_RESOLVED_LANG.store(lang.resolve() as u8, Ordering::Release);
}

#[inline]
pub fn active_language() -> AppLanguage {
    AppLanguage::from_u8(ACTIVE_APP_LANG.load(Ordering::Acquire))
}

#[inline]
pub fn active_resolved_language() -> ResolvedLang {
    let v = ACTIVE_RESOLVED_LANG.load(Ordering::Acquire);
    if v == 255 {
        let resolved = AppLanguage::Auto.resolve();
        ACTIVE_RESOLVED_LANG.store(resolved as u8, Ordering::Release);
        resolved
    } else {
        ResolvedLang::from_u8(v)
    }
}

pub fn am_api_locale() -> &'static str {
    active_resolved_language().am_api_locale()
}

/// Exact UI dictionary: Simplified Chinese key -> `[Traditional Chinese, English, Japanese, Korean]`.
static EXACT_TABLE: Lazy<HashMap<&'static str, [&'static str; 4]>> = Lazy::new(|| {
    let entries: &[(&'static str, [&'static str; 4])] = &[
        // --- Sidebar & Navigation ---
        ("主页", ["首頁", "Home", "ホーム", "홈"]),
        ("新发现", ["新發現", "New", "新着", "새로운 음악"]),
        ("广播", ["廣播", "Radio", "ラジオ", "라디오"]),
        ("可视化", ["視覺化", "Visualizer", "ビジュアライザ", "시각화"]),
        ("搜索", ["搜尋", "Search", "検索", "검색"]),
        ("资料库", ["資料庫", "Library", "ライブラリ", "보관함"]),
        ("最近添加", ["最近加入", "Recently Added", "最近追加した項目", "최근 추가된 항목"]),
        ("艺人", ["藝人", "Artists", "アーティスト", "아티스트"]),
        ("专辑", ["專輯", "Albums", "アルバム", "앨범"]),
        ("歌曲", ["歌曲", "Songs", "曲", "노래"]),
        ("专属推荐", ["專屬推薦", "Made For You", "あなたにおすすめ", "맞춤 추천"]),
        ("已下载", ["已下載", "Downloaded", "ダウンロード済み", "다운로드됨"]),
        ("播放列表", ["播放列表", "Playlists", "プレイリスト", "플레이리스트"]),
        ("所有播放列表", ["所有播放列表", "All Playlists", "すべてのプレイリスト", "모든 플레이리스트"]),
        ("设置", ["設定", "Settings", "設定", "설정"]),
        ("编辑", ["編輯", "Edit", "編集", "편집"]),
        ("完成", ["完成", "Done", "完了", "완료"]),
        ("取消", ["取消", "Cancel", "キャンセル", "취소"]),
        // --- Bilibili video page & favourites ---
        ("加载更多", ["載入更多", "Load More", "さらに読み込む", "더 불러오기"]),
        ("正在加载…", ["正在載入…", "Loading…", "読み込み中…", "불러오는 중…"]),
        ("视频选集", ["影片選集", "Parts", "パート一覧", "파트 목록"]),
        ("8K 超清", ["8K 超高畫質", "8K Ultra HD", "8K 超高画質", "8K 초고화질"]),
        ("4K 超清", ["4K 超高畫質", "4K Ultra HD", "4K 超高画質", "4K 초고화질"]),
        ("1080P 高清", ["1080P 高畫質", "1080P HD", "1080P 高画質", "1080P 고화질"]),
        ("投币", ["投幣", "Give Coin", "コイン投入", "코인 주기"]),
        ("投出 1 枚硬币？", ["投出 1 枚硬幣？", "Give 1 Coin?", "コインを 1 枚投入しますか？", "코인 1개를 줄까요?"]),
        ("硬币投出后无法撤回。", ["硬幣投出後無法收回。", "Coins cannot be taken back.", "投入したコインは取り消せません。", "준 코인은 되돌릴 수 없습니다."]),
        ("已为该视频投过币", ["已為該影片投過幣", "You already gave this video a coin", "この動画にはコインを投入済みです", "이미 이 동영상에 코인을 주었습니다"]),
        ("从所有收藏夹移除？", ["從所有收藏夾移除？", "Remove from All Folders?", "すべてのフォルダから削除しますか？", "모든 폴더에서 제거할까요?"]),
        ("全部移除", ["全部移除", "Remove All", "すべて削除", "모두 제거"]),
        ("弹幕最多 100 字，超出部分已截去", ["彈幕最多 100 字，超出部分已截去", "Danmaku is limited to 100 characters; the rest was cut", "弾幕は 100 文字までです。超過分は切り捨てました", "탄막은 100자까지입니다. 초과분은 잘렸습니다"]),
        ("收起", ["收起", "Hide", "閉じる", "접기"]),
        ("返回网格", ["返回網格", "Back to Grid", "グリッドへ戻る", "그리드로 돌아가기"]),

        // --- Backend Headings & Labels ---
        ("播放后端与音乐源", ["播放後端與音樂源", "Playback Backend & Music Source", "再生バックエンドと音源", "재생 백엔드 및 음원"]),
        ("界面语言", ["介面語言", "Language", "言語", "언어"]),
        ("跟随系统自动识别语言，或手动切换界面显示语言（立即生效）", [
            "跟隨系統自動識別語言，或手動切換介面顯示語言（立即生效）",
            "Follow OS locale automatically or switch UI language instantly without restarting",
            "OSの言語に自動追従、または再起動なしで表示言語を即時切替",
            "시스템 언어를 자동으로 따르거나 재시작 없이 UI 언어를 즉시 전환합니다"
        ]),
        ("Apple Music 原生", ["Apple Music 原生", "Apple Music Native", "Apple Music ネイティブ", "Apple Music 네이티브"]),
        ("Apple Music 网页", ["Apple Music 網頁", "Apple Music Web", "Apple Music Web", "Apple Music 웹"]),
        ("Apple Music 网页版", ["Apple Music 網頁版", "Apple Music Web", "Apple Music Web", "Apple Music 웹"]),
        ("网易云音乐", ["網易雲音樂", "NetEase Cloud", "NetEase Music", "넷이즈 클라우드"]),
        ("QQ 音乐", ["QQ 音樂", "QQ Music", "QQ Music", "QQ 뮤직"]),
        ("酷狗音乐", ["酷狗音樂", "KuGou Music", "KuGou Music", "쿠거우 뮤직"]),
        ("酷狗电台", ["酷狗電台", "KuGou Radio", "KuGou ラジオ", "쿠거우 라디오"]),
        ("酷狗音乐电台", ["酷狗音樂電台", "KuGou Radio", "KuGou ラジオ", "쿠거우 라디오"]),
        ("酷狗音乐 · 推荐主页", ["酷狗音樂 · 推薦首頁", "KuGou · Home", "KuGou · ホーム", "쿠거우 · 홈"]),
        ("酷狗账号", ["酷狗帳號", "KuGou Account", "KuGou アカウント", "쿠거우 계정"]),
        ("酷狗音乐音质", ["酷狗音樂音質", "KuGou Quality", "KuGou 音質", "쿠거우 음질"]),
        ("酷狗网页端", ["酷狗網頁端", "KuGou Web", "KuGou Web", "쿠거우 웹"]),
        ("酷狗音乐 · 设置", ["酷狗音樂 · 設定", "KuGou · Settings", "KuGou · 設定", "쿠거우 · 설정"]),
        ("外置 SMTC", ["外置 SMTC", "External SMTC", "外部 SMTC", "외부 SMTC"]),
        ("网易云 · 发现主页", ["網易雲 · 探索首頁", "NetEase · Home", "NetEase · ホーム", "넷이즈 · 홈"]),
        ("QQ 音乐 · 推荐主页", ["QQ 音樂 · 推薦首頁", "QQ Music · Home", "QQ Music · ホーム", "QQ 뮤직 · 홈"]),
        ("新碟与热歌广场", ["新碟與熱歌廣場", "New Releases & Hot", "新譜と人気チャート", "신곡 및 인기 차트"]),
        ("新碟首发与广场", ["新碟首發與廣場", "New Albums & Plaza", "新着アルバム", "최신 앨범"]),
        ("私人 FM 与电台", ["私人 FM 與電台", "Personal FM & Radio", "パーソナルFM・ラジオ", "개인 FM 및 라디오"]),
        ("QQ 音乐电台", ["QQ 音樂電台", "QQ Music Radio", "QQ Music ラジオ", "QQ 뮤직 라디오"]),
        ("私人 FM", ["私人 FM", "Personal FM", "パーソナルFM", "개인 FM"]),
        ("每日推荐", ["每日推薦", "Daily Mix", "毎日のおすすめ", "오늘의 추천"]),
        ("热歌榜", ["熱歌榜", "Hot Charts", "人気チャート", "인기 차트"]),
        ("QQ 热歌榜", ["QQ 熱歌榜", "QQ Hot Charts", "QQ 人気チャート", "QQ 인기 차트"]),
        ("QQ 电台", ["QQ 電台", "QQ Radio", "QQ ラジオ", "QQ 라디오"]),
        ("网易云 · 每日推荐歌曲", ["網易雲 · 每日推薦歌曲", "NetEase · Daily Picks", "NetEase · 毎日のおすすめ曲", "넷이즈 · 오늘의 추천곡"]),
        ("资料库歌曲", ["資料庫歌曲", "Library Songs", "ライブラリの曲", "보관함 노래"]),

        // --- Backend Descriptions & Search Placeholders ---
        ("通过内置 Edge MusicKit JS 网页引擎播放 Apple Music 完整曲库与电台，无需微软商店原版客户端", [
            "透過內建 Edge MusicKit JS 網頁引擎播放 Apple Music 完整曲庫與電台，無需微軟商店原版用戶端",
            "Plays full Apple Music catalog & radio via embedded Edge MusicKit JS — no Microsoft Store client required",
            "内蔵Edge MusicKit JSでApple Music全曲とラジオを再生（ストア版クライアント不要）",
            "내장 Edge MusicKit JS로 Apple Music 전체 음원 및 라디오 재생 (스토어 앱 불필요)"
        ]),
        ("原生流媒体解码直出，主页/发现/电台/搜索全面切换为 QQ 音乐巅峰榜与歌单，支持 Cookie 解锁高音质", [
            "原生串流解碼直出，首頁/發現/電台/搜尋全面切換為 QQ 音樂巔峰榜與歌單，支援 Cookie 解鎖高音質",
            "Native MediaFoundation + WASAPI playback for QQ Music charts & playlists with Cookie high-quality unlock",
            "QQ MusicのネイティブWASAPI再生、チャート・プレイリスト、Cookie高音質解除に対応",
            "QQ 뮤직 네이티브 WASAPI 재생, 인기 차트·플레이리스트 및 쿠키 고음질 지원"
        ]),
        ("搜索 Apple Music", ["搜尋 Apple Music", "Search Apple Music", "Apple Music を検索", "Apple Music 검색"]),
        ("搜索网易云歌曲、专辑、歌单", ["搜尋網易雲歌曲、專輯、歌單", "Search NetEase songs, albums…", "NetEase の曲・アルバムを検索", "넷이즈 노래·앨범·플레이리스트 검색"]),
        ("搜索 QQ 音乐歌曲、专辑、歌单", ["搜尋 QQ 音樂歌曲、專輯、歌單", "Search QQ Music songs, albums…", "QQ Music の曲・アルバムを検索", "QQ 뮤직 노래·앨범·플레이리스트 검색"]),
        ("搜索曲库（切换对应后端播放）", ["搜尋曲庫（切換對應後端播放）", "Search catalog…", "カタログを検索…", "카탈로그 검색…"]),
        ("在左侧搜索栏输入歌曲、艺人或专辑名称（支持中文输入法与 Ctrl+V 粘贴）。", [
            "在左側搜尋欄輸入歌曲、藝人或專輯名稱（支援輸入法與 Ctrl+V 貼上）。",
            "Type a song, artist, or album in the search box on the left (supports IME & Ctrl+V).",
            "左の検索欄に曲名・アーティスト・アルバム名を入力してください。",
            "왼쪽 검색창에 노래, 아티스트 또는 앨범 이름을 입력하세요."
        ]),

        // --- Playback, Transport, Detail & Artist Pages ---
        ("播放", ["播放", "Play", "再生", "재생"]),
        ("加载中", ["載入中", "Loading", "読込中", "로딩 중"]),
        ("随机播放", ["隨機播放", "Shuffle", "シャッフル", "셔플"]),
        ("下一首播放", ["下一首播放", "Play Next", "次に再生", "다음에 재생"]),
        ("选择要前往的艺人", ["選擇要前往的藝人", "Choose Artist", "アーティストを選択", "아티스트 선택"]),
        ("添加到资料库", ["加入資料庫", "Add to Library", "ライブラリに追加", "보관함에 추가"]),
        ("跨平台复制", ["跨平台複製", "Transfer", "別サービスへ複製", "플랫폼 복사"]),
        ("跨平台歌单复制", ["跨平台歌單複製", "Cross-Platform Playlist Transfer", "クロスプラットフォーム複製", "크로스 플랫폼 플레이리스트 복사"]),
        ("选择目标平台：", ["選擇目標平台：", "Destination platform:", "コピー先プラットフォーム：", "대상 플랫폼 선택:"]),
        ("开始跨平台复制", ["開始跨平台複製", "Start Transfer", "複製を開始", "복사 시작"]),
        ("切换平台并播放", ["切換平台並播放", "Switch & Play", "切替えて再生", "전환 후 재생"]),
        ("Apple Music 云端歌单", ["Apple Music 雲端歌單", "Apple Music Cloud", "Apple Music クラウド", "Apple Music 클라우드"]),
        ("网易云云端歌单", ["網易雲雲端歌單", "NetEase Cloud", "NetEase クラウド", "넷이즈 클라우드"]),
        ("QQ 音乐匹配队列", ["QQ 音樂配對佇列", "QQ Music Queue", "QQ Music キュー", "QQ 뮤직 플레이리스트"]),
        ("未命中歌曲自动下载转码并上传 Apple Music 资料库", [
            "未命中歌曲自動下載轉碼並上傳 Apple Music 資料庫",
            "Auto-download & convert unmatched tracks (ALAC) to Apple Music Library",
            "未一致曲を自動ダウンロード・ALAC変換して Apple Music ライブラリへ追加",
            "미일치 곡 자동 다운로드·ALAC 변환 후 Apple Music 보관함에 추가"
        ]),
        ("从网易云/QQ流下载 · NCM解密 · FLAC转ALAC · 自动写入资料库目录", [
            "從網易雲/QQ串流下載 · NCM解密 · FLAC轉ALAC · 自動寫入資料庫目錄",
            "NetEase/QQ stream · NCM decrypt · FLAC→ALAC · Stage to Auto-Add folder",
            "NetEase/QQ取得 · NCM復号 · FLAC→ALAC変換 · 自動追加フォルダへ出力",
            "넷이즈/QQ 스트림 · NCM 복호화 · FLAC→ALAC · 자동 추가 폴더에 저장"
        ]),
        ("打开导入目录", ["開啟匯入目錄", "Open Import Folder", "追加フォルダを開く", "가져오기 폴더 열기"]),
        ("上传本地音频", ["上傳本地音訊", "Upload Audio", "ローカル追加", "로컬 오디오 업로드"]),
        ("推送至 Apple Music", ["推送至 Apple Music", "Send to Apple Music", "Apple Music へ送信", "Apple Music으로 전송"]),
        ("同步至 Apple Music", ["同步至 Apple Music", "Sync to Apple Music", "Apple Music と同期", "Apple Music에 동기화"]),
        ("同步资料库", ["同步資料庫", "Sync Library", "ライブラリを同期", "보관함 동기화"]),
        ("取消同步", ["取消同步", "Cancel Sync", "同期をキャンセル", "동기화 취소"]),
        ("被 Apple Music 拒收 (Not Added)", [
            "被 Apple Music 拒收 (Not Added)",
            "Rejected by Apple Music (Not Added)",
            "Apple Music に拒否されました (Not Added)",
            "Apple Music에서 거부됨 (Not Added)"
        ]),
        ("被拒收 · 重试", ["被拒收 · 重試", "Rejected · Retry", "拒否・再試行", "거부됨 · 재시도"]),
        ("混合播放列表", ["混合播放列表", "Hybrid Playlist", "ハイブリッドプレイリスト", "하이브리드 플레이리스트"]),
        ("重试", ["重試", "Retry", "再試行", "재시도"]),
        ("待同步", ["待同步", "Pending", "同期待ち", "동기화 대기"]),
        ("同步中...", ["同步中…", "Syncing…", "同期中…", "동기화 중…"]),
        ("等待云端确认", ["等待雲端確認", "Awaiting Cloud", "クラウド確認待ち", "클라우드 확인 대기"]),
        ("未验证 · 重试", ["未驗證 · 重試", "Unverified · Retry", "未確認・再試行", "미확인 · 재시도"]),
        ("Apple Music 资料库同步状态", [
            "Apple Music 資料庫同步狀態",
            "Apple Music Library Sync Status",
            "Apple Music ライブラリ同期状態",
            "Apple Music 보관함 동기화 상태"
        ]),
        ("无版权", ["無版權", "Unavailable", "配信停止", "권한 없음"]),
        ("需 VIP", ["需 VIP", "VIP Required", "VIP 必須", "VIP 필요"]),
        ("需购买", ["需購買", "Purchase Req.", "購入必須", "구매 필요"]),
        ("高清臻音", ["高清臻音", "HD Surround", "HD サラウンド", "HD 서라운드"]),
        ("沉浸环绕声", ["沉浸環繞聲", "Spatial Surround", "イマーシブ", "공간 서라운드"]),
        ("超清母带", ["超清母帶", "Ultra Master", "マスター音質", "울트라 마스터"]),
        ("臻品全景声", ["臻品全景聲", "Master Atmos", "マスターアトモス", "마스터 애트모스"]),
        ("臻品音质 2.0", ["臻品音質 2.0", "Master 2.0", "マスター 2.0", "마스터 2.0"]),
        ("臻品母带", ["臻品母帶", "QQ Master", "マスター音源", "마스터"]),
        ("VIP 试听", ["VIP 試聽", "VIP Preview", "VIP 試聴", "VIP 미리듣기"]),
        ("付费试听", ["付費試聽", "Paid Preview", "有料試聴", "유료 미리듣기"]),
        ("VIP·不可下", ["VIP·不可下", "VIP · No DL", "VIP・DL不可", "VIP·다운불가"]),
        ("付费·不可下", ["付費·不可下", "Paid · No DL", "有料・DL不可", "유료·다운불가"]),
        ("不可下载", ["不可下載", "No Download", "DL不可", "다운로드 불가"]),
        ("数字专辑", ["數位專輯", "Digital Album", "デジタル", "디지털 앨범"]),
        ("网易云音源 · 暂无版权 / 不可播放 / 不可下载", [
            "網易雲音源 · 暫無版權 / 不可播放 / 不可下載",
            "NetEase · Unavailable · Cannot Play or Download",
            "NetEase · 権利制限 · 再生/DL不可",
            "넷이즈 · 저작권 제한 · 재생/다운로드 불가"
        ]),
        ("网易云 VIP · 仅可试听片段 · 不可下载", [
            "網易雲 VIP · 僅可試聽片段 · 不可下載",
            "NetEase VIP · Preview Only · Cannot Download",
            "NetEase VIP · 試聴のみ · DL不可",
            "넷이즈 VIP · 미리듣기만 가능 · 다운로드 불가"
        ]),
        ("网易云数字专辑 · 仅可试听片段 · 不可下载", [
            "網易雲數位專輯 · 僅可試聽片段 · 不可下載",
            "NetEase Paid Album · Preview Only · Cannot Download",
            "NetEase 有料アルバム · 試聴のみ · DL不可",
            "넷이즈 유료 앨범 · 미리듣기만 가능 · 다운로드 불가"
        ]),
        ("网易云 VIP · 可完整播放 · 不可下载", [
            "網易雲 VIP · 可完整播放 · 不可下載",
            "NetEase VIP · Full Playback · Cannot Download",
            "NetEase VIP · フル再生可 · DL不可",
            "넷이즈 VIP · 전체 재생 가능 · 다운로드 불가"
        ]),
        ("网易云数字专辑 · 可完整播放 · 不可下载", [
            "網易雲數位專輯 · 可完整播放 · 不可下載",
            "NetEase Paid Album · Full Playback · Cannot Download",
            "NetEase 有料アルバム · フル再生可 · DL不可",
            "넷이즈 유료 앨범 · 전체 재생 가능 · 다운로드 불가"
        ]),
        ("网易云音源 · 可完整播放 · 不可下载", [
            "網易雲音源 · 可完整播放 · 不可下載",
            "NetEase · Full Playback · Cannot Download",
            "NetEase · フル再生可 · DL不可",
            "넷이즈 · 전체 재생 가능 · 다운로드 불가"
        ]),
        ("网易云 VIP · 可完整播放 · 可下载", [
            "網易雲 VIP · 可完整播放 · 可下載",
            "NetEase VIP · Full Playback · Downloadable",
            "NetEase VIP · フル再生可 · DL可",
            "넷이즈 VIP · 전체 재생 가능 · 다운로드 가능"
        ]),
        ("网易云数字专辑 · 可完整播放 · 可下载", [
            "網易雲數位專輯 · 可完整播放 · 可下載",
            "NetEase Paid Album · Full Playback · Downloadable",
            "NetEase 有料アルバム · フル再生可 · DL可",
            "넷이즈 유료 앨범 · 전체 재생 가능 · 다운로드 가능"
        ]),
        ("网易云音源 · 可完整播放 · 可下载", [
            "網易雲音源 · 可完整播放 · 可下載",
            "NetEase · Full Playback · Downloadable",
            "NetEase · フル再生可 · DL可",
            "넷이즈 · 전체 재생 가능 · 다운로드 가능"
        ]),
        ("热门歌曲", ["熱門歌曲", "Top Songs", "トップソング", "인기 노래"]),
        ("专辑与单曲", ["專輯與單曲", "Albums & Singles", "アルバム＆シングル", "앨범 및 싱글"]),
        ("全部", ["全部", "All", "すべて", "전체"]),
        ("单曲与 EP", ["單曲與 EP", "Singles & EPs", "シングル＆EP", "싱글 및 EP"]),
        ("现场专辑", ["現場專輯", "Live Albums", "ライブアルバム", "라이브 앨범"]),
        ("合辑", ["合輯", "Compilations", "コンピレーション", "컴필레이션"]),
        ("参与作品", ["參與作品", "Appears On", "参加作品", "참여 앨범"]),
        ("查看全部", ["查看全部", "See All", "すべて表示", "모두 보기"]),
        ("热门专辑", ["熱門專輯", "Top Albums", "人気アルバム", "인기 앨범"]),
        ("热门单曲", ["熱門單曲", "Top Songs", "人気ソング", "인기 곡"]),
        ("热门结果", ["熱門結果", "Top Results", "トップヒット", "상위 결과"]),
        ("精选歌单", ["精選歌單", "Featured Playlists", "おすすめプレイリスト", "추천 플레이리스트"]),
        ("精选推荐", ["精選推薦", "Featured", "ピックアップ", "추천"]),
        ("更新歌单", ["更新歌單", "Updated Playlist", "更新プレイリスト", "업데이트됨"]),
        ("新发行", ["新發行", "New Release", "ニューリリース", "신규 발매"]),
        ("Apple Music 艺人", ["Apple Music 藝人", "Apple Music Artist", "Apple Music アーティスト", "Apple Music 아티스트"]),
        ("正在载入曲目列表...", ["正在載入曲目清單…", "Loading tracklist…", "トラックを読み込み中…", "트랙 목록 불러오는 중…"]),
        ("未能载入内容，请点击右上角刷新重试。", ["未能載入內容，請點擊右上角重新整理重試。", "Failed to load content. Click Refresh to retry.", "読み込みに失敗しました。更新ボタンを押して再試行してください。", "콘텐츠를 불러오지 못했습니다. 새로고침을 눌러 다시 시도하세요."]),
        ("暂无内容或正在加载中...", ["暫無內容或正在載入中…", "Loading or no items available…", "読み込み中、または項目がありません…", "항목이 없거나 불러오는 중…"]),
        ("未在播放", ["未在播放", "Not Playing", "停止中", "재생 중이 아님"]),
        ("前往设置", ["前往設定", "Open Settings", "設定を開く", "설정으로 이동"]),
        ("同步资料库歌曲...", ["同步資料庫歌曲…", "Syncing library songs…", "ライブラリ曲を同期中…", "보관함 노래 동기화 중…"]),
        ("正在同步资料库歌曲...", ["正在同步資料庫歌曲…", "Syncing library songs…", "ライブラリ曲を同期中…", "보관함 노래 동기화 중…"]),
        ("未知标题", ["未知標題", "Unknown Title", "タイトル不明", "제목 없음"]),

        // --- Lyrics Overlay & Controls ---
        ("AM Light · 正在匹配同步歌词...", ["AM Light · 正在配對同步歌詞…", "AM Light · Matching synced lyrics…", "AM Light · 同期歌詞を検索中…", "AM Light · 싱크 가사 매칭 중…"]),
        ("AM Light · 纯音乐", ["AM Light · 純音樂", "AM Light · Instrumental", "AM Light · インストゥルメンタル", "AM Light · 연주곡"]),
        ("正在匹配逐字同步歌词...", ["正在配對逐字同步歌詞…", "Matching word-by-word lyrics…", "タイム同期歌詞を検索中…", "글자별 싱크 가사 매칭 중…"]),
        ("暂无歌词", ["暫無歌詞", "No Lyrics Available", "歌詞がありません", "가사 없음"]),
        ("纯音乐", ["純音樂", "Instrumental", "インスト", "연주곡"]),
        ("译", ["譯", "Tr", "訳", "번역"]),
        ("流光", ["流光", "Aurora", "オーロラ", "오로라"]),
        ("柔焦", ["柔焦", "Soft", "ソフト", "소프트"]),
        ("沉浸", ["沉浸", "Focus", "没入", "몰입"]),
        ("导入", ["匯入", "Import", "読み込む", "가져오기"]),
        ("AMLL 词库", ["AMLL 詞庫", "AMLL DB", "AMLL", "AMLL"]),
        ("Apple Music 同步歌词", ["Apple Music 同步歌詞", "Apple Music Lyrics", "Apple Music 歌詞", "Apple Music 가사"]),
        ("Apple Music 逐词歌词", ["Apple Music 逐詞歌詞", "Apple Music Syllable Lyrics", "Apple Music タイム歌詞", "Apple Music 음절 가사"]),
        ("AMLL 同步歌词", ["AMLL 同步歌詞", "AMLL Synced Lyrics", "AMLL 同期歌詞", "AMLL 싱크 가사"]),
        ("AMLL 逐词歌词", ["AMLL 逐詞歌詞", "AMLL Word Lyrics", "AMLL ワード歌詞", "AMLL 단어 가사"]),
        ("LRCLIB 同步歌词", ["LRCLIB 同步歌詞", "LRCLIB Synced Lyrics", "LRCLIB 同期歌詞", "LRCLIB 싱크 가사"]),
        ("本地 TTML 逐词歌词", ["本機 TTML 逐詞歌詞", "Local TTML Lyrics", "ローカル TTML 歌詞", "로컬 TTML 가사"]),
        ("本地 YRC 逐字歌词", ["本機 YRC 逐字歌詞", "Local YRC Lyrics", "ローカル YRC 歌詞", "로컬 YRC 가사"]),
        ("本地 LRC 歌词", ["本機 LRC 歌詞", "Local LRC Lyrics", "ローカル LRC 歌詞", "로컬 LRC 가사"]),

        // --- Settings Sections & Controls ---
        ("网页版 Apple Music 播放引擎 (Edge MusicKit JS)", ["網頁版 Apple Music 播放引擎 (Edge MusicKit JS)", "Apple Music Web Engine (Edge MusicKit JS)", "Apple Music Web エンジン (Edge MusicKit JS)", "Apple Music 웹 엔진 (Edge MusicKit JS)"]),
        ("网页版 Apple Music 播放引擎 (后台零渲染引擎)", ["網頁版 Apple Music 播放引擎 (背景零渲染引擎)", "Apple Music Web Engine (Silent Background Audio Engine)", "Apple Music Web エンジン (バックグラウンド音声エンジン)", "Apple Music 웹 엔진 (백그라운드 제로 렌더 오디오 엔진)"]),
        ("启动 / 网页登录", ["啟動 / 網頁登入", "Launch / Sign In", "起動 / ログイン", "실행 / 로그인"]),
        ("显示网页窗口", ["顯示網頁視窗", "Show Web Window", "ウィンドウを表示", "웹 창 표시"]),
        ("隐藏网页窗口", ["隱藏網頁視窗", "Hide Web Window", "ウィンドウを隠す", "웹 창 숨기기"]),
        ("切回后台无窗", ["切回背景無窗", "Background Mode", "バックグラウンドへ", "백그라운드 전환"]),
        ("使用本机 Edge 独立配置文件运行 MusicKit JS（支持 Widevine 完整曲库与电台，登录后自动同步个人资料库 Token）", [
            "使用本機 Edge 獨立設定檔執行 MusicKit JS（支援 Widevine 完整曲庫與電台，登入後自動同步個人資料庫 Token）",
            "Runs MusicKit JS in an isolated Edge profile with Widevine full catalog & radio; auto-syncs your library token after sign-in",
            "独立EdgeプロファイルでMusicKit JSを実行（Widevine全曲・ラジオ対応、ログイン後にTokenを自動同期）",
            "독립 Edge 프로필에서 MusicKit JS를 실행하며 로그인 후 보관함 토큰을 자동 동기화합니다"
        ]),
        ("默认使用无窗后台模式运行 MusicKit JS（支持 Widevine 完整曲库与电台，登录后自动切换至后台零渲染引擎并同步 Token）", [
            "預設使用無窗背景模式執行 MusicKit JS（支援 Widevine 完整曲庫與電台，登入後自動切換至背景零渲染引擎並同步 Token）",
            "Runs MusicKit JS in Silent Background Audio Engine mode by default (Widevine full catalog & radio; auto-hides after sign-in and syncs token)",
            "既定でバックグラウンド無窓モードの MusicKit JS を使用（Widevine 全曲・ラジオ対応、ログイン後に自動でバックグラウンド切替＆Token同期）",
            "기본적으로 무창 백그라운드 모드로 MusicKit JS 실행 (Widevine 전체 음원·라디오 지원, 로그인 후 백그라운드 제로 렌더 엔진 자동 전환 및 토큰 동기화)"
        ]),
        ("网页 Apple Music 引擎已关闭", [
            "網頁 Apple Music 引擎已關閉",
            "Apple Music Web engine has been stopped",
            "Apple Music Web エンジンは終了しました",
            "Apple Music 웹 엔진이 종료되었습니다"
        ]),
        ("网易云账号", ["網易雲帳號", "NetEase Account", "NetEase アカウント", "넷이즈 계정"]),
        ("网易云音质", ["網易雲音質", "NetEase Quality", "NetEase 音質", "넷이즈 음질"]),
        ("扫码登录", ["掃碼登入", "QR Sign In", "QR コードでログイン", "QR 코드 로그인"]),
        ("粘贴 Cookie", ["貼上 Cookie", "Paste Cookie", "Cookie を貼り付け", "쿠키 붙여넣기"]),
        ("网页端", ["網頁端", "Web", "Web", "웹"]),
        ("退出", ["登出", "Sign Out", "ログアウト", "로그아웃"]),
        ("刷新二维码", ["重新整理 QR Code", "Refresh QR Code", "QR コードを更新", "QR 코드 새로고침"]),
        ("QQ 音乐账号", ["QQ 音樂帳號", "QQ Music Account", "QQ Music アカウント", "QQ 뮤직 계정"]),
        ("QQ 音乐音质", ["QQ 音樂音質", "QQ Music Quality", "QQ Music 音質", "QQ 뮤직 음질"]),
        ("清除", ["清除", "Clear", "クリア", "지우기"]),
        ("粘贴包含 uin 与 qm_keyst 的浏览器 Cookie 可同步个人「我喜欢」与歌单；若选高音质无权限会自动平滑降级播放。", [
            "貼上包含 uin 與 qm_keyst 的瀏覽器 Cookie 可同步個人「我喜歡」與歌單；若選高音質無權限會自動平滑降級播放。",
            "Paste browser cookies containing uin & qm_keyst to sync playlists; gracefully falls back to available quality if VIP is required.",
            "uinとqm_keystを含むCookieを貼り付けるとプレイリスト同期が可能（権限不足時は自動で再生可能音質に切替）。",
            "uin과 qm_keyst가 포함된 쿠키를 붙여넣으면 플레이리스트를 동기화하며 권한 부족 시 재생 가능한 음질로 자동 전환됩니다."
        ]),
        ("原装客户端账号", ["原裝用戶端帳號", "Official Account", "公式アカウント", "공식 계정"]),
        ("未检测到桌面版 Apple Music 登录记录", [
            "未偵測到桌面版 Apple Music 登入紀錄",
            "Official Apple Music login not detected",
            "公式 Apple Music のログイン未検出",
            "데스크톱 Apple Music 로그인 기록 없음"
        ]),
        ("同步原装端", ["同步原裝端", "Sync Client", "公式端同期", "클라이언트 동기화"]),
        ("内容地区", ["內容地區", "Storefront", "ストア地域", "스토어 지역"]),
        ("验证", ["驗證", "Verify", "検証", "확인"]),
        ("播放故障诊断与 DRM 修复", ["播放故障診斷與 DRM 修復", "Playback Diagnostics & DRM Repair", "再生トラブル診断・DRM修復", "재생 진단 및 DRM 복구"]),
        ("重新检测", ["重新檢測", "Re-check", "再診断", "다시 검사"]),
        ("一键修复", ["一鍵修復", "1-Click Repair", "ワンクリック修復", "원클릭 복구"]),
        ("修复中…", ["修復中…", "Repairing…", "修復中…", "복구 중…"]),
        ("项目主页", ["專案首頁", "Project Page", "プロジェクトページ", "프로젝트 페이지"]),

        // --- Settings: Audio, Lyrics, Visualizer, Appearance, About ---
        ("音频与播放", ["音訊與播放", "Audio & Playback", "オーディオと再生", "오디오 및 재생"]),
        ("播放方式", ["播放方式", "Playback Engine", "再生エンジン", "재생 방식"]),
        ("内置播放服务", ["內建播放服務", "Built-in Service", "内蔵サービス", "내장 서비스"]),
        ("Apple Music 应用", ["Apple Music 應用", "Apple Music App", "Apple Music アプリ", "Apple Music 앱"]),
        ("内置服务已连接", ["內建服務已連線", "Service Connected", "サービス接続中", "서비스 연결됨"]),
        ("音频质量", ["音訊品質", "Audio Quality", "オーディオ品質", "오디오 품질"]),
        ("高效 AAC", ["高效 AAC", "HE-AAC", "高効率 AAC", "고효율 AAC"]),
        ("高质量 AAC", ["高品質 AAC", "High Quality AAC", "高音質 AAC", "고음질 AAC"]),
        ("无损 (24/48)", ["無損 (24/48)", "Lossless (24/48)", "ロスレス (24/48)", "무손실 (24/48)"]),
        ("Hi-Res 无损 (24/192)", ["Hi-Res 無損 (24/192)", "Hi-Res (24/192)", "ハイレゾ (24/192)", "Hi-Res (24/192)"]),
        ("标准 128k", ["標準 128k", "Standard 128k", "標準 128k", "표준 128k"]),
        ("极高 320k", ["極高 320k", "HQ 320k", "高音質 320k", "고음질 320k"]),
        ("无损 FLAC", ["無損 FLAC", "Lossless FLAC", "ロスレス FLAC", "무손실 FLAC"]),
        ("Hi-Res 无损", ["Hi-Res 無損", "Hi-Res Lossless", "ハイレゾロスレス", "Hi-Res 무손실"]),
        ("SQ 无损 FLAC", ["SQ 無損 FLAC", "SQ Lossless FLAC", "SQ ロスレス FLAC", "SQ 무손실 FLAC"]),
        ("标准 128k MP3", ["標準 128k MP3", "Standard 128k MP3", "標準 128k MP3", "표준 128k MP3"]),
        ("M4A 标准", ["M4A 標準", "M4A Standard", "M4A 標準", "M4A 표준"]),
        ("音频输出设备", ["音訊輸出裝置", "Audio Output Device", "オーディオ出力デバイス", "오디오 출력 장치"]),
        ("系统默认输出设备", ["系統預設輸出裝置", "System Default Output", "システム既定デバイス", "시스템 기본 출력 장치"]),
        ("默认输出设备", ["預設輸出裝置", "Default Output", "既定デバイス", "기본 출력 장치"]),
        ("切换设备", ["切換裝置", "Switch", "切替", "전환"]),
        ("音量平衡", ["音量平衡", "Sound Check", "サウンドチェック", "음량 자동 조절"]),
        ("输出设备已断开，已暂停播放", ["輸出裝置已中斷連線，已暫停播放", "Output device disconnected. Playback paused.", "出力デバイスが切断されたため、再生を一時停止しました", "출력 기기 연결이 끊겨 재생을 일시 정지했습니다"]),
        ("所选输出设备未连接，已改用系统默认设备", ["所選輸出裝置未連接，已改用系統預設裝置", "Selected output device is not connected. Using the system default.", "選択した出力デバイスが未接続のため、システムの既定デバイスを使用します", "선택한 출력 기기가 연결되어 있지 않아 시스템 기본 기기를 사용합니다"]),
        ("仅更改本应用的输出设备", ["僅更改本應用程式的輸出裝置", "Changes the output of this app only", "このアプリの出力先のみ変更します", "이 앱의 출력 기기만 변경합니다"]),
        ("连续多首歌曲无法播放，已停止", ["連續多首歌曲無法播放，已停止", "Several songs in a row could not be played. Playback stopped.", "連続して複数の曲を再生できなかったため、停止しました", "여러 곡을 연속으로 재생할 수 없어 중지했습니다"]),
        ("歌曲交叉渐入渐出", ["歌曲交叉漸入漸出", "Crossfade Songs", "クロスフェード", "크로스페이드"]),

        ("歌词显示与动效", ["歌詞顯示與動效", "Lyrics Display & Motion", "歌詞表示とアニメーション", "가사 표시 및 애니메이션"]),
        ("歌词页面刷新率", ["歌詞頁面更新率", "Lyrics Refresh Rate", "歌詞画面リフレッシュレート", "가사 화면 주사율"]),
        ("可视化与动态封面", ["視覺化與動態封面", "Visualizer & Motion Art", "ビジュアライザと動的アート", "시각화 및 모션 커버"]),
        ("可视化页面刷新率", ["視覺化頁面更新率", "Visualizer Refresh Rate", "ビジュアライザ更新レート", "시각화 화면 주사율"]),
        ("自适应 [60/72]", ["自適應 [60/72]", "Adaptive [60/72]", "自動 [60/72]", "자동 [60/72]"]),
        ("垂直同步", ["垂直同步", "VSync", "VSync", "수직동기화"]),
        ("自定义", ["自訂", "Custom", "カスタム", "사용자 지정"]),
        ("默认关闭（窗口失去焦点仍满帧渲染）；开启后失焦自动切换为 60/72 自适应省电", [
            "預設關閉（視窗失去焦點仍滿幀算繪）；開啟後失焦自動切換為 60/72 自適應省電",
            "Off by default (full FPS even unfocused); enable to drop to 60/72 Adaptive for power saving",
            "既定オフ（非アクティブでもフルFPS）。オンで省電力モードへ自動切替",
            "기본 꺼짐(비활성 시에도 최대 FPS 유지). 켜면 60/72 절전 모드로 자동 전환"
        ]),
        ("西文歌词按词律动", ["西文歌詞按詞律動", "Latin Word-by-Word Motion", "欧文歌詞を単語単位でアニメーション", "영문 가사 단어 단위 모션"]),
        ("英文以完整单词为单位扫光与上浮，关闭后按单字母细分", [
            "英文以完整單字為單位掃光與上浮，關閉後按單字母細分",
            "Sweep glow & lift per whole word for Latin lyrics; turn off for per-letter animation",
            "英単語単位で光と浮き上がりを描画（オフで1文字単位）",
            "영문 가사를 단어 단위로 강조 및 모션 처리 (끄면 글자 단위)"
        ]),
        ("自动检测歌词强调", ["自動偵測歌詞強調", "Auto Emphasis Detection", "強調フレーズ自動検出", "강조 가사 자동 감지"]),
        ("开启时对长拖音自动触发光效；关闭仅保留歌词原标记强调", [
            "開啟時對長拖音自動觸發光效；關閉僅保留歌詞原標記強調",
            "Automatically adds glow on long sustained notes; off keeps explicit lyric emphasis tags only",
            "長い伸ばし音に自動で光彩を付与（オフで元タグのみ）",
            "긴 여음에 자동으로 빛 효과 적용 (끄면 원본 강조 태그만 유지)"
        ]),
        ("歌词进度边界弹性波浪", ["歌詞進度邊界彈性波浪", "Frontier Elastic Wave", "進捗フロンティア弾性ウェーブ", "가사 경계 탄성 웨이브"]),
        ("沿高亮前沿微倾上浮防中文字割裂，关闭则整字整体上浮", [
            "沿高亮前沿微傾上浮防中文字割裂，關閉則整字整體上浮",
            "Smooth frontier tilt-lift that prevents CJK glyph tearing; off lifts whole characters uniformly",
            "ハイライト境界に沿って滑らかに傾き上昇（文字割れを防止）",
            "강조 경계를 따라 부드럽게 상승하여 글자 깨짐을 방지합니다"
        ]),
        ("开启后减轻背景模糊以保留流动封面轮廓；关闭为默认柔和扩散流光", [
            "開啟後減輕背景模糊以保留流動封面輪廓；關閉為預設柔和擴散流光",
            "Lighter blur that preserves flowing cover contours; off uses soft diffused aurora glow",
            "ぼかしを弱めてジャケットの流動感を強調（オフで柔らかなオーロラ）",
            "블러를 줄여 앨범 커버의 유동적인 윤곽을 유지합니다"
        ]),
        ("末尾停留整词渐亮", ["末尾停留整詞漸亮", "End-Hold Full-Word Glow", "語尾ホールド全体発光", "끝 머무름 전체 발광"]),
        ("高亮进度停在强调字词末尾时，整词发光逐渐增强至前沿亮度", [
            "高亮進度停在強調字詞末尾時，整詞發光逐漸增強至前沿亮度",
            "Gradually brightens the entire emphasized word while holding at its trailing boundary",
            "強調ワードの末尾で一時停止中、単語全体の発光を徐々に強めます",
            "강조 단어 끝에 머무를 때 단어 전체의 빛이 점진적으로 밝아집니다"
        ]),
        ("未唱歌词轻度降采样节能", ["未唱歌詞輕度降採樣節能", "Downsample Inactive Lyrics", "未再生歌詞の軽量ダウンサンプリング", "비활성 가사 저전력 다운샘플링"]),
        ("关闭为原生 1× 高清景深模糊；开启后未唱行 0.75× 渲染节能", [
            "關閉為原生 1× 高清景深模糊；開啟後未唱行 0.75× 算繪節能",
            "Off renders crisp 1× depth-of-field blur; on renders inactive lines at 0.75× to save GPU power",
            "オフで1×高精細ぼかし、オンで非アクティブ行を0.75×描画して省電力化",
            "끄면 1× 선명한 심도 블러, 켜면 비활성 행을 0.75×로 렌더링해 GPU 절약"
        ]),
        ("歌词页沉浸模式", ["歌詞頁沉浸模式", "Lyrics Immersive Mode", "歌詞没入モード", "가사 몰입 모드"]),
        ("开启后隐藏歌词页四角所有控件，仅保留背景、封面、播放控制与歌词；鼠标移近角落自动渐显", [
            "開啟後隱藏歌詞頁四角所有控制項，僅保留背景、封面、播放控制與歌詞；滑鼠移近角落自動漸顯",
            "Hides all corner chrome on the lyrics screen, keeping only cover, playback, lyrics & aurora; hover near a corner to reveal",
            "四隅のUIを非表示にして背景・ジャケット・再生・歌詞のみを表示（カーソル接近で自動表示）",
            "네 모서리 UI를 숨기고 배경·커버·재생 컨트롤·가사만 표시 (마우스 접근 시 자동 표시)"
        ]),
        ("非强调歌词附加发光 / 放大", ["非強調歌詞附加發光 / 放大", "Non-Emphasis Glow / Scale", "通常歌詞の発光・拡大", "일반 가사 발광 / 확대"]),
        ("默认仅上浮，仅强调词句高亮放大与发光", [
            "預設僅上浮，僅強調詞句高亮放大與發光",
            "Subtle lift only by default; glow & scale reserved for emphasized phrases",
            "既定では浮き上がりのみ。強調フレーズに発光・拡大を適用",
            "기본은 상승 모션만 적용되며 강조 구절에만 발광/확대가 적용됩니다"
        ]),
        ("关闭（默认）", ["關閉（預設）", "Off (Default)", "オフ（既定）", "꺼짐 (기본)"]),
        ("仅发光", ["僅發光", "Glow Only", "発光のみ", "발광만"]),
        ("仅放大", ["僅放大", "Scale Only", "拡大のみ", "확대만"]),
        ("发光 + 放大", ["發光 + 放大", "Glow + Scale", "発光＋拡大", "발광 + 확대"]),
        ("动态封面（实验性）", ["動態封面（實驗性）", "Motion Artwork", "モーションアートワーク", "모션 아트워크"]),
        ("仅在主页与歌词页启用纯 Win32 硬件解码动态封面，新发现与广播保持静态高清封面", [
            "僅在首頁與歌詞頁啟用純 Win32 硬體解碼動態封面，新發現與廣播保持靜態高清封面",
            "Hardware-decoded animated album covers on Home, Album/Playlist Detail & Lyrics; static HD covers elsewhere",
            "ホーム・詳細・歌詞画面でハードウェアデコード動的カバーを再生",
            "홈, 상세 페이지 및 가사 화면에서 하드웨어 디코딩 모션 커버 재생"
        ]),
        ("实时频谱播放图标", ["即時頻譜播放圖示", "Live EQ Icon Spectrum", "リアルタイムEQアイコン", "실시간 스펙트럼 아이콘"]),
        ("未打开可视化页时，播放封面五条竖线与侧栏可视化图标仍随实际音频实时跳动；关闭可停用后台采样", [
            "未開啟視覺化頁時，播放封面五條豎線與側欄視覺化圖示仍隨實際音訊即時跳動；關閉可停用背景採樣",
            "Animates playing cover bars & sidebar Visualizer icon to live audio even when Visualizer is closed",
            "ビジュアライザ非表示時も再生バーとアイコンを実音声に連動（オフでバックグラウンド計測停止）",
            "시각화 페이지가 닫혀 있어도 커버 이퀄라이저와 아이콘이 실시간 오디오에 반응합니다"
        ]),
        ("歌词页封面清晰度", ["歌詞頁封面清晰度", "Lyrics Cover Clarity", "歌詞画面のカバー画質", "가사 화면 커버 선명도"]),
        ("开启压缩", ["開啟壓縮", "Compressed", "圧縮オン", "압축 켜기"]),
        ("关闭压缩", ["關閉壓縮", "Uncompressed", "圧縮オフ", "압축 끄기"]),

        ("外观、性能与内存", ["外觀、效能與記憶體", "Appearance, Performance & Memory", "外観・パフォーマンス・メモリ", "외관, 성능 및 메모리"]),
        ("沉浸式窗口边框圆角", ["沉浸式視窗邊框圓角", "Window Corner Radius", "ウィンドウ角丸半径", "창 모서리 둥글기"]),
        ("液态玻璃材质", ["液態玻璃材質", "Liquid Glass Material", "リキッドガラス質感", "리퀴드 글래스 재질"]),
        ("液态玻璃风格", ["液態玻璃風格", "Liquid Glass Style", "Liquid Glass のスタイル", "리퀴드 글래스 스타일"]),
        ("液态玻璃不透明度", ["液態玻璃不透明度", "Liquid Glass Opacity", "Liquid Glass の不透明度", "리퀴드 글래스 불투명도"]),
        ("背景模糊散光", ["背景模糊散光", "Background Blur Scatter", "背景ぼかし散光", "배경 블러 산광"]),
        ("开启宽范围环境模糊散光，关闭后画面更通透锐利", [
            "開啟寬範圍環境模糊散光，關閉後畫面更通透銳利",
            "Enables wide ambient diffuse blur scatter; turn off for crisper, clearer glass",
            "広範囲の拡散ぼかし散光を有効化（オフにするとより透明でシャープな表示）",
            "넓은 범위의 환경 확산 블러를 켭니다. 끄면 더 맑고 선명해집니다"
        ]),
        ("滚轮或拖动预览页 · 实时对比折射、模糊与散光", [
            "滾輪或拖動預覽頁 · 即時對比折射、模糊與散光",
            "Scroll or drag preview · compare refraction, blur, and scatter live",
            "スクロール／ドラッグでプレビュー · 屈折・ぼかし・散光をリアルタイム比較",
            "미리 보기 스크롤/드래그 · 굴절, 블러, 산광 실시간 비교"
        ]),
        ("清透", ["清透", "Clear", "クリア", "투명"]),
        ("厚实", ["厚實", "Tinted", "濃密", "불투명"]),
        ("环形主楼", ["環形主樓", "Main Ring", "環状本棟", "원형 본관"]),
        ("原生橡树", ["原生橡樹", "Native Oaks", "自生オーク", "자생 참나무"]),
        ("清洁能源", ["清潔能源", "Clean Energy", "再生可能エネルギー", "청정 에너지"]),
        ("曲面玻璃与自然采光", ["曲面玻璃與自然採光", "Curved Glass & Daylight", "曲面ガラスと自然光", "곡면 유리와 자연광"]),
        ("悬挑白色屋檐与深色竖框映照晴空与草坪，为液态玻璃提供丰富明暗边界折射。", [
            "懸挑白色屋簷與深色豎框映照晴空與草坪，為液態玻璃提供豐富明暗邊界折射。",
            "Cantilevered white overhangs and dark mullions mirror sky and lawn, showcasing edge refraction.",
            "白い庇とダークマリオンが空と芝生を映し、エッジ屈折の境界を際立たせます。",
            "캔틸레버 지붕과 어두운 프레임이 하늘과 잔디를 비추어 가장자리 굴절을 선명하게 보여줍니다."
        ]),
        ("彩虹拱门与中央林地", ["彩虹拱門與中央林地", "Rainbow Arch & Courtyard", "レインボーアーチと中庭", "무지개 아치와 안뜰"]),
        ("高饱和彩虹光谱与水面倒影穿行于浮层玻璃背后，直观呈现模糊半径与散光效果。", [
            "高飽和彩虹光譜與水面倒影穿行於浮層玻璃背後，直觀呈現模糊半徑與散光效果。",
            "Vivid spectrum bands and pond reflections glide beneath floating glass to highlight blur and scatter.",
            "鮮やかな虹色のアーチと水面の反射がガラス背後を流れ、ぼかしと散光の違いを体感できます。",
            "선명한 무지개 스펙트럼과 연못 반영이 유리 뒤로 지나가며 블러와 산광 차이를 보여줍니다."
        ]),
        ("滑动对比亮部、暗部与高饱和色彩下的折射、模糊与散光表现", [
            "滑動對比亮部、暗部與高飽和色彩下的折射、模糊與散光表現",
            "Scroll to compare refraction, blur, and scatter over bright, dark, and vivid backdrops",
            "明部・暗部・高彩度の背景上で屈折・ぼかし・散光を比較できます",
            "밝고 어둡거나 선명한 배경 위에서 굴절, 블러, 산광을 비교해 보세요"
        ]),
        ("实时预览液态玻璃在明亮天空、建筑与文字上的折射和通透表现", [
            "即時預覽液態玻璃在明亮天空、建築與文字上的折射與通透表現",
            "Live preview of Liquid Glass refraction and clarity across sky, architecture, and text",
            "明るい空・建築・テキスト越しに Liquid Glass の屈折と透明度をリアルタイム表示",
            "밝은 하늘, 건축물, 텍스트 위에서 리퀴드 글래스 굴절과 투명도를 실시간 미리 보기"
        ]),
        ("加利福尼亚州库比蒂诺 · 环形生态园区", [
            "加利福尼亞州庫比蒂諾 · 環形生態園區",
            "Cupertino, California · Circular Campus",
            "カリフォルニア州クパチーノ · 環状キャンパス",
            "캘리포니아주 쿠퍼티노 · 원형 캠퍼스"
        ]),
        ("环形曲面玻璃与大片原生橡树林融为一体，自然日光穿透通透立面，展现层次丰富的折射与模糊质感。", [
            "環形曲面玻璃與大片原生橡樹林融為一體，自然日光穿透通透立面，展現層次豐富的折射與模糊質感。",
            "Curved glass canopies meet native California oaks, letting natural daylight reveal layered refraction and frosted depth.",
            "湾曲したガラスファサードとカリフォルニアのオーク林が調和し、自然光が豊かな屈折と柔らかなぼかしを映し出します。",
            "곡면 유리 캐노피와 캘리포니아 참나무 숲이 어우러져 자연광 속에서 다층적인 굴절과 블러 질감을 보여줍니다."
        ]),
        ("自适应", ["自適應", "Adaptive", "自動", "자동"]),
        ("清澈通透", ["清澈通透", "Clear", "クリア", "투명"]),
        ("柔和磨砂", ["柔和磨砂", "Frosted", "フロスト", "반투명"]),
        ("光学折射强度", ["光學折射強度", "Optical Refraction", "光学屈折の強さ", "광학 굴절 강도"]),
        ("边缘色散强度", ["邊緣色散強度", "Edge Dispersion", "エッジ色収差の強さ", "가장자리 색분산 강도"]),
        ("默认关闭；开启后侧栏与控件启用实时折射与流光边", [
            "預設關閉；開啟後側欄與控制項啟用即時折射與流光邊",
            "Off by default; enables live backdrop refraction and specular rims on sidebar & floating controls",
            "既定オフ。オンでサイドバーとボタンにリアルタイム屈折ガラスを適用",
            "기본 꺼짐. 켜면 사이드바와 컨트롤에 실시간 굴절 유리 효과를 적용합니다"
        ]),
        ("减弱动态效果", ["減弱動態效果", "Reduce Motion", "視差効果を減らす", "동작 줄이기"]),
        ("收敛弹簧、封面展开与粒子运动（不影响歌词页流光背景）", [
            "收斂彈簧、封面展開與粒子運動（不影響歌詞頁流光背景）",
            "Dampens springs, cover transitions & particle motion (preserves lyrics aurora background)",
            "スプリング・展開アニメ・粒子を抑制（歌詞背景のオーロラは維持）",
            "스프링, 커버 전환 및 파티클 동작을 줄입니다 (가사 오로라 배경 유지)"
        ]),
        ("降低透明度", ["降低透明度", "Reduce Transparency", "透明度を下げる", "투명도 줄이기"]),
        ("将侧栏与浮层切换为纯色表面（不影响歌词页流光背景）", [
            "將側欄與浮層切換為純色表面（不影響歌詞頁流光背景）",
            "Switches sidebar & popovers to solid surfaces (preserves lyrics aurora background)",
            "サイドバーやポップオーバーを不透明表示に変更（歌詞オーロラ背景は維持）",
            "사이드바와 팝오버를 불투명 표면으로 전환합니다 (가사 오로라 배경 유지)"
        ]),
        ("增强内存释放", ["增強記憶體釋放", "Reduce Memory Use", "メモリ使用量を減らす", "메모리 사용량 줄이기"]),
        ("高频回收封面/缓存并压缩工作集（推荐与减弱动态效果一并开启）", [
            "高頻回收封面/快取並壓縮工作集（推薦與減弱動態效果一併開啟）",
            "Frequently trims artwork/GPU caches & working set to minimize RAM usage",
            "アートワーク・GPUキャッシュとワーキングセットを積極的に解放して省メモリ化",
            "커버·GPU 캐시와 작업 집합을 자주 정리하여 메모리 사용량을 최소화합니다"
        ]),

        // --- Spatial Audio Disclosure ---
        ("空间音频与声场选项", ["空間音訊與聲場選項", "Spatial Audio & Soundstage", "空間オーディオと音場設定", "공간 음향 및 사운드스테이지"]),
        ("杜比全景声", ["杜比全景聲", "Dolby Atmos", "Dolby Atmos", "Dolby Atmos"]),
        ("自动", ["自動", "Auto", "自動", "자동"]),
        ("始终开启", ["始終開啟", "Always On", "常にオン", "항상 켜기"]),
        ("关闭", ["關閉", "Off", "オフ", "끔"]),
        ("对立体声信号进行外化头影与早期反射渲染（需两路可用输出端点）", [
            "對立體聲訊號進行外化頭影與早期反射算繪（需兩路可用輸出端點）",
            "Externalizes stereo audio with HRTF head-shadow & early reflections (requires 2 endpoints)",
            "ステレオ信号にHRTF頭部伝達関数と初期反射を適用",
            "스테레오 신호에 HRTF 및 초기 반사 공간 렌더링 적용"
        ]),
        ("直通对比", ["直通對比", "Bypass A/B", "バイパス比較", "바이패스 비교"]),
        ("声场风味预设", ["聲場風味預設", "Spatial Presets", "音場プリセット", "음장 프리셋"]),
        ("影院空间", ["影院空間", "Cinema", "シネマ", "시네마"]),
        ("近场监听", ["近場監聽", "Nearfield", "ニアフィールド", "니어필드"]),
        ("音乐厅", ["音樂廳", "Concert Hall", "コンサートホール", "콘서트홀"]),
        ("人声聚焦", ["人聲聚焦", "Intimate Vocal", "ボーカル重視", "보컬 포커스"]),

        // --- About & Updates ---
        ("关于与更新", ["關於與更新", "About & Updates", "情報とアップデート", "정보 및 업데이트"]),
        ("支持者与贡献者", ["支持者與貢獻者", "Supporters & Contributors", "サポーターと貢献者", "후원자 및 기여자"]),
        ("支持项目", ["支持專案", "Support the Project", "プロジェクトを支援", "프로젝트 후원"]),
        ("刷新", ["重新整理", "Refresh", "更新", "새로고침"]),
        ("加载中...", ["載入中…", "Loading…", "読み込み中…", "불러오는 중…"]),
        ("重试", ["重試", "Retry", "再試行", "다시 시도"]),
        ("正在获取支持者列表...", ["正在取得支持者清單…", "Fetching supporters…", "サポーター一覧を取得中…", "후원자 목록을 불러오는 중…"]),
        ("暂无支持者数据", ["暫無支持者資料", "No supporter data yet", "サポーターデータがありません", "후원자 데이터가 없습니다"]),
        ("贡献者", ["貢獻者", "Contributor", "貢献者", "기여자"]),
        ("赞助者", ["贊助者", "Supporter", "サポーター", "후원자"]),
        ("捐献者", ["捐獻者", "Donator", "寄付者", "기부자"]),
        ("通过爱发电支持项目", ["透過愛發電支持專案", "Support on Afdian", "Afdian で支援する", "Afdian에서 후원하기"]),
        ("检查更新", ["檢查更新", "Check Updates", "更新確認", "업데이트 확인"]),
        ("正在检查…", ["正在檢查…", "Checking…", "確認中…", "확인 중…"]),
        ("GitHub 仓库", ["GitHub 儲存庫", "GitHub Repo", "GitHub リポジトリ", "GitHub 저장소"]),
        ("切换平台", ["切換平台", "Switch Platform", "プラットフォーム切替", "플랫폼 전환"]),
        ("AM 网页", ["AM 網頁", "AM Web", "AM Web", "AM 웹"]),
        ("自定义音源", ["自訂音源", "Custom Source", "カスタム音源", "사용자 지정 음원"]),
        ("浅色模式", ["淺色模式", "Light Mode", "ライトモード", "라이트 모드"]),
        ("深色模式", ["深色模式", "Dark Mode", "ダークモード", "다크 모드"]),
        ("打开设置", ["開啟設定", "Open Settings", "設定を開く", "설정 열기"]),
        ("播放错误诊断", ["播放錯誤診斷", "Playback Diagnostics", "再生エラー診断", "재생 오류 진단"]),
        ("点击「检查更新」向 GitHub Releases 查询最新版本", [
            "點擊「檢查更新」向 GitHub Releases 查詢最新版本",
            "Click 'Check Updates' to query the latest release on GitHub Releases",
            "「更新確認」をクリックして GitHub Releases の最新版を確認",
            "'업데이트 확인'을 눌러 GitHub Releases의 최신 버전을 확인하세요"
        ]),
        ("歌词动效与同步参考了 LyricsBlossom 及其作者分享的资料", [
            "歌詞動效與同步參考了 LyricsBlossom 及其作者分享的資料",
            "Lyrics motion & sync inspired by LyricsBlossom and its author's technical insights",
            "歌詞アニメーションは LyricsBlossom の設計思想を参考にしています",
            "가사 모션 및 동기화는 LyricsBlossom의 설계를 참고했습니다"
        ]),

        // --- Visualizer Modes, Audio Inspector & Badges ---
        ("音质分析", ["音質分析", "Audio Quality", "音質分析", "음질 분석"]),
        ("声场", ["聲場", "Soundstage", "音場", "음장"]),
        ("AudioLink", ["AudioLink", "AudioLink", "AudioLink", "AudioLink"]),
        ("声链脉冲", ["聲鏈脈衝", "AudioLink", "AudioLink", "오디오링크"]),
        ("曲面舞台", ["曲面舞台", "Curved Stage", "曲面ステージ", "커브드 스테이지"]),
        ("大屏 · 色弦波浪", ["大屏 · 色弦波浪", "Wall · ColorChord", "大画面 · 色弦波", "월 · 컬러코드"]),
        ("大屏 · 频谱柱阵", ["大屏 · 頻譜柱陣", "Wall · Spectrum", "大画面 · スペクトル", "월 · 스펙트럼"]),
        ("大屏 · 脉冲矩阵", ["大屏 · 脈衝矩陣", "Wall · Pulse Grid", "大画面 · パルス格子", "월 · 펄스 매트릭스"]),
        ("大屏 · 星云等高", ["大屏 · 星雲等高", "Wall · Contour", "大画面 · 等高星雲", "월 · 성운 등고선"]),
        ("背景随音乐律动", ["背景隨音樂律動", "Background Follows Music", "背景を音楽に連動", "배경을 음악에 맞춤"]),
        ("画面样式", ["畫面樣式", "Appearance", "表示スタイル", "화면 스타일"]),
        ("控制棒阵", ["控制棒陣", "Control Rods", "制御棒アレイ", "제어봉 배열"]),
        ("脉冲隧道", ["脈衝隧道", "Pulse Tunnel", "パルストンネル", "펄스 터널"]),
        ("声链地形", ["聲鏈地形", "Chrono Terrain", "クロノ地形", "크로노 지형"]),
        ("色弦矩阵", ["色弦矩陣", "ColorChord Matrix", "色弦マトリクス", "컬러코드 매트릭스"]),
        ("纯线波纹", ["純線波紋", "Minimal Lines", "ミニマルライン", "미니멀 라인"]),
        ("等高线谱", ["等高線譜", "Contour Lines", "等高線スペクトル", "등고선 스펙트럼"]),
        ("同心圆脉冲", ["同心圓脈衝", "Concentric Rings", "同心円パルス", "동심원 펄스"]),
        ("氛围灯影", ["氛圍燈影", "Ambient Lights", "アンビエントライト", "앰비언트 라이트"]),
        ("副歌", ["副歌", "Chorus", "サビ", "후렴"]),
        ("副歌检测", ["副歌偵測", "Chorus Detection", "サビの検出", "후렴 감지"]),
        ("副歌响应", ["副歌響應", "Chorus Response", "サビへの反応", "후렴 반응"]),
        ("副歌 · 神经模型", ["副歌 · 神經模型", "Chorus · Neural", "サビ · 神経モデル", "후렴 · 신경망"]),
        ("副歌 · 启发式", ["副歌 · 啟發式", "Chorus · Heuristic", "サビ · 経験則", "후렴 · 휴리스틱"]),
        ("神经模型", ["神經模型", "Neural", "神経モデル", "신경망"]),
        ("启发式", ["啟發式", "Heuristic", "経験則", "휴리스틱"]),
        ("响应 · 激进", ["響應 · 激進", "Response · Fast", "反応 · 積極", "반응 · 빠름"]),
        ("响应 · 保守", ["響應 · 保守", "Response · Steady", "反応 · 安定", "반응 · 안정"]),
        ("激进", ["激進", "Fast", "積極", "빠름"]),
        ("保守", ["保守", "Steady", "安定", "안정"]),
        ("主半圆声场", ["主半圓聲場", "Primary Soundstage", "メイン半円音場", "메인 반원 음장"]),
        ("360° 李萨如", ["360° 李薩如", "360° Lissajous", "360° リサージュ", "360° 리사주"]),
        ("频段玫瑰图", ["頻段玫瑰圖", "Frequency Rose", "帯域ローズ", "주파수 로즈"]),
        ("声像瀑布", ["聲像瀑布", "Pan Waterfall", "定位ウォーターフォール", "팬 워터폴"]),
        ("分频相位与声宽", ["分頻相位與聲寬", "5-Band Phase & Width", "帯域別位相・音幅", "5밴드 위상·음폭"]),
        ("五频段", ["五頻段", "5-Band", "5帯域", "5밴드"]),
        ("声宽", ["聲寬", "Width", "音幅", "음폭"]),
        ("频谱与示波", ["頻譜與示波", "Spectrum & Scope", "スペクトラム", "스펙트럼"]),
        ("声场图", ["聲場圖", "Soundstage", "音場マップ", "사운드스테이지"]),
        ("反应堆芯", ["反應堆芯", "Reactor Core", "リアクター", "리액터 코어"]),
        ("律动圆环", ["律動圓環", "Rhythm Ring", "リズムリング", "리듬 링"]),
        ("XP 波形", ["XP 波形", "XP Bars", "XP バー", "XP 바"]),
        ("XP 炼金", ["XP 煉金", "XP Alchemy", "XP アルケミー", "XP 알케미"]),
        ("云析仪表", ["雲析儀表", "Analysis Deck", "解析デッキ", "분석 덱"]),
        ("丝绸波纹", ["絲綢波紋", "Silk & Pool", "シルク波紋", "실크 파문"]),
        ("时计星轨", ["時計星軌", "Pendolo", "時計星軌", "시계 궤도"]),
        ("绘光舞台", ["繪光舞台", "Lumiere Stage", "光彩ステージ", "루민 스테이지"]),
        ("海洋薄雾", ["海洋薄霧", "Ocean Mist", "オーシャンミスト", "오션 미스트"]),
        ("火焰风暴", ["火焰風暴", "Fire Storm", "ファイアストーム", "파이어 스톰"]),
        ("经典绿条 (WMP10)", ["經典綠條 (WMP10)", "Classic Bars (WMP10)", "クラシックバー (WMP10)", "클래식 바 (WMP10)"]),
        ("经典绿条 (WMP9)", ["經典綠條 (WMP9)", "Classic Bars (WMP9)", "クラシックバー (WMP9)", "클래식 바 (WMP9)"]),
        ("复古示波", ["復古示波", "Retro Scope", "レトロスコープ", "레트로 스코프"]),
        ("随机炼金", ["隨機煉金", "Random Alchemy", "ランダム錬金", "랜덤 알케미"]),
        ("漩涡流丝", ["漩渦流絲", "Swirl Silk", "渦巻きシルク", "소용돌이 실크"]),
        ("万花镜影", ["萬花鏡影", "Kaleidoscope", "万華鏡", "만화경"]),
        ("织带星芒", ["織帶星芒", "Comb Ribbon", "リボン星芒", "리본 성망"]),
        ("丝绸流光", ["絲綢流光", "Silk Sheen", "シルク流光", "실크 광택"]),
        ("夏日波纹", ["夏日波紋", "Summer Pool", "サマープール", "여름 물결"]),
        ("隐现像素", ["隱現像素", "Latent Dither", "レイテント粒子", "레이턴트 픽셀"]),
        ("立体声频谱", ["立體聲頻譜", "Stereo Spectrum", "ステレオスペクトラム", "스테레오 스펙트럼"]),
        ("频谱瀑布", ["頻譜瀑布", "Spectrogram", "スペクトログラム", "스펙트로그램"]),
        ("响度曲线", ["響度曲線", "Loudness Curve", "ラウドネス曲線", "라우드니스 곡선"]),
        ("声道平衡", ["聲道平衡", "Stereo Balance", "チャンネルバランス", "스테레오 밸런스"]),
        ("相位相关", ["相位相關", "Phase Correlation", "位相相関", "위상 상관"]),
        ("低频", ["低頻", "Low", "低域", "저음"]),
        ("中频", ["中頻", "Mid", "中域", "중음"]),
        ("高频", ["高頻", "High", "高域", "고음"]),
        ("系统声音 (System)", ["系統聲音 (System)", "System Audio", "システム音声", "시스템 오디오"]),
        ("采样中", ["採樣中", "Sampling", "計測中", "샘플링 중"]),
        ("分析中", ["分析中", "Analyzing", "分析中", "분석 중"]),
        ("分析中...", ["分析中…", "Analyzing…", "分析中…", "분석 중…"]),
        ("正在监听系统音频流", ["正在監聽系統音訊串流", "Monitoring system audio stream", "システム音声ストリームを監視中", "시스템 오디오 스트림 모니터링 중"]),
        ("冻结", ["凍結", "Freeze", "一時停止", "정지"]),
        ("恢复", ["恢復", "Resume", "再開", "재개"]),
        ("重测", ["重測", "Reset", "リセット", "재측정"]),
        ("自动清零", ["自動清零", "Auto Reset", "自動リセット", "자동 초기화"]),
        ("保持", ["保持", "Hold", "保持", "유지"]),
        ("单色", ["單色", "Mono", "単色", "단색"]),
        ("低", ["低", "Low", "低", "낮음"]),
        ("中低", ["中低", "Low", "中低", "중저"]),
        ("中", ["中", "Medium", "中", "중간"]),
        ("中高", ["中高", "High", "中高", "중고"]),
        ("高", ["高", "High", "高", "높음"]),
        ("慢速", ["慢速", "Slow", "低速", "느림"]),
        ("加快", ["加快", "Fast", "高速", "빠름"]),
        ("高解析度无损", ["高解析度無損", "Hi-Res Lossless", "ハイレゾロスレス", "고해상도 무손실"]),
        ("无损", ["無損", "Lossless", "ロスレス", "무손실"]),
        ("无损 Lossless", ["無損 Lossless", "Lossless", "ロスレス", "무손실"]),
        ("CD 无损", ["CD 無損", "CD Lossless", "CD ロスレス", "CD 무손실"]),
        ("无损 PCM", ["無損 PCM", "Lossless PCM", "ロスレス PCM", "무손실 PCM"]),
        ("无损音频", ["無損音訊", "Lossless Audio", "ロスレスオーディオ", "무손실 오디오"]),
        ("高码率有损", ["高碼率有損", "High-Bitrate Lossy", "高ビットレート非可逆", "고비트레이트 손실"]),
        ("标准有损", ["標準有損", "Standard Lossy", "標準非可逆", "표준 손실"]),
        ("中等有损", ["中等有損", "Medium Lossy", "中ビットレート非可逆", "중간 손실"]),
        ("低码率有损", ["低碼率有損", "Low-Bitrate Lossy", "低ビットレート非可逆", "저비트레이트 손실"]),
        ("声学段落", ["聲學段落", "Acoustic Passage", "アコースティック区間", "어쿠스틱 구간"]),
        ("2.0 立体声", ["2.0 立體聲", "2.0 Stereo", "2.0 ステレオ", "2.0 스테레오"]),
        ("16ch JOC 空间音频", ["16ch JOC 空間音訊", "16ch JOC Spatial", "16ch JOC 空間オーディオ", "16ch JOC 공간 음향"]),
        ("高效省流 AAC", ["高效省流 AAC", "High-Efficiency AAC", "高効率 AAC", "고효율 AAC"]),

        // --- Common Status & Banner Notices ---
        ("已添加到资料库", ["已加入資料庫", "Added to Library", "ライブラリに追加しました", "보관함에 추가되었습니다"]),
        ("已从剪贴板载入同步歌词", ["已從剪貼簿載入同步歌詞", "Loaded synced lyrics from clipboard", "クリップボードから歌詞を読み込みました", "클립보드에서 싱크 가사를 불러왔습니다"]),
        ("未配置 QQ 音乐 Cookie（游客模式可浏览全站并播放免费曲目）", [
            "未設定 QQ 音樂 Cookie（訪客模式可瀏覽全站並播放免費曲目）",
            "Cookie not set (Guest mode can browse catalog & play free tracks)",
            "Cookie未設定（ゲストモードで全曲検索・無料曲再生が可能）",
            "쿠키 미설정 (게스트 모드로 탐색 및 무료 곡 재생 가능)"
        ]),
        ("已连接 Apple Music 账号：将自动逐首匹配曲库歌曲并新建 Apple Music 云端歌单。", [
            "已連結 Apple Music 帳號：將自動逐首配對曲庫歌曲並新建 Apple Music 雲端歌單。",
            "Apple Music connected: tracks will be matched one by one and saved to a new cloud playlist.",
            "Apple Music連携済み：1曲ずつ照合して新しいクラウドプレイリストを作成します。",
            "Apple Music 연결됨: 곡을 하나씩 매칭하여 새 클라우드 플레이리스트로 생성합니다."
        ]),
        ("已开启未命中自动补录：曲库命中的歌曲直接写入云端歌单，未命中歌曲自动下载并转为 ALAC/MP3 导入 Apple Music 资料库。", [
            "已開啟未命中自動補錄：曲庫命中的歌曲直接寫入雲端歌單，未命中歌曲自動下載並轉為 ALAC/MP3 匯入 Apple Music 資料庫。",
            "Fallback auto-upload enabled: matched tracks go to the cloud playlist; unmatched tracks are downloaded, converted to ALAC/MP3, and staged into Apple Music Library.",
            "未一致曲の自動補完オン：一致曲はクラウドプレイリストへ追加し、未一致曲は自動ダウンロード・ALAC/MP3変換してライブラリへ取り込みます。",
            "미일치 곡 자동 보완 켜짐: 일치 곡은 클라우드 플레이리스트에 추가되고, 미일치 곡은 자동 다운로드 후 ALAC/MP3로 변환하여 Apple Music 보관함에 가져옵니다."
        ]),
        ("已连接网易云音乐账号：将自动逐首匹配网易云曲库并新建云端歌单。", [
            "已連結網易雲音樂帳號：將自動逐首配對網易雲曲庫並新建雲端歌單。",
            "NetEase account connected: tracks will be matched and saved to a new NetEase cloud playlist.",
            "NetEase連携済み：1曲ずつ照合して新しいクラウドプレイリストを作成します。",
            "넷이즈 계정 연결됨: 곡을 하나씩 매칭하여 새 클라우드 플레이리스트로 생성합니다."
        ]),
        ("将在 QQ 音乐全库逐首匹配并生成可一键切换直出播放的跨平台队列。", [
            "將在 QQ 音樂全庫逐首配對並產生可一鍵切換直出播放的跨平台佇列。",
            "Matches tracks across QQ Music and builds a ready-to-play cross-platform queue.",
            "QQ Musicから1曲ずつ照合し、そのまま切替再生できるキューを生成します。",
            "QQ 뮤직에서 곡을 매칭하여 바로 전환 재생할 수 있는 큐를 생성합니다."
        ]),
        ("提示：尚未绑定 Apple Music Media-User-Token，请先前往「设置」绑定后再复制。", [
            "提示：尚未綁定 Apple Music Media-User-Token，請先前往「設定」綁定後再複製。",
            "Note: Bind your Apple Music Media-User-Token in Settings before transferring to Apple Music.",
            "ヒント：設定で Apple Music Media-User-Token を登録してから複製してください。",
            "안내: Apple Music으로 복사하려면 먼저 설정에서 Media-User-Token을 등록하세요."
        ]),
        ("提示：尚未登录网易云音乐账号，请先前往「设置」扫码或粘贴 Cookie 登录。", [
            "提示：尚未登入網易雲音樂帳號，請先前往「設定」掃碼或貼上 Cookie 登入。",
            "Note: Sign in to NetEase via QR or Cookie in Settings before transferring to NetEase.",
            "ヒント：設定で NetEase にQRまたはCookieログインしてから複製してください。",
            "안내: 넷이즈로 복사하려면 먼저 설정에서 QR 또는 쿠키로 로그인하세요."
        ]),
        ("若原版 Apple Music 仍遇到点歌秒切、0:00 无声，可点击「一键修复」重置设备身份（自动备份）", [
            "若原版 Apple Music 仍遇到點歌秒切、0:00 無聲，可點擊「一鍵修復」重設裝置身分（自動備份）",
            "If official Apple Music still skips or stalls at 0:00, click 1-Click Repair to reset device identity (auto-backed up)",
            "公式 Apple Music でスキップや 0:00 停止が続く場合、「ワンクリック修復」でデバイスIDをリセット（自動バックアップ）",
            "공식 Apple Music에서 계속 건너뛰거나 0:00에 멈추면 '원클릭 복구'로 기기 ID를 재설정하세요 (자동 백업)"
        ]),
        ("若原版 Apple Music 出现无法播放或秒切，可点击「一键修复」备份并清理重定向", [
            "若原版 Apple Music 出現無法播放或秒切，可點擊「一鍵修復」備份並清理重新導向",
            "If official Apple Music cannot play or skips tracks, click 1-Click Repair to back up and clear redirections",
            "公式 Apple Music が再生できない場合、「ワンクリック修復」でリダイレクトをバックアップ・解除してください",
            "공식 Apple Music이 재생되지 않거나 건너뛰면 '원클릭 복구'로 리디렉션을 백업 후 정리하세요"
        ]),
        ("已读取登录", ["已讀取登入", "Signed In", "ログイン済", "로그인됨"]),
        ("跟随系统", ["跟隨系統", "Auto (System)", "システムに従う", "시스템 자동"]),
        ("一起听", ["一起聽", "Listen Together", "一緒に聴く", "함께 듣기"]),
        ("网易云 · 一起听", ["網易雲 · 一起聽", "NetEase · Listen Together", "NetEase · 一緒に聴く", "넷이즈 · 함께 듣기"]),
        ("创建一起听房间", ["建立一起聽房間", "Create Room", "ルーム作成", "방 만들기"]),
        ("粘贴链接加入", ["貼上連結加入", "Paste Link to Join", "リンク貼付で参加", "링크 붙여넣기 참가"]),
        ("同步手机当前房间", ["同步手機目前房間", "Sync Active Room", "進行中ルーム同期", "진행 중인 방 동기화"]),
        ("私信一起听邀请", ["私訊一起聽邀請", "Inbox Invitations", "DM 招待一覧", "받은 초대 메시지"]),
        ("刷新私信", ["重新整理私訊", "Refresh Inbox", "DM 更新", "새로고침"]),
        ("加入房间", ["加入房間", "Join Room", "参加", "참가"]),
        ("复制邀请链接", ["複製邀請連結", "Copy Invite Link", "招待リンクコピー", "초대 링크 복사"]),
        ("同步房主歌单", ["同步房主歌單", "Sync Queue", "キュー同期", "플레이리스트 동기화"]),
        ("立即校准进度", ["立即校準進度", "Resync Now", "再生位置同期", "지금 동기화"]),
        ("退出 / 结束房间", ["退出 / 結束房間", "Leave / End Room", "退出 / 終了", "나가기 / 종료"]),
        ("前往设置登录", ["前往設定登入", "Sign In in Settings", "設定でログイン", "설정에서 로그인"]),
        ("使用网易云「一起听」需要先登录网易云账号（支持扫码或粘贴 Cookie）。", [
            "使用網易雲「一起聽」需要先登入網易雲帳號（支援掃碼或貼上 Cookie）。",
            "Sign in to your NetEase account (QR or Cookie in Settings) to use Listen Together.",
            "一緒に聴くを使うには NetEase アカウントのログイン（QRまたはCookie）が必要です。",
            "함께 듣기를 사용하려면 설정에서 넷이즈 계정에 로그인하세요."
        ]),
        ("提示：复制好友发来的网易云一起听链接后，直接按 Ctrl+V 或点击「粘贴链接加入」即可与手机端同步听歌。", [
            "提示：複製好友發來的網易雲一起聽連結後，直接按 Ctrl+V 或點擊「貼上連結加入」即可與手機端同步聽歌。",
            "Tip: Copy a friend's NetEase Listen Together link and press Ctrl+V or click Paste Link to sync with their phone.",
            "ヒント：友達の一緒に聴くリンクをコピーして Ctrl+V または「リンク貼付で参加」でスマホと同期再生できます。",
            "팁: 친구의 함께 듣기 링크를 복사한 뒤 Ctrl+V 또는 링크 붙여넣기 참가를 눌러 동기화하세요."
        ]),
        ("暂无私信邀请 · 可点击「创建一起听房间」生成邀请链接发给好友", [
            "暫無私訊邀請 · 可點擊「建立一起聽房間」產生邀請連結發給好友",
            "No inbox invites yet — click Create Room to generate a share link for friends",
            "DM 招待はありません。「ルーム作成」で友達への招待リンクを作成できます",
            "받은 초대가 없습니다. '방 만들기'로 초대 링크를 생성해 친구에게 공유하세요."
        ]),
        ("等待好友通过邀请链接加入房间...", [
            "等待好友透過邀請連結加入房間…",
            "Waiting for friends to join via invite link…",
            "招待リンクからの友達の参加を待機中…",
            "초대 링크로 친구가 입장하길 기다리는 중…"
        ]),
        ("在 AM Light 任意播放一首网易云歌曲，将自动同步到一起听房间队列。", [
            "在 AM Light 任意播放一首網易雲歌曲，將自動同步到一起聽房間佇列。",
            "Play any NetEase song in AM Light to sync it automatically with the room.",
            "AM Light で任意の NetEase 楽曲を再生するとルームに自動同期されます。",
            "AM Light에서 넷이즈 곡을 재생하면 방 대기열에 자동 동기화됩니다."
        ]),
        ("已复制一起听邀请链接，发给好友用网易云打开即可加入", [
            "已複製一起聽邀請連結，發給好友用網易雲開啟即可加入",
            "Invite link copied — send it to friends to join from the NetEase app",
            "招待リンクをコピーしました。友達に送って参加してもらいましょう",
            "초대 링크를 복사했습니다. 친구에게 보내 함께 들어보세요"
        ]),
        ("对方已结束网易云一起听房间", [
            "對方已結束網易雲一起聽房間",
            "Partner ended the Listen Together room",
            "相手が一緒に聴くルームを終了しました",
            "상대방이 함께 듣기 방을 종료했습니다"
        ]),
        ("已退出网易云一起听房间", [
            "已退出網易雲一起聽房間",
            "Left the Listen Together room",
            "一緒に聴くルームを退出しました",
            "함께 듣기 방에서 나갔습니다"
        ]),
        ("粘贴口令/链接加入", ["貼上口令/連結加入", "Paste Code / Link", "コード・リンク貼付", "초대 링크 붙여넣기"]),
        ("创建房间与邀请互关", ["建立房間與邀請互關", "Room & Mutuals", "ルーム・相互フォロー", "방 만들기 · 맞팔 초대"]),
        ("房间控制与互关邀请", ["房間控制與互關邀請", "Room & Mutuals", "ルーム管理・招待", "방 제어 · 맞팔 초대"]),
        ("私信邀请", ["私訊邀請", "Inbox Invites", "DM 招待", "받은 초대"]),
        ("刷新互关", ["重新整理互關", "Refresh Friends", "友達更新", "맞팔 새로고침"]),
        ("邀请一起听", ["邀請一起聽", "Invite", "一緒に聴く招待", "함께 듣기 초대"]),
        ("再次邀请", ["再次邀請", "Re-invite", "再招待", "다시 초대"]),
        ("邀请", ["邀請", "Invite", "招待", "초대"]),
        ("已邀请", ["已邀請", "Invited", "招待済", "초대됨"]),
        ("互关好友", ["互關好友", "Mutual Friend", "相互フォロー", "맞팔 친구"]),
        ("互关 · VIP", ["互關 · VIP", "Mutual · VIP", "相互 · VIP", "맞팔 · VIP"]),
        ("关注 · VIP", ["關注 · VIP", "Following · VIP", "フォロー · VIP", "팔로잉 · VIP"]),
        ("关注好友", ["關注好友", "Following", "フォロー中", "팔로잉"]),
        ("黑胶 VIP", ["黑膠 VIP", "Vinyl VIP", "ブラックVIP", "바이닐 VIP"]),
        ("黑胶 SVIP", ["黑膠 SVIP", "Vinyl SVIP", "ブラックSVIP", "바이닐 SVIP"]),
        ("音乐包", ["音樂包", "Music Pack", "ミュージックパック", "뮤직 팩"]),
        ("普通用户", ["普通使用者", "Free User", "一般ユーザー", "일반 사용자"]),
        ("非 VIP", ["非 VIP", "Non-VIP", "非 VIP", "비 VIP"]),
        ("播放进度已与对方同步", ["播放進度已與對方同步", "Playback is synced with partner", "再生位置を相手と同期しました", "재생 위치가 상대방과 동기화되었습니다"]),
        ("已将进度校准至对方当前位置", ["已將進度校準至對方目前位置", "Synced playhead to partner", "相手の再生位置に合わせました", "상대방 재생 위치로 동기화했습니다"]),
        ("正在解析网易云一起听短链...", ["正在解析網易雲一起聽短鏈…", "Resolving NetEase short link…", "短縮リンクを解析中…", "단축 링크 확인 중…"]),
        ("支持网易云手机口令短链（如 https://163cn.tv/...）、完整分享链接或房间号，可直接按 Ctrl+V 加入。", [
            "支援網易雲手機口令短鏈（如 https://163cn.tv/…）、完整分享連結或房間號，可直接按 Ctrl+V 加入。",
            "Supports NetEase mobile short links (https://163cn.tv/…), full invite URLs, or room IDs. Press Ctrl+V to join.",
            "スマホの短縮リンク (https://163cn.tv/…) や招待URL、ルームIDに対応。Ctrl+V ですぐ参加できます。",
            "모바일 단축 링크(https://163cn.tv/…), 초대 URL, 방 ID를 지원합니다. Ctrl+V로 바로 참가하세요."
        ]),

        // --- Lyrics Menu, Queue, Liquid Glass v2 & Page Cache ---
        ("待播清单", ["待播清單", "Up Next", "再生キュー", "재생 대기열"]),
        ("左侧放大显示", ["左側放大顯示", "Enlarged Left Player", "左側プレイヤー拡大", "왼쪽 플레이어 확대"]),
        ("进入全屏", ["進入全螢幕", "Enter Full Screen", "フルスクリーンにする", "전체 화면으로 보기"]),
        ("退出全屏", ["退出全螢幕", "Exit Full Screen", "フルスクリーンを解除", "전체 화면 종료"]),
        ("全屏显示", ["全螢幕顯示", "Full Screen", "フルスクリーン", "전체 화면"]),
        ("全屏显示 (F11 / Alt+Enter)", [
            "全螢幕顯示 (F11 / Alt+Enter)",
            "Full Screen (F11 / Alt+Enter)",
            "フルスクリーン (F11 / Alt+Enter)",
            "전체 화면 (F11 / Alt+Enter)"
        ]),
        ("退出全屏 (Esc / F11)", [
            "退出全螢幕 (Esc / F11)",
            "Exit Full Screen (Esc / F11)",
            "フルスクリーン解除 (Esc / F11)",
            "전체 화면 종료 (Esc / F11)"
        ]),
        ("歌词偏移", ["歌詞偏移", "Lyrics Offset", "歌詞オフセット", "가사 오프셋"]),
        ("背景风格", ["背景風格", "Backdrop Style", "背景スタイル", "배경 스타일"]),
        ("歌词背景渲染管线", ["歌詞背景算繪管線", "Backdrop Render Pipeline", "背景描画パイプライン", "배경 렌더링 파이프라인"]),
        ("新版高精度", ["新版高精準", "High Precision", "高精度 (新版)", "고정밀 (신형)"]),
        ("经典轻量", ["經典輕量", "Classic Light", "軽量 (クラシック)", "클래식 경량"]),

        // --- Lyrics Font Size, Weight, Italic & Custom Font Import ---
        ("歌词字体大小", ["歌詞字體大小", "Lyrics Font Size", "歌詞フォントサイズ", "가사 글꼴 크기"]),
        ("歌词字体粗细", ["歌詞字體粗細", "Lyrics Font Weight", "歌詞フォントの太さ", "가사 글꼴 굵기"]),
        ("歌词斜体显示", ["歌詞斜體顯示", "Italic Lyrics", "歌詞を斜体表示", "가사 기울임꼴 표시"]),
        ("自定义歌词字体", ["自訂歌詞字體", "Custom Lyrics Font", "カスタム歌詞フォント", "사용자 지정 가사 글꼴"]),
        ("中文歌词字体", ["中文歌詞字體", "Chinese Lyrics Font", "中国語歌詞フォント", "중국어 가사 글꼴"]),
        ("西文歌词字体", ["西文歌詞字體", "Western Lyrics Font", "欧文歌詞フォント", "라틴 문자 가사 글꼴"]),
        ("按语种设置字体", ["依語言設定字體", "Fonts by Language", "言語別フォント", "언어별 글꼴"]),
        ("更多语种", ["更多語言", "More", "その他", "더 보기"]),
        ("搜索语种", ["搜尋語言", "Search languages", "言語を検索", "언어 검색"]),
        ("全部语种", ["全部語言", "All languages", "すべての言語", "모든 언어"]),
        ("常用语种", ["常用語言", "Common", "よく使う言語", "주요 언어"]),
        ("没有匹配的语种", ["找不到相符的語言", "No matching languages", "一致する言語がありません", "일치하는 언어 없음"]),
        ("自定义字体", ["自訂字型", "Custom Font", "カスタムフォント", "사용자 지정 글꼴"]),
        ("导入字体…", ["匯入字型…", "Import Font…", "フォントを読み込む…", "글꼴 가져오기…"]),
        ("恢复默认", ["還原預設", "Restore Defaults", "デフォルトに戻す", "기본값 복원"]),
        ("细体", ["細體", "Light", "細字", "가늘게"]),
        ("常规", ["一般", "General", "一般", "일반"]),
        ("中等", ["中等", "Medium", "中字", "중간"]),
        ("半粗", ["半粗", "Semibold", "準太字", "세미볼드"]),
        ("粗体", ["粗體", "Bold", "太字", "굵게"]),
        ("特粗", ["特粗", "ExtraBold", "特太字", "아주 굵게"]),

        // --- Local Music Redesign ---
        ("播放全部", ["播放全部", "Play All", "すべて再生", "모두 재생"]),
        ("默认", ["預設", "Default", "デフォルト", "기본"]),
        ("排序方式", ["排序方式", "Sort By", "並べ替え", "정렬 기준"]),
        ("播放列表顺序", ["播放列表順序", "Playlist Order", "プレイリスト順", "플레이리스트 순서"]),
        ("专辑顺序", ["專輯順序", "Album Order", "アルバム順", "앨범 순서"]),
        ("默认排序", ["預設排序", "Default Order", "デフォルト順", "기본 순서"]),
        ("年份", ["年份", "Year", "年", "연도"]),
        ("升序", ["升冪", "Ascending", "昇順", "오름차순"]),
        ("降序", ["降冪", "Descending", "降順", "내림차순"]),
        ("歌手", ["歌手", "Artists", "アーティスト", "아티스트"]),
        ("标题", ["標題", "Title", "タイトル", "제목"]),
        ("时长", ["時長", "Duration", "時間", "시간"]),
        ("大小", ["大小", "Size", "サイズ", "크기"]),
        ("添加音频文件到本地列表", ["新增音訊檔案至本機清單", "Add Audio Files to Local List", "音声ファイルをローカル一覧に追加", "로컬 목록에 오디오 파일 추가"]),
        ("添加音频文件", ["新增音訊檔案", "Add Audio Files", "音声ファイルを追加", "오디오 파일 추가"]),
        ("下一首播放", ["下一首播放", "Play Next", "次に再生", "다음에 재생"]),
        ("+ 新建歌单…", ["+ 新增歌單…", "+ New Playlist…", "+ 新規プレイリスト…", "+ 새로운 플레이리스트…"]),
        ("+  新建歌单…", ["+  新增歌單…", "+  New Playlist…", "+  新規プレイリスト…", "+  새로운 플레이리스트…"]),
        ("创建", ["建立", "Create", "作成", "생성"]),
        ("恢复已移除的歌曲", ["還原已移除的歌曲", "Restore Removed Songs", "削除した曲を元に戻す", "제거한 노래 복원"]),
        ("从列表中移除", ["從清單中移除", "Remove from List", "一覧から削除", "목록에서 제거"]),
        ("全选", ["全選", "Select All", "すべて選択", "모두 선택"]),
        ("取消全选", ["取消全選", "Deselect All", "選択解除", "선택 해제"]),
        ("完成", ["完成", "Done", "完了", "완료"]),
        ("选择扫描目录...", ["選擇掃描目錄…", "Choose Scan Folders…", "スキャンフォルダを選択…", "스캔 폴더 선택…"]),
        ("添加文件夹", ["新增資料夾", "Add Folder", "フォルダを追加", "폴더 추가"]),
        ("我的音乐", ["我的音樂", "My Music", "ミュージック", "내 음악"]),
        ("下载", ["下載", "Downloads", "ダウンロード", "다운로드"]),
        ("正在扫描...", ["正在掃描…", "Scanning…", "スキャン中…", "스캔 중…"]),
        ("正在准备可视化…", ["正在準備視覺化…", "Preparing visualizer…", "ビジュアライザーを準備中…", "비주얼라이저 준비 중…"]),
        ("全局媒体快捷键", ["全域媒體快速鍵", "Global Media Shortcuts", "グローバルメディアショートカット", "전역 미디어 단축키"]),
        ("独立于 Windows 媒体键，后台或托盘时直接控制播放", [
            "獨立於 Windows 媒體鍵，於背景或系統匣直接控制播放",
            "Independent of Windows media keys; controls playback from background or tray",
            "Windows メディアキーとは独立して、バックグラウンドやトレイから再生を操作します",
            "Windows 미디어 키와 독립적으로 백그라운드나 트레이에서 재생을 제어합니다"
        ]),
        ("未设置", ["未設定", "Not Set", "未設定", "설정 안 됨"]),
        ("已被占用", ["已被佔用", "In Use", "使用中", "사용 중"]),
        ("兼容模式已生效", [
            "相容模式已生效",
            "Compat Mode Active",
            "互換モード有効",
            "호환 모드 활성화됨"
        ]),
        ("请搭配 Ctrl / Alt / Shift 等修饰键，或使用 F1-F12 / 媒体键", [
            "請搭配 Ctrl / Alt / Shift 等修飾鍵，或使用 F1-F12 / 媒體鍵",
            "Include Ctrl / Alt / Shift, or use F1-F12 / media keys",
            "Ctrl / Alt / Shift と組み合わせるか、F1-F12 / メディアキーを使用してください",
            "Ctrl / Alt / Shift 조합 또는 F1-F12 / 미디어 키를 사용하세요"
        ]),
        ("· 正在匹配封面...", ["· 正在配對封面…", "· Matching covers…", "· カバー照合中…", "· 커버 매칭 중…"]),
        ("管理目录 ▾", ["管理目錄 ▾", "Manage Folders ▾", "フォルダ管理 ▾", "폴더 관리 ▾"]),
        ("管理目录 ›", ["管理目錄 ›", "Manage Folders ›", "フォルダ管理 ›", "폴더 관리 ›"]),
        ("+ 添加文件夹", ["+ 新增資料夾", "+ Add Folder", "+ フォルダを追加", "+ 폴더 추가"]),
        ("音乐来源", ["音樂來源", "Music Sources", "音楽ソース", "음악 소스"]),
        ("尚未添加音乐目录", ["尚未新增音樂目錄", "No music folders added yet", "音楽フォルダがまだ追加されていません", "아직 추가된 음악 폴더가 없습니다"]),
        ("歌词库目录", ["歌詞庫目錄", "Lyrics Folders", "歌詞フォルダ", "가사 라이브러리 폴더"]),
        ("尚未添加歌词库目录", ["尚未新增歌詞庫目錄", "No lyrics folders added yet", "歌詞フォルダがまだ追加されていません", "아직 추가된 가사 폴더가 없습니다"]),
        ("歌单", ["歌單", "Playlists", "プレイリスト", "플레이리스트"]),
        ("筛选本地专辑...", ["篩選本機專輯…", "Filter local albums…", "ローカルアルバムを絞り込む…", "로컬 앨범 필터링…"]),
        ("筛选本地艺人...", ["篩選本機藝人…", "Filter local artists…", "ローカルアーティストを絞り込む…", "로컬 아티스트 필터링…"]),
        ("筛选本地文件夹...", ["篩選本機資料夾…", "Filter local folders…", "ローカルフォルダを絞り込む…", "로컬 폴더 필터링…"]),
        ("筛选本地歌单...", ["篩選本機歌單…", "Filter local playlists…", "ローカルプレイリストを絞り込む…", "로컬 플레이리스트 필터링…"]),
        ("清除筛选", ["清除篩選", "Clear Filter", "絞り込みを解除", "필터 지우기"]),
        ("未找到匹配的本地歌单", ["未找到符合的本機歌單", "No matching local playlists found", "一致するローカルプレイリストが見つかりません", "일치하는 로컬 플레이리스트를 찾을 수 없습니다"]),
        ("暂无本地歌单", ["暫無本機歌單", "No local playlists yet", "ローカルプレイリストがありません", "로컬 플레이리스트가 없습니다"]),

        // --- Universal Playlist JSON Export ---
        ("导出 JSON", ["匯出 JSON", "Export JSON", "JSON 出力", "JSON 내보내기"]),
        ("添加", ["加入", "Add", "追加", "추가"]),
        ("打开", ["開啟", "Open", "開く", "열기"]),
        ("打开专辑", ["開啟專輯", "Open Album", "アルバムを開く", "앨범 열기"]),
        ("打开艺人", ["開啟藝人", "Open Artist", "アーティストを開く", "아티스트 열기"]),
        ("将此项目移到回收站？", ["將此項目移到資源回收筒？", "Move This Item to the Recycle Bin?", "この項目をごみ箱に移動しますか？", "이 항목을 휴지통으로 이동하시겠습니까?"]),
        ("可从 Windows 回收站还原。", ["可從 Windows 資源回收筒還原。", "You can restore it from the Windows Recycle Bin.", "Windows のごみ箱から元に戻せます。", "Windows 휴지통에서 복원할 수 있습니다."]),
        ("移到回收站", ["移到資源回收筒", "Move to Recycle Bin", "ごみ箱に移動", "휴지통으로 이동"]),
        ("无法移到回收站，文件未删除", ["無法移到資源回收筒，檔案未刪除", "Couldn’t move to the Recycle Bin. The file was not deleted.", "ごみ箱に移動できませんでした。ファイルは削除されていません。", "휴지통으로 이동할 수 없습니다. 파일은 삭제되지 않았습니다."]),
        ("添加到本地音乐？", ["加入本地音樂？", "Add to Local Music?", "ローカルミュージックに追加しますか？", "로컬 음악에 추가하시겠습니까?"]),
        ("添加后将扫描文件夹中的歌曲。", ["加入後將掃描資料夾中的歌曲。", "The folder will be scanned for songs.", "追加すると、フォルダ内の曲がスキャンされます。", "추가하면 폴더의 노래를 스캔합니다."]),
        ("粘贴的内容不是有效的 Media-User-Token，未保存", ["貼上的內容不是有效的 Media-User-Token，未儲存", "The pasted text is not a valid Media-User-Token and was not saved", "貼り付けた内容は有効な Media-User-Token ではないため、保存されませんでした", "붙여넣은 내용이 유효한 Media-User-Token이 아니므로 저장하지 않았습니다"]),

        // --- QQ Foreign Track Write Guard ---

        // --- Bilibili Hi-Res Zone ---
        ("Hi-Res 无损专区", ["Hi-Res 無損專區", "Hi-Res Lossless Zone", "Hi-Res ロスレス特集", "Hi-Res 무손실 존"]),
        ("Hi-Res 演唱会与现场", ["Hi-Res 演唱會與現場", "Hi-Res Concerts & Live", "Hi-Res ライブ＆コンサート", "Hi-Res 콘서트 & 라이브"]),
        ("Hi-Res 器乐与古典", ["Hi-Res 器樂與古典", "Hi-Res Instrumental & Classical", "Hi-Res 器楽＆クラシック", "Hi-Res 기악 & 클래식"]),
        ("Hi-Res 原创与翻唱", ["Hi-Res 原創與翻唱", "Hi-Res Originals & Covers", "Hi-Res オリジナル＆カバー", "Hi-Res 오리지널 & 커버"]),
        ("Hi-Res 动漫与原声 OST", ["Hi-Res 動漫與原聲 OST", "Hi-Res Anime & OST", "Hi-Res アニメ＆OST", "Hi-Res 애니메이션 & OST"]),
        ("Hi-Res 分类精选", ["Hi-Res 分類精選", "Hi-Res Categories", "Hi-Res カテゴリ特集", "Hi-Res 카테고리 엄선"]),
        ("更多 Hi-Res 分类", ["更多 Hi-Res 分類", "More Hi-Res Categories", "その他の Hi-Res カテゴリ", "더 많은 Hi-Res 카테고리"]),
        ("视频分 P 与合集", ["影片分 P 與合集", "Multi-Part Videos & Collections", "パート動画・コレクション", "파트 영상 및 컬렉션"]),
        ("B 站无损音质精选 · 优先拉取 FLAC 30251 纯音频流", [
            "B 站無損音質精選 · 優先拉取 FLAC 30251 純音訊串流",
            "Bilibili Lossless Picks · Prioritizes FLAC 30251 audio-only streams",
            "Bilibili ロスレス厳選 · FLAC 30251 音声ストリーム優先",
            "Bilibili 무손실 엄선 · FLAC 30251 순수 오디오 스트림 우선"
        ]),
        ("B 站无损音质精选 · 登录大会员可解锁 FLAC 30251", [
            "B 站無損音質精選 · 登入大會員可解鎖 FLAC 30251",
            "Bilibili Lossless Picks · Sign in with VIP to unlock FLAC 30251",
            "Bilibili ロスレス厳選 · 大会員ログインで FLAC 30251 解放",
            "Bilibili 무손실 엄선 · VIP 로그인 시 FLAC 30251 잠금 해제"
        ]),
        ("无损母带 · 音乐现场 · 器乐古典 · 原创翻唱 · ACG 原声", [
            "無損母帶 · 音樂現場 · 器樂古典 · 原創翻唱 · ACG 原聲",
            "Lossless Masters · Live · Classical · Covers · ACG OST",
            "ロスレス原盤 · ライブ · クラシック · カバー · ACG OST",
            "무손실 마스터 · 라이브 · 클래식 · 커버 · ACG OST"
        ]),
        ("稍后再看 · 云端历史 · Hi-Res 专区 · 音乐榜单", [
            "稍後再看 · 雲端紀錄 · Hi-Res 專區 · 音樂榜單",
            "Watch Later · Cloud History · Hi-Res Zone · Music Charts",
            "あとで見る · 履歴 · Hi-Res 特集 · 音楽チャート",
            "나중에 볼 영상 · 기록 · Hi-Res 존 · 음악 차트"
        ]),
        ("无损音乐 · FLAC 30251", ["無損音樂 · FLAC 30251", "Lossless Music · FLAC 30251", "ロスレス音楽 · FLAC 30251", "무손실 음악 · FLAC 30251"]),
        ("B 站无损音质 · 精选 Hi-Res 音乐与现场", [
            "B 站無損音質 · 精選 Hi-Res 音樂與現場",
            "Bilibili Lossless · Curated Hi-Res Music & Live",
            "Bilibili ロスレス · 厳選 Hi-Res 音楽＆ライブ",
            "Bilibili 무손실 · 엄선 Hi-Res 음악 및 라이브"
        ]),
        ("音乐现场 · 无损录音室与高能 Live", [
            "音樂現場 · 無損錄音室與高能 Live",
            "Live Music · Lossless Studio & High-Energy Concerts",
            "音楽ライブ · ロスレススタジオ＆迫力のライブ",
            "음악 라이브 · 무손실 스튜디오 & 콘서트"
        ]),
        ("交响乐 · 钢琴独奏与发烧级器乐纯享", [
            "交響樂 · 鋼琴獨奏與發燒級器樂純享",
            "Symphony · Piano Solo & Audiophile Instrumentals",
            "交響曲 · ピアノ独奏＆オーディオファイル器楽",
            "교향곡 · 피아노 독주 및 오디오파일 기악"
        ]),
        ("高规格原创词曲 · 人声无损翻唱精选", [
            "高規格原創詞曲 · 人聲無損翻唱精選",
            "High-Spec Originals · Curated Lossless Vocal Covers",
            "高品質オリジナル · ロスレスボーカルカバー厳選",
            "고품질 오리지널 · 무손실 보컬 커버 엄선"
        ]),
        ("ACG 燃曲 · 影视游戏无损原声合集", [
            "ACG 燃曲 · 影視遊戲無損原聲合集",
            "Anime Anthems · Film & Game Lossless OSTs",
            "ACG 名曲 · 映画＆ゲーム ロスレスサントラ集",
            "ACG 명곡 · 영화 및 게임 무손실 OST 모음"
        ]),
        ("B 站 Hi-Res 精选 · 无损纯音频", [
            "B 站 Hi-Res 精選 · 無損純音訊",
            "Bilibili Hi-Res Picks · Lossless Audio Only",
            "Bilibili Hi-Res 厳選 · ロスレス音声のみ",
            "Bilibili Hi-Res 엄선 · 무손실 순수 오디오"
        ]),
        ("精选 B 站音乐区 Hi-Res / FLAC 无损音频内容；音质设为「无损 FLAC · 杜比」时大会员将优先解析 30251 无损流，非大会员自动回落至高码率纯音频。", [
            "精選 B 站音樂區 Hi-Res / FLAC 無損音訊內容；音質設為「無損 FLAC · 杜比」時大會員將優先解析 30251 無損串流，非大會員自動回落至高碼率純音訊。",
            "Curated Bilibili Hi-Res / FLAC lossless audio; with quality set to Lossless FLAC / Dolby, VIP accounts prioritize 30251 FLAC streams while non-VIP falls back to high-bitrate audio.",
            "Bilibili 音楽区の Hi-Res / FLAC 厳選音声。音質を「ロスレス FLAC・Dolby」にすると大会員は 30251 無劣化ストリームを優先し、非会員は高ビットレート音声に自動切替します。",
            "Bilibili 음악 구역 Hi-Res / FLAC 무손실 오디오 엄선. 음질을 '무손실 FLAC · Dolby'로 설정하면 VIP는 30251 무손실 스트림을 우선 재생하고 비회원은 고비트레이트 오디오로 자동 전환됩니다."
        ]),
        ("精选 B 站音乐区 Hi-Res / FLAC 无损音频内容；免登录即可收听纯音频流，登录 B 站大会员可进一步解锁 30251 无损 FLAC。", [
            "精選 B 站音樂區 Hi-Res / FLAC 無損音訊內容；免登入即可收聽純音訊串流，登入 B 站大會員可進一步解鎖 30251 無損 FLAC。",
            "Curated Bilibili Hi-Res / FLAC lossless audio; listen to audio-only streams without signing in, or sign in with VIP to unlock 30251 lossless FLAC.",
            "Bilibili 音楽区の Hi-Res / FLAC 厳選音声。ログイン不要で音声再生でき、Bilibili 大会員でログインすると 30251 ロスレス FLAC を解放できます。",
            "Bilibili 음악 구역 Hi-Res / FLAC 무손실 오디오 엄선. 로그인 없이 오디오 스트림을 감상할 수 있으며 Bilibili VIP 로그인 시 30251 무손실 FLAC을 잠금 해제할 수 있습니다."
        ]),
        ("杜比", ["杜比", "Dolby", "ドルビー", "돌비"]),
        ("Hi-Res 现场", ["Hi-Res 現場", "Hi-Res Live", "Hi-Res ライブ", "Hi-Res 라이브"]),
        ("Hi-Res 器乐", ["Hi-Res 器樂", "Hi-Res Instrumental", "Hi-Res 器楽", "Hi-Res 기악"]),
        ("Hi-Res 原创", ["Hi-Res 原創", "Hi-Res Original", "Hi-Res オリジナル", "Hi-Res 오리지널"]),
        ("Hi-Res OST", ["Hi-Res OST", "Hi-Res OST", "Hi-Res OST", "Hi-Res OST"]),
        ("无损优先", ["無損優先", "Lossless Priority", "ロスレス優先", "무손실 우선"]),
        ("免登录可播", ["免登入可播", "Guest Playable", "ログイン不要で再生可", "로그인 없이 재생 가능"]),
        ("音乐精选", ["音樂精選", "Music Picks", "音楽厳選", "음악 엄선"]),
        ("无效的 B 站 Hi-Res 专区分类 ID", ["無效的 B 站 Hi-Res 專區分類 ID", "Invalid Bilibili Hi-Res category ID", "無効な Bilibili Hi-Res カテゴリ ID", "유효하지 않은 Bilibili Hi-Res 카테고리 ID"]),
        ("暂时无法加载 B 站 Hi-Res 无损专区，请检查网络后重试", [
            "暫時無法載入 B 站 Hi-Res 無損專區，請檢查網路後重試",
            "Unable to load Bilibili Hi-Res Zone right now. Check your network and try again.",
            "Bilibili Hi-Res 特集を読み込めません。ネットワークを確認して再試行してください",
            "지금은 Bilibili Hi-Res 존을 불러올 수 없습니다. 네트워크를 확인한 뒤 다시 시도해 주세요"
        ]),
        ("歌词来源", ["歌詞來源", "Lyrics Source", "歌詞ソース", "가사 소스"]),
        ("页面缓存", ["頁面快取", "Page Cache", "ページキャッシュ", "페이지 캐시"]),
        ("刷新与清空页面缓存", ["重新整理與清空頁面快取", "Refresh & Clear Page Cache", "更新とキャッシュ消去", "새로고침 및 캐시 지우기"]),
        ("刷新当前页", ["重新整理目前頁", "Refresh Page", "現在のページを更新", "현재 페이지 새로고침"]),
        ("清空缓存", ["清空快取", "Clear Cache", "キャッシュ消去", "캐시 지우기"]),
        ("正在刷新当前页面数据...", [
            "正在重新整理目前頁面資料…",
            "Refreshing current view…",
            "現在のページを更新中…",
            "현재 페이지 데이터를 새로고침하는 중…"
        ]),
        ("默认开启；侧栏与浮层启用 iOS 26 光学折射液态玻璃材质", [
            "預設開啟；側欄與浮層啟用 iOS 26 光學折射液態玻璃材質",
            "On by default; applies iOS 26 optical refractive Liquid Glass to sidebar & floating controls",
            "既定オン。サイドバーと浮遊UIに iOS 26 光学屈折リキッドガラスを適用",
            "기본 켜짐. 사이드바와 플로팅 UI에 iOS 26 광학 굴절 리퀴드 글래스를 적용합니다"
        ]),
        ("未能载入内容，请按 F5 或前往设置刷新重试。", [
            "未能載入內容，請按 F5 或前往設定重新整理重試。",
            "Failed to load content. Press F5 or refresh from Settings to retry.",
            "読み込みに失敗しました。F5 キーまたは設定から更新して再試行してください。",
            "콘텐츠를 불러오지 못했습니다. F5 키를 누르거나 설정에서 새로고침하세요."
        ]),
        // --- iPadOS Flat Dark Settings Page (Headers, Labels & Footers) ---
        ("音频", ["音訊", "Audio", "オーディオ", "오디오"]),
        ("外观与显示", ["外觀與顯示", "Appearance & Display", "外観と表示", "화면 및 표시"]),
        ("外观模式", ["外觀模式", "Appearance", "外観モード", "화면 모드"]),
        ("全局主题色", ["全域主題色", "Theme Accent", "テーマカラー", "테마 강조색"]),
        ("液态玻璃底色", ["液態玻璃底色", "Liquid Glass Tint", "Liquid Glass の色合い", "리퀴드 글래스 색조"]),
        ("底色浓度", ["底色濃度", "Tint Intensity", "色調の濃さ", "색조 농도"]),
        ("重置", ["重設", "Reset", "リセット", "초기화"]),
        ("深色", ["深色", "Dark", "ダーク", "다크"]),
        ("浅色", ["淺色", "Light", "ライト", "라이트"]),
        ("默认浅色", ["預設淺色", "Default Light", "デフォルトライト", "기본 라이트"]),
        // --- AMExclusive WASAPI Exclusive (SRC Bypass) ---
        ("WASAPI 独占输出 (绕过 SRC)", [
            "WASAPI 獨佔輸出 (繞過 SRC)",
            "WASAPI Exclusive (Bypass SRC)",
            "WASAPI 排他出力 (SRC バイパス)",
            "WASAPI 단독 출력 (SRC 우회)"
        ]),
        ("绕过 Windows 混音器直出音频硬件", [
            "繞過 Windows 混音器直出音訊硬體",
            "Bypass Windows mixer for direct hardware audio output",
            "Windows ミキサーをバイパスしてオーディオ機器へ直接出力",
            "Windows 믹서를 우회해 오디오 하드웨어로 직접 출력"
        ]),
        ("无损直通", [
            "無損直通",
            "Bit-Perfect Output",
            "ビットパーフェクト出力",
            "비트 퍼펙트 출력"
        ]),
        ("无损音轨绕过系统混音直出硬件", [
            "無損音軌繞過系統混音直出硬體",
            "Bypass system mixer for lossless hardware output",
            "ロスレス音源をシステムミキサー経由せず直接出力",
            "무손실 트랙을 시스템 믹서 우회로 하드웨어에 직접 출력"
        ]),
        ("已开启 · 等待播放无损音轨", [
            "已開啟 · 等待播放無損音軌",
            "Enabled · Waiting for a lossless track",
            "有効 · ロスレス音源の再生待ち",
            "켜짐 · 무손실 트랙 재생 대기 중"
        ]),

        ("允许兼容转换", [
            "允許相容轉換",
            "Allow Compatible Fallback",
            "互換フォーマット変換を許可",
            "호환 포맷 변환 허용"
        ]),
        ("独占硬件缓冲区", [
            "獨佔硬體緩衝區",
            "Exclusive Hardware Buffer",
            "排他ハードウェアバッファ",
            "단독 하드웨어 버퍼"
        ]),
        ("开源致谢 · AMExclusive", [
            "開源致謝 · AMExclusive",
            "Open-Source Credit · AMExclusive",
            "オープンソース謝辞 · AMExclusive",
            "오픈소스 감사 · AMExclusive"
        ]),
        ("性能与缓存", ["效能與快取", "Performance & Cache", "パフォーマンスとキャッシュ", "성능 및 캐시"]),
        ("Hi-Res 24/192", ["Hi-Res 24/192", "Hi-Res 24/192", "Hi-Res 24/192", "Hi-Res 24/192"]),
        ("无损 24/48", ["無損 24/48", "Lossless 24/48", "ロスレス 24/48", "무손실 24/48"]),
        ("打开日志目录", ["開啟日誌目錄", "Open Logs Folder", "ログフォルダを開く", "로그 폴더 열기"]),
        ("存在崩溃记录", ["存在當機記錄", "Crash Log Found", "クラッシュ記録あり", "충돌 기록 있음"]),
        ("运行与崩溃日志", ["執行與當機日誌", "Runtime & Crash Logs", "実行・クラッシュログ", "실행 및 충돌 로그"]),
        ("系统媒体控制发布 (SMTC)", [
            "系統媒體控制發佈 (SMTC)",
            "System Media Controls (SMTC) Publishing",
            "システムメディア制御 (SMTC) 公開",
            "시스템 미디어 제어 (SMTC) 게시"
        ]),
        ("更改音频质量后将在下一首播放或重新缓冲时生效。", [
            "更改音訊品質後將在下一首播放或重新緩衝時生效。",
            "Audio quality changes apply on the next track or when rebuffering.",
            "音質の変更は次の曲の再生または再バッファリング時に適用されます。",
            "오디오 음질 변경은 다음 곡 재생 또는 재버퍼링 시 적용됩니다."
        ]),
        ("应用背景", ["應用程式背景", "App Background", "アプリ背景", "앱 배경"]),
        ("默认深黑", ["預設深黑", "Default Dark", "デフォルトダーク", "기본 다크"]),
        ("纯色背景", ["純色背景", "Solid Color", "単色", "단색"]),
        ("图片 / 矢量", ["圖片 / 向量", "Image / SVG", "画像 / SVG", "이미지 / SVG"]),
        ("背景文件", ["背景檔案", "Background File", "背景ファイル", "배경 파일"]),
        ("选择文件", ["選擇檔案", "Choose File", "ファイルを選択", "파일 선택"]),
        ("位图", ["點陣圖", "Bitmap", "画像", "이미지"]),
        ("动图", ["動態圖片", "Animated", "アニメ画像", "움직이는 이미지"]),
        ("矢量 SVG", ["向量 SVG", "Vector SVG", "ベクター SVG", "벡터 SVG"]),
        ("动态 SVG", ["動態 SVG", "Animated SVG", "アニメ SVG", "애니메이션 SVG"]),
        ("视频", ["影片", "Video", "動画", "동영상"]),
        ("已应用自定义背景文件", [
            "已套用自訂背景檔案",
            "Custom background file applied",
            "カスタム背景ファイルを適用しました",
            "사용자 지정 배경 파일이 적용되었습니다"
        ]),
        ("已恢复默认背景", [
            "已恢復預設背景",
            "Restored default background",
            "既定の背景に戻しました",
            "기본 배경으로 복원했습니다"
        ]),

        // --- CJK Lyrics Wave Distortion, Auto-Update Modals & Settings ---
        ("中文/日文等方块字扭曲动效", [
            "中文/日文等方塊字扭曲動效",
            "CJK Ideograph Wave Distortion",
            "中国語・日本語の波形歪み演出",
            "한·중·일 문자 웨이브 왜곡 효과"
        ]),
        ("启动时自动检查更新", [
            "啟動時自動檢查更新",
            "Check for Updates on Launch",
            "起動時に自動でアップデート確認",
            "시작 시 자동으로 업데이트 확인"
        ]),
        ("界面槽位布局", ["介面槽位佈局", "Interface layout", "インターフェイスの配置", "화면 레이아웃"]),
        ("关闭主窗口", ["關閉主視窗", "When Closing the Window", "ウィンドウを閉じるとき", "창을 닫을 때"]),
        ("音源与账号", ["音源與帳號", "Sources & Accounts", "音源とアカウント", "음원 및 계정"]),
        ("播放与音频", ["播放與音訊", "Playback & Audio", "再生とオーディオ", "재생 및 오디오"]),
        ("外观与主题", ["外觀與主題", "Appearance & Themes", "外観とテーマ", "모양 및 테마"]),
        ("搜索设置", ["搜尋設定", "Search settings", "設定を検索", "설정 검색"]),
        ("搜索结果", ["搜尋結果", "Search results", "検索結果", "검색 결과"]),
        ("快捷键", ["快速鍵", "Keyboard shortcuts", "キーボードショートカット", "단축키"]),
        ("网络代理", ["網路代理", "Network Proxy", "ネットワークプロキシ", "네트워크 프록시"]),
        ("毛玻璃边框", ["磨砂玻璃邊框", "Frosted glass borders", "すりガラスの境界線", "반투명 유리 테두리"]),
        ("播放代理服务器", [
            "播放代理伺服器",
            "Playback Proxy",
            "再生プロキシ",
            "재생 프록시"
        ]),
        ("播放代理地址", [
            "播放代理位址",
            "Playback Proxy Address",
            "再生プロキシアドレス",
            "재생 프록시 주소"
        ]),
        ("检查更新使用代理", [
            "檢查更新使用代理",
            "Use Proxy for Updates",
            "更新確認にプロキシを使用",
            "업데이트 확인에 프록시 사용"
        ]),
        ("更新代理地址", [
            "更新代理位址",
            "Update Proxy Address",
            "更新プロキシアドレス",
            "업데이트 프록시 주소"
        ]),
        ("代理服务器地址无效", [
            "代理伺服器位址無效",
            "Invalid proxy server address",
            "プロキシサーバーアドレスが無効です",
            "프록시 서버 주소가 잘못되었습니다"
        ]),
        ("代理服务器地址仅支持 HTTP 或 HTTPS URL", [
            "代理伺服器位址僅支援 HTTP 或 HTTPS URL",
            "Proxy server address must use HTTP or HTTPS",
            "プロキシサーバーには HTTP または HTTPS の URL を指定してください",
            "프록시 서버 주소는 HTTP 또는 HTTPS URL이어야 합니다"
        ]),
        ("请先填写代理服务器地址", [
            "請先填寫代理伺服器位址",
            "Enter a proxy server address first",
            "先にプロキシサーバーアドレスを入力してください",
            "먼저 프록시 서버 주소를 입력하세요"
        ]),
        ("开启自动静默更新后，检测到新版本将在后台下载并校验安装包，下次启动时自动完成安装；歌词动效参考了 LyricsBlossom，WASAPI 独占输出集成自开源项目 AMExclusive (MIT)。", [
            "開啟自動靜默更新後，偵測到新版本將在背景下載並校驗安裝包，下次啟動時自動完成安裝；歌詞動效參考了 LyricsBlossom，WASAPI 獨佔輸出整合自開源專案 AMExclusive (MIT)。",
            "When silent auto-update is enabled, new releases download and verify in the background and install automatically on next launch; lyrics inspired by LyricsBlossom, WASAPI Exclusive integrated from AMExclusive (MIT).",
            "自動サイレント更新を有効にすると新バージョンを裏で検証・取得し次回起動時に自動更新します。歌詞演出は LyricsBlossom を参考にし、WASAPI 排他出力は AMExclusive (MIT) を統合しています。",
            "자동 무인 업데이트를 켜면 새 버전을 백그라운드에서 다운로드·검증 후 다음 시작 시 자동 설치합니다. 가사 모션은 LyricsBlossom을 참고했으며, WASAPI 단독 출력은 AMExclusive (MIT)를 통합했습니다."
        ]),
        ("发现新版本", ["發現新版本", "Update Available", "新しいバージョンが利用可能", "새 업데이트 사용 가능"]),
        ("自动更新", ["自動更新", "Auto Update", "自動アップデート", "자동 업데이트"]),
        ("跳过本次更新", ["跳過本次更新", "Skip This Version", "今回はスキップ", "이번 버전 건너뛰기"]),
        ("正在下载更新安装包...", [
            "正在下載更新安裝包…",
            "Downloading update installer…",
            "アップデータをダウンロード中…",
            "업데이트 설치 파일 다운로드 중…"
        ]),
        ("正在准备静默更新并重启...", [
            "正在準備靜默更新並重新啟動…",
            "Launching silent update & restarting…",
            "サイレント更新を準備して再起動中…",
            "자동 업데이트 실행 및 재시작 준비 중…"
        ]),
        ("已下载就绪，点击「自动更新」立即静默安装", [
            "已下載就緒，點擊「自動更新」立即靜默安裝",
            "Ready to install — click Auto Update to apply now",
            "準備完了。「自動アップデート」ですぐに更新できます",
            "설치 준비 완료 — '자동 업데이트'를 눌러 즉시 설치하세요"
        ]),
        ("更新概要", ["更新概要", "What's New", "アップデート概要", "업데이트 요약"]),
        ("已更新至最新版本", ["已更新至最新版本", "Updated to the Latest Version", "最新バージョンに更新されました", "최신 버전으로 업데이트되었습니다"]),
        ("知道了", ["知道了", "Got It", "了解", "확인"]),
        ("下载中...", ["下載中…", "Downloading…", "ダウンロード中…", "다운로드 중…"]),
        ("停止并关闭", ["停止並關閉", "Stop & Close", "中止して閉じる", "중지 및 닫기"]),
        ("点击「自动更新」下载并静默安装最新安装包，更新完成后自动重启。", [
            "點擊「自動更新」下載並靜默安裝最新安裝包，更新完成後自動重新啟動。",
            "Click Auto Update to download and silently install the update, then relaunch automatically.",
            "「自動アップデート」をクリックすると、最新版をダウンロードしてインストールし、自動で再起動します。",
            "'자동 업데이트'를 눌러 최신 설치 파일을 다운로드·자동 설치 후 자동으로 재시작합니다."
        ]),
        ("• 体验优化与问题修复", [
            "• 體驗最佳化與問題修復",
            "• Experience improvements and bug fixes",
            "• パフォーマンス改善と不具合修正",
            "• 사용 경험 개선 및 버그 수정"
        ]),

        // --- Lyrics Long-Word Float, Latin Letter Spacing & Adaptive Performance Policy ---
        ("英文长词单字符飘动", [
            "英文長詞單字元飄動",
            "English Long-Word Per-Letter Float",
            "長い英単語の文字ごと浮遊演出",
            "긴 영문 단어 글자별 부유 모션"
        ]),
        ("英文歌词字间距", [
            "英文歌詞字間距",
            "English Lyrics Letter Spacing",
            "英文歌詞の文字間隔",
            "영문 가사 자간"
        ]),
        ("标准 (0 px)", [
            "標準 (0 px)",
            "Standard (0 px)",
            "標準 (0 px)",
            "표준 (0 px)"
        ]),
        ("紧凑 (-1 px)", [
            "緊湊 (-1 px)",
            "Compact (-1 px)",
            "コンパクト (-1 px)",
            "좁게 (-1 px)"
        ]),
        ("更紧 (-2 px)", [
            "更緊 (-2 px)",
            "Tighter (-2 px)",
            "より狭く (-2 px)",
            "더 좁게 (-2 px)"
        ]),
        ("歌词上浮距离", [
            "歌詞上浮距離",
            "Lyrics Lift Distance",
            "歌詞の浮き上がり幅",
            "가사 부유 높이"
        ]),
        ("轻柔", [
            "輕柔",
            "Low",
            "弱",
            "약하게"
        ]),
        ("适中", [
            "適中",
            "Medium",
            "中",
            "보통"
        ]),
        ("明显", [
            "明顯",
            "High",
            "強",
            "강하게"
        ]),
        ("极简模式", [
            "極簡模式",
            "Minimal Mode",
            "ミニマルモード",
            "미니멀 모드"
        ]),
        ("退出极简模式", [
            "退出極簡模式",
            "Exit Minimal Mode",
            "ミニマルモード終了",
            "미니멀 모드 종료"
        ]),
        ("发现", [
            "探索",
            "Discover",
            "見つける",
            "둘러보기"
        ]),
        ("返回", [
            "返回",
            "Back",
            "戻る",
            "뒤로"
        ]),
        ("暂无播放列表", [
            "尚無播放列表",
            "No playlists yet",
            "プレイリストなし",
            "플레이리스트 없음"
        ]),
        ("暂无内容", [
            "尚無內容",
            "No items yet",
            "項目なし",
            "항목 없음"
        ]),
        ("加载中…", [
            "載入中…",
            "Loading…",
            "読み込み中…",
            "불러오는 중…"
        ]),
        ("性能策略", [
            "效能策略",
            "Performance Mode",
            "パフォーマンスモード",
            "성능 모드"
        ]),
        ("自动均衡", [
            "自動均衡",
            "Auto Balanced",
            "自動バランス",
            "자동 균형"
        ]),
        ("极致视觉", [
            "極致視覺",
            "Max Visuals",
            "最高ビジュアル",
            "최고 시각 효과"
        ]),
        ("省电轻量", [
            "省電輕量",
            "Power Saver",
            "省電力・軽量",
            "절전 경량"
        ]),
        // --- Apple Music AMPLibraryAgent Compatibility & Playback Mismatch Diagnostics ---
        ("出现播放错误 · 点击查看", [
            "出現播放錯誤 · 點擊查看",
            "Playback error · Click to view",
            "再生エラー · クリックして確認",
            "재생 오류 · 클릭하여 확인"
        ]),
        ("检测中…", [
            "檢測中…",
            "Checking…",
            "検証中…",
            "검사 중…"
        ]),
        ("安装 Apple Music", [
            "安裝 Apple Music",
            "Install Apple Music",
            "Apple Music を入手",
            "Apple Music 설치"
        ]),
        ("未检测到微软商店版 Apple Music 客户端", [
            "未偵測到微軟商店版 Apple Music 用戶端",
            "Microsoft Store Apple Music client not detected",
            "Microsoft Store 版 Apple Music が見つかりません",
            "Microsoft Store용 Apple Music 앱이 감지되지 않았습니다"
        ]),
        ("1.1792+ 标准分支", [
            "1.1792+ 標準分支",
            "1.1792+ Modern",
            "1.1792+ 最新系",
            "1.1792+ 최신 분기"
        ]),
        ("PE 静态解析", [
            "PE 靜態解析",
            "PE Static",
            "PE 静的解析",
            "PE 정적 분석"
        ]),
        ("版本记录表", [
            "版本記錄表",
            "Version Registry",
            "バージョン記録表",
            "버전 레지스트리"
        ]),
        ("运行时探针", [
            "執行階段探針",
            "Live Probe",
            "ランタイムプローブ",
            "런타임 프로브"
        ]),
        ("已切换旧版兼容模式（建议升级至 1.1792+）", [
            "已切換舊版相容模式（建議升級至 1.1792+）",
            "Legacy Compat Mode (Upgrade to 1.1792+ Recommended)",
            "旧互換モード（1.1792+ への更新推奨）",
            "구버전 호환 모드 (1.1792+ 업데이트 권장)"
        ]),
        ("未安装", [
            "未安裝",
            "Not Installed",
            "未インストール",
            "미설치"
        ]),
        ("Apple Music (版本未知)", [
            "Apple Music (版本未知)",
            "Apple Music (Unknown Version)",
            "Apple Music (バージョン不明)",
            "Apple Music (버전 알 수 없음)"
        ]),
        ("未检测到 Apple Music", [
            "未偵測到 Apple Music",
            "Apple Music Not Detected",
            "Apple Music が未検出",
            "Apple Music 미감지"
        ]),

        // --- Local / NAS & Bilibili Audio Backends ---
        ("本地与 NAS", ["本地與 NAS", "Local & NAS", "ローカル & NAS", "로컬 및 NAS"]),
        ("B 站音频", ["B 站音訊", "Bilibili Audio", "Bilibili 音声", "Bilibili 오디오"]),
        ("本地与 NAS 音乐库", ["本地與 NAS 音樂庫", "Local & NAS Library", "ローカル & NAS ライブラリ", "로컬 및 NAS 보관함"]),
        ("目录与网络源", ["目錄與網路來源", "Folders & Network Sources", "フォルダとネットワーク音源", "폴더 및 네트워크 소스"]),
        ("本地随机漫游", ["本地隨機漫遊", "Local Shuffle Radio", "ローカルシャッフル", "로컬 셔플 라디오"]),
        ("B 站音频 · 助眠与电台", ["B 站音訊 · 助眠與電台", "Bilibili Audio · Sleep & Radio", "Bilibili 音声・ASMR＆ラジオ", "Bilibili 오디오 · ASMR 및 라디오"]),
        ("ASMR · 白噪音 · 故事电台", ["ASMR · 白噪音 · 故事電台", "ASMR · White Noise · Story Radio", "ASMR・環境音・朗読ラジオ", "ASMR · 백색소음 · 스토리 라디오"]),
        ("B 站声音电台", ["B 站聲音電台", "Bilibili Audio Radio", "Bilibili 音声ラジオ", "Bilibili 사운드 라디오"]),
        ("随机漫游", ["隨機漫遊", "Shuffle Radio", "シャッフル", "셔플 라디오"]),
        ("声音电台", ["聲音電台", "Audio Radio", "音声ラジオ", "사운드 라디오"]),
        ("音乐目录", ["音樂目錄", "Music Folders", "音楽フォルダ", "음악 폴더"]),
        ("助眠精选", ["助眠精選", "Sleep Picks", "睡眠向けおすすめ", "수면 추천"]),
        ("历史记录", ["歷史記錄", "History", "履歴", "시청 기록"]),
        ("我的关注", ["我的關注", "Following", "フォロー中", "팔로잉"]),
        ("动态", ["動態", "Feed", "ダイナミック", "피드"]),
        ("收藏夹", ["收藏夾", "Favorites", "お気に入り", "즐겨찾기"]),
        ("所有收藏夹", ["所有收藏夾", "All Favorites", "すべてのお気に入り", "모든 즐겨찾기"]),
        ("暂无收藏夹", ["暫無收藏夾", "No Favorites", "お気に入りはありません", "즐겨찾기 없음"]),
        ("订阅的合集", ["訂閱的合集", "Subscribed Collections", "登録済みコレクション", "구독한 컬렉션"]),
        ("暂无订阅的合集", ["暫無訂閱的合集", "No Subscribed Collections", "登録済みの合集はありません", "구독한 컬렉션 없음"]),
        ("收藏夹与合集", ["收藏夾與合集", "Favorites & Collections", "お気に入りとコレクション", "즐겨찾기 및 컬렉션"]),
        ("HiRes录音室", ["HiRes錄音室", "Hi-Res Studio", "Hi-Res スタジオ", "Hi-Res 스튜디오"]),
        ("专注音频与白噪音", ["專注音訊與白噪音", "Focus & White Noise", "集中・ホワイトノイズ", "집중 오디오 및 백색소음"]),
        ("ASMR助眠", ["ASMR助眠", "ASMR Sleep", "ASMR 睡眠", "ASMR 수면"]),
        ("博客杂谈", ["播客雜談", "Podcasts & Talk", "ポッドキャスト・雑談", "팟캐스트 및 토크"]),
        ("听书", ["聽書", "Audiobooks", "オーディオブック", "오디오북"]),
        ("深色模式描边", ["深色模式描邊", "Dark Mode Border", "ダークモード枠線", "다크 모드 테두리"]),
        ("浅色模式描边", ["淺色模式描邊", "Light Mode Border", "ライトモード枠線", "라이트 모드 테두리"]),
        ("本地与 NAS 歌曲", ["本地與 NAS 歌曲", "Local & NAS Songs", "ローカル & NAS の曲", "로컬 및 NAS 노래"]),
        ("B 站音频列表", ["B 站音訊清單", "Bilibili Audio Tracks", "Bilibili 音声トラック", "Bilibili 오디오 트랙"]),
        ("本地与 NAS · 添加目录", ["本地與 NAS · 新增目錄", "Local & NAS · Add Folder", "ローカル & NAS・フォルダ追加", "로컬 및 NAS · 폴더 추가"]),
        ("B 站音频 · 设置", ["B 站音訊 · 設定", "Bilibili Audio · Settings", "Bilibili 音声・設定", "Bilibili 오디오 · 설정"]),
        ("搜索本地与 NAS 歌曲、专辑、艺人、目录", [
            "搜尋本地與 NAS 歌曲、專輯、藝人、目錄",
            "Search local & NAS songs, albums, artists, or folders",
            "ローカル＆NASの曲・アルバム・アーティスト・フォルダを検索",
            "로컬 및 NAS 노래, 앨범, 아티스트, 폴더 검색"
        ]),
        ("搜索 B 站音频，或粘贴 BV 号 / b23.tv / 收藏夹 / UP 主链接", [
            "搜尋 B 站音訊，或貼上 BV 號 / b23.tv / 收藏夾 / UP 主連結",
            "Search Bilibili audio, or paste BV / b23.tv / favorites / creator link",
            "Bilibili 音声を検索、または BV / b23.tv / お気に入り / 投稿者リンクを貼付",
            "Bilibili 오디오 검색 또는 BV / b23.tv / 즐겨찾기 / 크리에이터 링크 붙여넣기"
        ]),
        ("仅提取纯音频流播放（不下载视频画面），适合 ASMR、白噪音、故事电台与多 P 合集，支持扫码同步收藏夹", [
            "僅擷取純音訊串流播放（不下載影片畫面），適合 ASMR、白噪音、故事電台與多 P 合集，支援掃碼同步收藏夾",
            "Streams audio-only DASH without downloading video — ideal for ASMR, white noise, stories, and multi-part series",
            "映像をダウンロードせず音声DASHのみを再生。ASMR・環境音・朗読・複数パート動画に最適（QRでお気に入り同期対応）",
            "영상을 받지 않고 순수 오디오 DASH만 스트리밍합니다. ASMR, 백색소음, 라디오 및 멀티파트 재생에 최적화"
        ]),

        // --- Local / NAS Source Manager ---
        ("本地与 NAS 音乐源", ["本地與 NAS 音樂來源", "Local & NAS Music Sources", "ローカル & NAS 音源", "로컬 및 NAS 음악 소스"]),
        ("曲库源管理", ["曲庫來源管理", "Library Sources", "ライブラリ音源管理", "보관함 소스 관리"]),
        ("尚未添加音乐源（点击下方按钮添加本地文件夹或 NAS）", [
            "尚未新增音樂來源（點擊下方按鈕新增本地資料夾或 NAS）",
            "No music sources added yet (add a local folder or NAS below)",
            "音源が未登録です（下のボタンからローカルフォルダまたはNASを追加）",
            "추가된 음악 소스가 없습니다 (아래에서 로컬 폴더 또는 NAS를 추가하세요)"
        ]),
        ("添加本地文件夹", ["新增本地資料夾", "Add Local Folder", "ローカルフォルダを追加", "로컬 폴더 추가"]),
        ("打开音频文件", ["開啟音訊檔案", "Open Audio Files", "オーディオファイルを開く", "오디오 파일 열기"]),
        ("添加网络源", ["新增網路來源", "Add Network Source", "ネットワーク音源を追加", "네트워크 소스 추가"]),
        ("重新扫描曲库", ["重新掃描曲庫", "Rescan Library", "ライブラリを再スキャン", "보관함 다시 스캔"]),
        ("本地文件夹", ["本地資料夾", "Local Folder", "ローカルフォルダ", "로컬 폴더"]),
        ("SMB / 共享", ["SMB / 共享", "SMB / Share", "SMB / 共有", "SMB / 공유"]),
        ("SMB 共享", ["SMB 共享", "SMB Share", "SMB 共有", "SMB 공유"]),
        ("路径或共享地址，例如 \\\\192.168.1.10\\music 或 Z:\\Music", [
            "路徑或共享位址，例如 \\\\192.168.1.10\\music 或 Z:\\Music",
            "Path or UNC share, e.g. \\\\192.168.1.10\\music or Z:\\Music",
            "パスまたは共有先（例: \\\\192.168.1.10\\music または Z:\\Music）",
            "경로 또는 공유 주소 (예: \\\\192.168.1.10\\music 또는 Z:\\Music)"
        ]),
        ("WebDAV 服务器地址，例如 https://nas.local:5006/music", [
            "WebDAV 伺服器位址，例如 https://nas.local:5006/music",
            "WebDAV URL, e.g. https://nas.local:5006/music",
            "WebDAV サーバーURL（例: https://nas.local:5006/music）",
            "WebDAV 서버 주소 (예: https://nas.local:5006/music)"
        ]),
        ("Subsonic / Navidrome 地址，例如 http://192.168.1.10:4533", [
            "Subsonic / Navidrome 位址，例如 http://192.168.1.10:4533",
            "Subsonic / Navidrome URL, e.g. http://192.168.1.10:4533",
            "Subsonic / Navidrome URL（例: http://192.168.1.10:4533）",
            "Subsonic / Navidrome 주소 (예: http://192.168.1.10:4533)"
        ]),
        ("测试连接", ["測試連線", "Test Connection", "接続をテスト", "연결 테스트"]),
        ("测试中…", ["測試中…", "Testing…", "テスト中…", "테스트 중…"]),
        ("保存并扫描", ["儲存並掃描", "Save & Scan", "保存してスキャン", "저장 및 스캔"]),
        ("删除", ["刪除", "Remove", "削除", "삭제"]),
        ("支持本机硬盘、SMB/UNC 共享、WebDAV 与 Subsonic/Navidrome，原生直出解码并自动读取内嵌封面与同目录 .lrc/.ttml 歌词。", [
            "支援本機硬碟、SMB/UNC 共享、WebDAV 與 Subsonic/Navidrome，原生直出解碼並自動讀取內嵌封面與同目錄 .lrc/.ttml 歌詞。",
            "Supports local drives, SMB/UNC shares, WebDAV, and Subsonic/Navidrome with native decoding, embedded art, and sidecar .lrc/.ttml lyrics.",
            "ローカル・SMB/UNC・WebDAV・Subsonic/Navidrome対応。ネイティブ再生・埋込アートワーク・同階層.lrc/.ttml歌詞を自動読込。",
            "로컬 드라이브, SMB/UNC, WebDAV 및 Subsonic/Navidrome 지원. 내장 앨범 아트 및 .lrc/.ttml 자막 가사를 자동 로드합니다."
        ]),
        ("开始聆听本地与 NAS 音乐", ["開始聆聽本地與 NAS 音樂", "Start Listening to Local & NAS Music", "ローカル＆NAS音楽を再生", "로컬 및 NAS 음악 감상 시작"]),
        ("添加本机音乐文件夹、直接打开音频文件，或连接家中的 SMB / WebDAV / Subsonic NAS 曲库。", [
            "新增本機音樂資料夾、直接開啟音訊檔案，或連接家中的 SMB / WebDAV / Subsonic NAS 曲庫。",
            "Add a local music folder, open audio files directly, or connect your SMB / WebDAV / Subsonic NAS library.",
            "ローカル音楽フォルダを追加、音声ファイルを直接開く、または自宅のSMB/WebDAV/Subsonic NASに接続できます。",
            "로컬 음악 폴더를 추가하거나 오디오 파일을 직접 열고 SMB / WebDAV / Subsonic NAS 보관함에 연결하세요."
        ]),
        ("本地音频", ["本地音訊", "Local Audio", "ローカル音声", "로컬 오디오"]),

        // --- Bilibili Audio Settings & Views ---
        ("B 站音频账号与音质", ["B 站音訊帳號與音質", "Bilibili Audio Account & Quality", "Bilibili 音声アカウントと音質", "Bilibili 오디오 계정 및 음질"]),
        ("大会员", ["大會員", "VIP", "大会員", "VIP"]),
        ("B 站首页", ["B 站首頁", "Bilibili Web", "Bilibili Web", "Bilibili 웹"]),
        ("退出登录", ["登出", "Sign Out", "ログアウト", "로그아웃"]),
        ("音频音质档位", ["音訊音質檔位", "Audio Quality", "音声品質", "오디오 음질"]),
        ("省流 64k", ["省流 64k", "Low 64k", "省データ 64k", "절약 64k"]),
        ("标准 132k", ["標準 132k", "Standard 132k", "標準 132k", "표준 132k"]),
        ("极高 192k", ["極高 192k", "High 192k", "高音質 192k", "고음질 192k"]),
        ("无损 FLAC · 杜比", ["無損 FLAC · 杜比", "FLAC · Dolby", "ロスレス FLAC・Dolby", "무손실 FLAC · Dolby"]),
        ("仅提取纯音频流播放（不下载视频画面），支持分片流式秒开与秒拖进度；大会员可解锁无损 FLAC。", [
            "僅擷取純音訊串流播放（不下載影片畫面），支援分片串流秒開與秒拖進度；大會員可解鎖無損 FLAC。",
            "Audio-only DASH streaming (never downloads video) with instant startup & seeking; VIP unlocks lossless FLAC.",
            "映像なしの純音声DASHストリーミングで即再生・即シークに対応。大会員はロスレスFLAC解放。",
            "영상 없이 순수 오디오 DASH만 스트리밍하여 즉시 재생 및 탐색을 지원합니다. VIP는 무손실 FLAC 지원."
        ]),
        ("B 站音频暂不支持直接写入收藏夹，请在 B 站 App 或网页端收藏", ["B 站音訊暫不支援直接寫入收藏夾，請在 B 站 App 或網頁端收藏", "Direct favorite writes are not supported — bookmark in the Bilibili app or web", "お気に入りへの直接追加は非対応です。BilibiliアプリまたはWebで追加してください", "즐겨찾기 직접 추가는 지원되지 않습니다. Bilibili 앱이나 웹에서 저장하세요"]),
        ("场景声音电台", ["場景聲音電台", "Ambient & Mood Radio", "シーン別音声ラジオ", "테마 사운드 라디오"]),
        ("为你推荐的助眠与电台音频", ["為你推薦的助眠與電台音訊", "Recommended Sleep & Radio Audio", "おすすめのASMR・ラジオ音声", "추천 수면 및 라디오 오디오"]),

        // --- Sleep Timer ---
        ("定时关闭", ["定時關閉", "Sleep Timer", "スリープタイマー", "취침 타이머"]),
        ("未开启", ["未開啟", "Off", "オフ", "꺼짐"]),
        ("播完当前曲目后暂停", ["播完目前曲目後暫停", "Pause after current track", "この曲の終了後に一時停止", "현재 곡 종료 후 일시정지"]),

        // --- System Tray & Close Window Prompt ---
        ("显示主窗口", ["顯示主視窗", "Show Main Window", "メインウィンドウを表示", "메인 창 표시"]),
        ("播放 / 暂停", ["播放 / 暫停", "Play / Pause", "再生 / 一時停止", "재생 / 일시정지"]),
        ("上一首", ["上一首", "Previous Track", "前の曲", "이전 곡"]),
        ("下一首", ["下一首", "Next Track", "次の曲", "다음 곡"]),
        ("退出 AM Light", ["結束 AM Light", "Quit AM Light", "AM Light を終了", "AM Light 종료"]),
        ("关闭 AM Light", ["關閉 AM Light", "Close AM Light", "AM Light を閉じる", "AM Light 닫기"]),
        ("记住我的选择（可在设置中修改）", [
            "記住我的選擇（可在設定中修改）",
            "Remember my choice (can be changed in Settings)",
            "この選択を記憶する（設定で変更可能）",
            "내 선택 기억 (설정에서 변경 가능)"
        ]),
        ("最小化到托盘", ["最小化到系統匣", "Minimize to Tray", "トレイに最小化", "트레이로 최소화"]),
        ("直接退出", ["直接結束", "Quit", "終了", "종료"]),
        ("关闭窗口时", ["關閉視窗時", "When Closing Window", "ウィンドウを閉じるとき", "창을 닫을 때"]),
        ("每次询问", ["每次詢問", "Always Ask", "毎回確認", "매번 묻기"]),
        ("视觉渲染档位", ["視覺渲染檔位", "Visual Quality", "描画品質", "렌더링 품질"]),
        ("无损画质", ["無損畫質", "Lossless", "ロスレス画質", "무손실 화질"]),
        ("均衡优化", ["均衡最佳化", "Balanced", "バランス", "균형 최적화"]),
        ("极致省电", ["極致省電", "Power Saver", "最大省電力", "최대 절전"]),
        // --- Split Lyrics Emphasis Effects (Tagged vs. Auto-Detected) ---
        ("歌词标注强调效果", [
            "歌詞標註強調效果",
            "Tagged Emphasis Effects",
            "タグ指定の強調演出",
            "가사 태그 강조 효과"
        ]),
        ("自动检测强调效果", [
            "自動偵測強調效果",
            "Auto-Detected Emphasis Effects",
            "自動検出の強調演出",
            "자동 감지 강조 효과"
        ]),
        ("发光", ["發光", "Glow", "発光", "발광"]),
        ("放大", ["放大", "Scale", "拡大", "확대"]),
        ("飘动", ["飄動", "Float", "浮遊", "부유"]),
        ("音乐源", ["音樂來源", "Sources", "ソース", "음악 소스"]),
        ("外观", ["外觀", "Appearance", "外観", "외관"]),
        ("性能", ["效能", "Performance", "パフォーマンス", "성능"]),
        ("歌词", ["歌詞", "Lyrics", "歌詞", "가사"]),
        ("关于", ["關於", "About", "情報", "정보"]),
        ("自定义设备", ["自訂裝置", "Custom Device", "カスタム機器", "사용자 지정 장치"]),
        ("标准材质", ["標準材質", "Standard", "標準マテリアル", "표준 재질"]),
        ("液态玻璃", ["液態玻璃", "Liquid Glass", "Liquid Glass", "리퀴드 글래스"]),
        ("自动强调", ["自動強調", "Auto Emphasis", "自動強調", "자동 강조"]),
        ("逐字同步", ["逐字同步", "Word Sync", "単語同期", "단어 동기화"]),
        ("动态封面", ["動態封面", "Motion Art", "モーションアート", "모션 아트워크"]),
        ("静态封面", ["靜態封面", "Static Art", "静止アート", "정적 아트워크"]),
        ("诊断与修复", [
            "診斷與修復",
            "Diagnostics & Repair",
            "診断と修復",
            "진단 및 복구"
        ]),
        ("高级显示与动效", [
            "進階顯示與動態",
            "Display & Motion",
            "表示とモーション",
            "디스플레이 및 모션"
        ]),
        ("排版与字体", [
            "排版與字體",
            "Typography & Font",
            "書体とレイアウト",
            "서체 및 레이아웃"
        ]),
        ("动效与刷新率", [
            "動態與更新率",
            "Motion & Refresh Rate",
            "モーションと更新頻度",
            "모션 및 주사율"
        ]),
        ("正常", ["正常", "Normal", "正常", "정상"]),
        ("发现异常", ["發現異常", "Issue Found", "異常を検出", "문제 발견"]),
        ("有播放异常", ["有播放異常", "Playback Issues", "再生エラーあり", "재생 오류 있음"]),
        ("检测中", ["偵測中", "Checking", "確認中", "확인 중"]),
        ("低透明", ["低透明", "Low Transparency", "透明度低減", "투명도 낮춤"]),
        // --- Apple Music Native Backend Setup Guide ---
        ("原装后端配置引导", [
            "原裝後端設定引導",
            "Native Backend Setup Guide",
            "ネイティブ構成ガイド",
            "네이티브 백엔드 설정 가이드"
        ]),
        ("配置已完成 · 查看教程", [
            "設定已完成 · 檢視教學",
            "Setup Complete · View Guide",
            "設定完了・ガイドを見る",
            "설정 완료 · 가이드 보기"
        ]),
        ("已完成 0/3 步 · 点击展开配置教程", [
            "已完成 0/3 步 · 點擊展開設定教學",
            "0/3 steps done · Click to view guide",
            "0/3 完了・クリックで手順を表示",
            "0/3단계 완료 · 클릭하여 가이드 펼치기"
        ]),
        ("已完成 1/3 步 · 点击展开配置教程", [
            "已完成 1/3 步 · 點擊展開設定教學",
            "1/3 steps done · Click to view guide",
            "1/3 完了・クリックで手順を表示",
            "1/3단계 완료 · 클릭하여 가이드 펼치기"
        ]),
        ("已完成 2/3 步 · 点击展开配置教程", [
            "已完成 2/3 步 · 點擊展開設定教學",
            "2/3 steps done · Click to view guide",
            "2/3 完了・クリックで手順を表示",
            "2/3단계 완료 · 클릭하여 가이드 펼치기"
        ]),
        ("打开商店", ["開啟商店", "Open Store", "ストアを開く", "스토어 열기"]),
        ("1. 安装并登录原装客户端", [
            "1. 安裝並登入原裝用戶端",
            "1. Install & Sign In to Official App",
            "1. 公式アプリをインストールしてサインイン",
            "1. 공식 앱 설치 및 로그인"
        ]),
        ("从 Microsoft Store 安装 Apple Music（推荐 >= 1.1792），登录已订阅账号并任选曲目播放 1 秒激活本机权限。", [
            "從 Microsoft Store 安裝 Apple Music（推薦 >= 1.1792），登入已訂閱帳號並任選曲目播放 1 秒啟用本機權限。",
            "Install Apple Music (>= 1.1792 recommended) from Microsoft Store, sign in with your subscribed account, and play any song for 1 second to activate local entitlement.",
            "Microsoft Store から Apple Music（1.1792 以上推奨）をインストールし、契約済みアカウントでサインイン後、任意の曲を1秒再生してローカル権限を有効化します。",
            "Microsoft Store에서 Apple Music(1.1792 이상 권장)을 설치하고 구독 계정으로 로그인한 뒤, 아무 곡이나 1초간 재생해 로컬 권한을 활성화하세요."
        ]),
        ("2. 同步原装端账号与地区", [
            "2. 同步原裝端帳號與地區",
            "2. Sync Official Account & Region",
            "2. 公式クライアントのアカウントと地域を同期",
            "2. 공식 앱 계정 및 지역 동기화"
        ]),
        ("点击右侧「同步原装端」自动读取订阅状态与内容地区。", [
            "點擊右側「同步原裝端」自動讀取訂閱狀態與內容地區。",
            "Click \"Sync Client\" on the right to detect your subscription status and storefront region automatically.",
            "右側の「公式端同期」をクリックすると、サブスクリプション状態と地域を自動取得します。",
            "오른쪽 '클라이언트 동기화'를 클릭해 구독 상태와 콘텐츠 지역을 자동으로 불러오세요."
        ]),
        ("3. 配置个人资料库 Token", [
            "3. 設定個人資料庫 Token",
            "3. Configure Personal Library Token",
            "3. 個人ライブラリ用 Token を設定",
            "3. 개인 보관함 Token 설정"
        ]),
        ("点击「打开网页端」登录 music.apple.com，按 F12 → Application → Cookies 复制 media-user-token 并点「粘贴保存」。", [
            "點擊「開啟網頁端」登入 music.apple.com，按 F12 → Application → Cookies 複製 media-user-token 並點「貼上儲存」。",
            "Click \"Open Web\" to sign in at music.apple.com, press F12 → Application → Cookies, copy media-user-token, then click \"Paste & Save\".",
            "「Webを開く」から music.apple.com にサインインし、F12 → Application → Cookies で media-user-token をコピーして「貼付して保存」を押します。",
            "'웹 열기'로 music.apple.com에 로그인한 뒤 F12 → Application → Cookies에서 media-user-token을 복사해 '붙여넣기 저장'을 누르세요."
        ]),
        ("4. 播放异常 / 点歌秒切修复", [
            "4. 播放異常 / 點歌秒切修復",
            "4. Fix Playback / Instant-Skip Issues",
            "4. 無音・即スキップ異常の修復",
            "4. 재생 오류 / 즉시 건너뛰기 복구"
        ]),
        ("若出现无声或秒切，点击「重新检测」或下方「一键修复」处理 Anisette / DRM 权限。", [
            "若出現無聲或秒切，點擊「重新檢測」或下方「一鍵修復」處理 Anisette / DRM 權限。",
            "If tracks stay silent or skip immediately, click \"Re-check\" or \"One-Click Fix\" below to repair Anisette / DRM permissions.",
            "無音や即スキップが発生する場合は、「再診断」または下の「ワンクリック修復」で Anisette / DRM 権限を修復してください。",
            "무음이거나 곡이 즉시 넘어가면 '다시 검사' 또는 아래 '원클릭 복구'로 Anisette / DRM 권한을 복구하세요."
        ]),
        ("仅启用像素等效优化，保留完整液态玻璃与高精度极光", [
            "僅啟用像素等效最佳化，保留完整液態玻璃與高精度極光",
            "Pixel-identical optimizations only; full Liquid Glass and high-precision aurora",
            "ピクセル等価の最適化のみ。液体ガラスと高精度オーロラを完全に維持",
            "픽셀 동일 최적화만 적용, 리퀴드 글래스와 고정밀 오로라 완전 유지"
        ]),
        ("推荐：视觉近乎无损，显著降低 GPU 占用", [
            "推薦：視覺近乎無損，顯著降低 GPU 佔用",
            "Recommended: near-lossless visuals with much lower GPU usage",
            "推奨：見た目はほぼ無損のまま GPU 使用率を大幅に削減",
            "권장: 거의 무손실 화질로 GPU 사용량을 크게 절감"
        ]),
        ("5-tap 玻璃、128px 极光与 0.5x 发光，适合核显与笔记本", [
            "5-tap 玻璃、128px 極光與 0.5x 發光，適合內顯與筆電",
            "5-tap glass, 128px aurora and 0.5x glow; for iGPUs and laptops",
            "5-tap ガラス、128px オーロラ、0.5x グロー。内蔵 GPU やノート PC 向け",
            "5-tap 글래스, 128px 오로라, 0.5x 글로우. 내장 GPU 및 노트북에 적합"
        ]),

        // --- Output Device Popover & Follow System Default ---
        ("跟随系统默认", ["跟隨系統預設", "Follow System Default", "システム既定に従う", "시스템 기본값 따르기"]),
        ("系统默认", ["系統預設", "Default", "デフォルト", "기본값"]),
        ("音频输出设备切换失败，请检查输出设备设置", [
            "音訊輸出裝置切換失敗，請檢查輸出裝置設定",
            "Failed to switch audio output device. Please check your output device settings.",
            "オーディオ出力デバイスの切替に失敗しました。出力デバイス設定を確認してください",
            "오디오 출력 장치 전환에 실패했습니다. 출력 장치 설정을 확인해 주세요"
        ]),
        ("当前系统未安装 OGG/Vorbis 解码器（可在 Microsoft Store 安装「Web 媒体扩展」），无法播放此 .ogg 文件", [
            "目前系統未安裝 OGG/Vorbis 解碼器（可在 Microsoft Store 安裝「Web 媒體延伸模組」），無法播放此 .ogg 檔案",
            "OGG/Vorbis decoder is not installed on this system (install \"Web Media Extensions\" from Microsoft Store) - unable to play this .ogg file",
            "このシステムには OGG/Vorbis デコーダーがインストールされていません（Microsoft Store で「Web メディア拡張機能」をインストールしてください）。この .ogg ファイルを再生できません",
            "이 시스템에 OGG/Vorbis 디코더가 설치되어 있지 않아 이 .ogg 파일을 재생할 수 없습니다 (Microsoft Store에서 '웹 미디어 확장'을 설치하세요)"
        ]),

        // --- NetEase Heartbeat Mode & Infinite Personal FM ---
        ("心动模式", ["心動模式", "Heartbeat Mode", "ハートビートモード", "하트비트 모드"]),
        ("私人 FM 已自动补充新曲", [
            "私人 FM 已自動補充新曲",
            "Personal FM auto-refilled new tracks",
            "パーソナルFMに新しい曲を自動追加しました",
            "개인 FM에 새 곡을 자동 추가했습니다"
        ]),

        // --- Spotify (Experimental) & Experimental Library Upload / Virtual Playlist ---
        ("Spotify (实验性)", [
            "Spotify (實驗性)",
            "Spotify (Beta)",
            "Spotify (実験的)",
            "Spotify (실험적)"
        ]),
        ("实验性功能：通过内置 Edge 网页引擎（Widevine）与 Spotify Web API 播放与控制曲库，目前处于测试阶段，可能存在较多 Bug", [
            "實驗性功能：透過內建 Edge 網頁引擎（Widevine）與 Spotify Web API 播放與控制曲庫，目前處於測試階段，可能存在較多 Bug",
            "Experimental: plays & controls Spotify via embedded Edge (Widevine) and Web API — beta feature, bugs expected",
            "実験的機能：内蔵 Edge（Widevine）と Spotify Web API で再生・操作（テスト段階のため不具合が生じる場合があります）",
            "실험적 기능: 내장 Edge(Widevine) 및 Spotify Web API로 재생 및 제어 (테스트 단계로 버그가 있을 수 있습니다)"
        ]),
        ("搜索 Spotify 歌曲、专辑、艺人，或粘贴 Spotify 链接", [
            "搜尋 Spotify 歌曲、專輯、藝人，或貼上 Spotify 連結",
            "Search Spotify tracks, albums, artists, or paste a Spotify link",
            "Spotify の曲・アルバム・アーティストを検索、またはリンクを貼付",
            "Spotify 노래, 앨범, 아티스트 검색 또는 Spotify 링크 붙여넣기"
        ]),
        ("Spotify (实验性) · 主页", [
            "Spotify (實驗性) · 首頁",
            "Spotify (Beta) · Home",
            "Spotify (実験的) · ホーム",
            "Spotify (실험적) · 홈"
        ]),
        ("Spotify · 发现与新发行", [
            "Spotify · 探索與新發行",
            "Spotify · Discover & New Releases",
            "Spotify · 見つける＆新着",
            "Spotify · 둘러보기 및 신곡"
        ]),
        ("Spotify · 随心听", [
            "Spotify · 隨心聽",
            "Spotify · Radio Mix",
            "Spotify · ラジオミックス",
            "Spotify · 라디오 믹스"
        ]),
        ("随心听", ["隨心聽", "Radio Mix", "ラジオミックス", "라디오 믹스"]),
        ("为你推荐", ["為你推薦", "Made For You", "あなたへのおすすめ", "맞춤 추천"]),
        ("Spotify 网页播放引擎 (实验性)", [
            "Spotify 網頁播放引擎 (實驗性)",
            "Spotify Web Player Engine (Experimental)",
            "Spotify Web 再生エンジン (実験的)",
            "Spotify 웹 재생 엔진 (실험적)"
        ]),
        ("实验性 / 测试功能：基于内置 Edge 网页引擎与 Spotify Web API，当前可能存在登录失效、限流或播控异常，欢迎反馈", [
            "實驗性 / 測試功能：基於內建 Edge 網頁引擎與 Spotify Web API，目前可能存在登入失效、限流或播控異常，歡迎回饋",
            "Experimental / Beta: powered by embedded Edge & Spotify Web API. Sign-in expiry, rate limits, or playback issues may occur — feedback welcome.",
            "実験的 / ベータ機能：内蔵 Edge と Spotify Web API を使用。認証切れ・レート制限・再生不具合が発生する場合があります。",
            "실험적 / 베타 기능: 내장 Edge 및 Spotify Web API 기반. 로그인 만료, 속도 제한 또는 재생 오류가 발생할 수 있습니다."
        ]),
        ("实验性 / 测试功能：当前可能存在登录失效、限流或播控异常，欢迎反馈", [
            "實驗性 / 測試功能：目前可能存在登入失效、限流或播控異常，歡迎回饋",
            "Experimental / Beta: sign-in expiry, rate limits, or playback issues may occur — feedback welcome",
            "実験的 / ベータ機能：認証切れ・レート制限・再生不具合が発生する場合があります",
            "실험적 / 베타 기능: 로그인 만료, 속도 제한 또는 재생 오류가 발생할 수 있습니다"
        ]),
        ("连接 Spotify 账号 (实验性)", [
            "連結 Spotify 帳號 (實驗性)",
            "Connect Spotify Account (Experimental)",
            "Spotify アカウントに接続 (実験的)",
            "Spotify 계정 연결 (실험적)"
        ]),
        ("点击下方按钮打开内置 Edge Spotify 网页窗口并登录，登录后自动捕获令牌并同步你的歌单、收藏歌曲与完整曲库播放。", [
            "點擊下方按鈕開啟內建 Edge Spotify 網頁視窗並登入，登入後自動擷取權杖並同步你的歌單、收藏歌曲與完整曲庫播放。",
            "Open the embedded Edge Spotify window to sign in; your token, playlists, liked songs, and full playback will sync automatically.",
            "下のボタンから内蔵 Edge の Spotify ウィンドウでログインすると、トークン・プレイリスト・お気に入り曲・再生が自動同期されます。",
            "아래 버튼으로 내장 Edge Spotify 창을 열어 로그인하면 토큰, 플레이리스트, 좋아요 곡 및 전체 재생이 자동 동기화됩니다."
        ]),
        ("打开 Spotify 登录窗口", [
            "開啟 Spotify 登入視窗",
            "Open Spotify Login",
            "Spotify ログインを開く",
            "Spotify 로그인 창 열기"
        ]),
        ("同步网页令牌", ["同步網頁權杖", "Sync Web Token", "Webトークン同期", "웹 토큰 동기화"]),
        ("粘贴令牌", ["貼上權杖", "Paste Token", "トークン貼付", "토큰 붙여넣기"]),
        ("验证账号", ["驗證帳號", "Verify Account", "アカウント確認", "계정 확인"]),
        ("关闭网页引擎", ["關閉網頁引擎", "Stop Web Engine", "Webエンジン停止", "웹 엔진 종료"]),
        ("运行中", ["執行中", "Running", "稼働中", "실행 중"]),
        ("未登录", ["未登入", "Signed Out", "未ログイン", "로그인 안 됨"]),
        ("Spotify 网页引擎运行中", [
            "Spotify 網頁引擎執行中",
            "Spotify Web engine running",
            "Spotify Web エンジン稼働中",
            "Spotify 웹 엔진 실행 중"
        ]),
        ("Spotify 网页引擎未启动（点击下方「打开 Spotify 登录窗口」一键启动）", [
            "Spotify 網頁引擎未啟動（點擊下方「開啟 Spotify 登入視窗」一鍵啟動）",
            "Spotify Web engine stopped (click Open Spotify Login below to launch)",
            "Spotify Web エンジン停止中（下の「Spotify ログインを開く」から起動）",
            "Spotify 웹 엔진 중지됨 (아래 'Spotify 로그인 창 열기'를 눌러 실행)"
        ]),
        ("使用独立 Edge 配置文件运行 open.spotify.com（支持 Widevine 完整曲库播放），登录后自动捕获令牌并同步进度。", [
            "使用獨立 Edge 設定檔執行 open.spotify.com（支援 Widevine 完整曲庫播放），登入後自動擷取權杖並同步進度。",
            "Runs open.spotify.com in an isolated Edge profile with Widevine full playback; auto-captures Bearer tokens and syncs progress locally.",
            "独立 Edge プロファイルで open.spotify.com を実行（Widevine全曲対応）。ログイン後にトークンと再生位置を自動同期します。",
            "독립 Edge 프로필에서 open.spotify.com을 실행(Widevine 전체 재생 지원)하며 로그인 후 토큰과 재생 상태를 자동 동기화합니다."
        ]),
        ("已关闭 Spotify 网页引擎进程", [
            "已關閉 Spotify 網頁引擎處理程序",
            "Spotify web engine stopped",
            "Spotify Web エンジンを終了しました",
            "Spotify 웹 엔진이 종료되었습니다"
        ]),
        ("多源上传资料库 (实验性)", [
            "多源上傳資料庫 (實驗性)",
            "Multi-Source Library Upload (Beta)",
            "マルチソースライブラリ追加 (実験的)",
            "멀티소스 보관함 업로드 (실험적)"
        ]),
        ("未命中自动下载 · NCM解密 · FLAC转ALAC · 写入资料库目录（测试阶段）", [
            "未命中自動下載 · NCM解密 · FLAC轉ALAC · 寫入資料庫目錄（測試階段）",
            "Auto-download · NCM decrypt · FLAC→ALAC · Stage to Library (Beta)",
            "未一致曲取得 · NCM復号 · FLAC→ALAC · ライブラリ出力（ベータ）",
            "미일치 곡 다운로드 · NCM 복호화 · FLAC→ALAC · 보관함 추가 (베타)"
        ]),
        // --- Idle Playback Guards, Timeouts, Lock Faults & Crash/Hang Startup Banners ---
        ("当前没有正在播放的歌曲", [
            "目前沒有正在播放的歌曲",
            "No song is currently playing",
            "現在再生中の曲はありません",
            "현재 재생 중인 곡이 없습니다"
        ]),
        ("播放启动超时，已自动恢复界面，请在设置查看日志", [
            "播放啟動逾時，已自動恢復介面，請在設定檢視日誌",
            "Playback startup timed out; UI recovered automatically. Check logs in Settings.",
            "再生の開始がタイムアウトしたため UI を自動復帰しました。設定からログをご確認ください",
            "재생 시작 시간이 초과되어 UI를 자동 복구했습니다. 설정에서 로그를 확인해 주세요."
        ]),
        ("正在关闭 Spotify 网页引擎...", [
            "正在關閉 Spotify 網頁引擎…",
            "Shutting down Spotify Web engine…",
            "Spotify Web エンジンを終了しています…",
            "Spotify 웹 엔진을 종료하는 중…"
        ]),
        ("无法解析一起听房间曲目信息，请稍后重试", [
            "無法解析一起聽房間曲目資訊，請稍後重試",
            "Unable to resolve Listen Together room track info. Please try again later.",
            "一緒に聴くルームの曲情報を取得できませんでした。しばらくしてから再試行してください",
            "함께 듣기 방의 곡 정보를 불러올 수 없습니다. 잠시 후 다시 시도해 주세요."
        ]),
        ("音频流解码出错（MF_SOURCE_READERF_ERROR）", [
            "音訊串流解碼出錯（MF_SOURCE_READERF_ERROR）",
            "Audio stream decoding error (MF_SOURCE_READERF_ERROR)",
            "音声ストリームのデコードエラー（MF_SOURCE_READERF_ERROR）",
            "오디오 스트림 디코딩 오류 (MF_SOURCE_READERF_ERROR)"
        ]),
        ("Edge CDP 写入超时", [
            "Edge CDP 寫入逾時",
            "Edge CDP write timed out",
            "Edge CDP への書き込みがタイムアウトしました",
            "Edge CDP 쓰기 시간이 초과되었습니다"
        ]),
        ("无效的数值参数", [
            "無效的數值參數",
            "Invalid numeric parameter",
            "無効な数値パラメータです",
            "유효하지 않은 숫자 매개변수입니다"
        ]),
        // Phase 2B multi-platform overhaul UI strings
        ("B 站音频 · 音乐与电台", [
            "B 站音訊 · 音樂與電台",
            "Bilibili Audio · Music & Radio",
            "Bilibili 音声・音楽＆ラジオ",
            "Bilibili 오디오 · 음악 및 라디오"
        ]),
        ("提取 Bilibili 视频纯音频流播放（支持音乐、电台、助眠、弹幕字幕歌词、CDN 优选与无损 FLAC）", [
            "擷取 Bilibili 影片純音訊串流播放（支援音樂、電台、助眠、彈幕字幕歌詞、CDN 優選與無損 FLAC）",
            "Stream pure audio from Bilibili videos (music, radio, sleep, CC subtitle lyrics, CDN preference & lossless FLAC)",
            "Bilibili動画から音声ストリームのみを抽出再生（音楽・ラジオ・ASMR・字幕歌詞・CDN選択・ロスレスFLAC対応）",
            "Bilibili 동영상에서 순수 오디오 스트림만 추출 재생 (음악, 라디오, 수면, 자막 가사, CDN 선택 및 무손실 FLAC 지원)"
        ]),
        ("支持 Spotify 令牌 / sp_dc 登录、个人资料库、每日歌单与完整曲库流式播放", [
            "支援 Spotify 權杖 / sp_dc 登入、個人資料庫、每日歌單與完整曲庫串流播放",
            "Supports Spotify token / sp_dc login, personal library, daily mixes & full-catalog streaming",
            "Spotify トークン / sp_dc ログイン、マイライブラリ、デイリーミックス、フルカタログ再生に対応",
            "Spotify 토큰 / sp_dc 로그인, 개인 보관함, 데일리 믹스 및 전체 카탈로그 스트리밍 지원"
        ]),
        ("标准 128k AAC", [
            "標準 128k AAC",
            "Standard 128k AAC",
            "標準 128k AAC",
            "표준 128k AAC"
        ]),
        ("高音质 256k AAC", [
            "高音質 256k AAC",
            "High 256k AAC",
            "高音質 256k AAC",
            "고음질 256k AAC"
        ]),
        ("自动优选", [
            "自動優選",
            "Auto",
            "自動選択",
            "자동 선택"
        ]),
        ("阿里云 UPOS", [
            "阿里雲 UPOS",
            "Aliyun UPOS",
            "Aliyun UPOS",
            "Aliyun UPOS"
        ]),
        ("腾讯云 UPOS", [
            "騰訊雲 UPOS",
            "Tencent UPOS",
            "Tencent UPOS",
            "Tencent UPOS"
        ]),
        ("华为云 UPOS", [
            "華為雲 UPOS",
            "Huawei UPOS",
            "Huawei UPOS",
            "Huawei UPOS"
        ]),
        ("海外 Akamai", [
            "海外 Akamai",
            "Akamai CDN",
            "Akamai (海外)",
            "해외 Akamai"
        ]),
        ("Spotify · 主页", [
            "Spotify · 首頁",
            "Spotify · Home",
            "Spotify・ホーム",
            "Spotify · 홈"
        ]),
        ("Spotify · 设置", [
            "Spotify · 設定",
            "Spotify · Settings",
            "Spotify・設定",
            "Spotify · 설정"
        ]),
        ("粘贴令牌 / sp_dc", [
            "貼上權杖 / sp_dc",
            "Paste Token / sp_dc",
            "トークン / sp_dc を貼付",
            "토큰 / sp_dc 붙여넣기"
        ]),
        ("Spotify 暂不支持直接写入云端歌单，请在 Spotify 网页窗口中收藏", [
            "Spotify 暫不支援直接寫入雲端歌單，請在 Spotify 網頁視窗中收藏",
            "Direct cloud playlist writes are not yet supported on Spotify; save tracks in the Spotify web window",
            "Spotify のクラウドプレイリスト直接書き込みは現在未対応です。Spotify ウェブウィンドウから追加してください",
            "Spotify 클라우드 플레이리스트 직접 쓰기는 아직 지원되지 않습니다. Spotify 웹 창에서 저장해 주세요"
        ]),
        ("Spotify 音质", [
            "Spotify 音質",
            "Spotify Quality",
            "Spotify 音質",
            "Spotify 음질"
        ]),
        ("听歌记录上报 (Scrobble)", [
            "聽歌紀錄回報 (Scrobble)",
            "Playback Scrobbling",
            "再生履歴を送信 (Scrobble)",
            "재생 기록 전송 (Scrobble)"
        ]),
        ("CDN 节点优选", [
            "CDN 節點優選",
            "CDN Node Preference",
            "CDN ノード優先設定",
            "CDN 노드 우선 설정"
        ]),
        ("优先杜比全景声音轨", [
            "優先杜比全景聲音軌",
            "Prefer Dolby Atmos Audio",
            "Dolby Atmos 音声を優先",
            "Dolby Atmos 오디오 우선"
        ]),
        ("已开启优先杜比全景声音轨（需系统安装杜比解码器）", [
            "已開啟優先杜比全景聲音軌（需系統安裝杜比解碼器）",
            "Dolby Atmos audio preference enabled (requires system Dolby decoder)",
            "Dolby Atmos 音声優先を有効にしました（システムに Dolby デコーダーが必要です）",
            "Dolby Atmos 오디오 우선을 켰습니다 (시스템 Dolby 디코더 필요)"
        ]),
        ("已关闭优先杜比全景声音轨（优先 FLAC / 192k AAC）", [
            "已關閉優先杜比全景聲音軌（優先 FLAC / 192k AAC）",
            "Dolby Atmos preference disabled (preferring FLAC / 192k AAC)",
            "Dolby Atmos 音声優先を無効にしました（FLAC / 192k AAC 優先）",
            "Dolby Atmos 오디오 우선을 껐습니다 (FLAC / 192k AAC 우선)"
        ]),
        ("听歌记录", [
            "聽歌紀錄",
            "Listening History",
            "再生履歴",
            "재생 기록"
        ]),
        ("最近播放", [
            "最近播放",
            "Recently Played",
            "最近の再生",
            "최근 재생"
        ]),
        ("听歌排行 · 周榜", [
            "聽歌排行 · 週榜",
            "Top Tracks · Weekly",
            "再生ランキング・週間",
            "재생 순위 · 주간"
        ]),
        ("听歌排行 · 总榜", [
            "聽歌排行 · 總榜",
            "Top Tracks · All Time",
            "再生ランキング・累計",
            "재생 순위 · 전체"
        ]),
        ("最近歌单与专辑", [
            "最近歌單與專輯",
            "Recent Playlists & Albums",
            "最近のプレイリストとアルバム",
            "최근 플레이리스트 및 앨범"
        ]),
        ("暂无听歌记录", [
            "暫無聽歌紀錄",
            "No Listening History Yet",
            "再生履歴はまだありません",
            "재생 기록이 아직 없습니다"
        ]),
        ("播放歌曲后会自动记录到这里，登录后也将同步云端听歌记录。", [
            "播放歌曲後會自動記錄到這裡，登入後也將同步雲端聽歌紀錄。",
            "Played tracks will appear here automatically, and cloud listening history will sync once signed in.",
            "再生した楽曲はここに自動記録され、ログインするとクラウド履歴も同期されます。",
            "재생한 곡이 여기에 자동으로 기록되며, 로그인하면 클라우드 재생 기록도 동기화됩니다."
        ]),
        ("暂无听歌排行数据", [
            "暫無聽歌排行資料",
            "No Top Tracks Data Yet",
            "再生ランキングデータがありません",
            "재생 순위 데이터가 없습니다"
        ]),
        ("请先登录账号，或播放更多歌曲以生成听歌排行。", [
            "請先登入帳號，或播放更多歌曲以產生聽歌排行。",
            "Sign in or play more tracks to populate your top tracks ranking.",
            "アカウントにログインするか、さらに楽曲を再生するとランキングが表示されます。",
            "계정에 로그인하거나 곡을 더 재생하면 재생 순위가 표시됩니다."
        ]),
        ("暂无最近歌单与专辑", [
            "暫無最近歌單與專輯",
            "No Recent Playlists or Albums",
            "最近のプレイリストやアルバムはありません",
            "최근 플레이리스트 또는 앨범이 없습니다"
        ]),
        ("收起 ▴", [
            "收起 ▴",
            "Collapse ▴",
            "折りたたむ ▴",
            "접기 ▴"
        ]),
        ("刚刚", [
            "剛剛",
            "Just now",
            "たった今",
            "방금 전"
        ]),
        // Phase 2C integrated multi-platform routes, actions, and lyrics labels
        ("网易云 · 我喜欢的音乐", [
            "網易雲 · 我喜歡的音樂",
            "NetEase · Liked Songs",
            "NetEase・お気に入りの曲",
            "NetEase · 좋아요 표시한 곡"
        ]),
        ("QQ 音乐 · 我喜欢的音乐", [
            "QQ 音樂 · 我喜歡的音樂",
            "QQ Music · Liked Songs",
            "QQ 音楽・お気に入りの曲",
            "QQ 뮤직 · 좋아요 표시한 곡"
        ]),
        ("稍后再看", [
            "稍後再看",
            "Watch Later",
            "後で見る",
            "나중에 볼 동영상"
        ]),
        ("B 站稍后再看列表", [
            "B 站稍後再看清單",
            "Bilibili Watch Later queue",
            "Bilibili 後で見るリスト",
            "Bilibili 나중에 볼 목록"
        ]),
        ("观看历史", [
            "觀看歷史",
            "Watch History",
            "再生履歴",
            "시청 기록"
        ]),
        ("B 站云端历史记录", [
            "B 站雲端歷史紀錄",
            "Bilibili cloud watch history",
            "Bilibili クラウド視聴履歴",
            "Bilibili 클라우드 시청 기록"
        ]),
        ("关注 UP 主动态", [
            "關注 UP 主動態",
            "Followed Uploaders Feed",
            "フォロー中投稿者の最新動画",
            "팔로우 업로더 새 소식"
        ]),
        ("已关注 UP 主最新投稿", [
            "已關注 UP 主最新投稿",
            "Latest uploads from followed creators",
            "フォロー中の投稿者の最新投稿",
            "팔로우한 업로더의 최신 업로드"
        ]),
        ("历史日推", [
            "歷史日推",
            "Past Daily Mixes",
            "過去の日替わり推薦",
            "이전 일일 추천"
        ]),
        ("每日 30 首", [
            "每日 30 首",
            "Daily 30",
            "デイリー30曲",
            "데일리 30곡"
        ]),
        ("投稿合集与系列", [
            "投稿合集與系列",
            "Collections & Series",
            "コレクション＆シリーズ",
            "컬렉션 및 시리즈"
        ]),
        ("相关内容", [
            "相關內容",
            "Related",
            "関連コンテンツ",
            "관련 콘텐츠"
        ]),
        ("Spotify 歌单", [
            "Spotify 歌單",
            "Spotify Playlist",
            "Spotify プレイリスト",
            "Spotify 플레이리스트"
        ]),
        ("B 站字幕歌词", [
            "B 站字幕歌詞",
            "Bilibili CC Subtitles",
            "Bilibili 字幕歌詞",
            "Bilibili 자막 가사"
        ]),
        ("Spotify 同步歌词", [
            "Spotify 同步歌詞",
            "Spotify Synced Lyrics",
            "Spotify 同期歌詞",
            "Spotify 싱크 가사"
        ]),
        ("Spotify 逐词歌词", [
            "Spotify 逐詞歌詞",
            "Spotify Word Lyrics",
            "Spotify 単語同期歌詞",
            "Spotify 단어별 가사"
        ]),
        // Backend descriptions, history empty states, quality/card badges & Spotify audio engine labels
        ("臻品母带 FLAC", [
            "臻品母帶 FLAC",
            "Master FLAC",
            "マスター FLAC",
            "마스터 FLAC"
        ]),
        ("本周听歌排行", [
            "本週聽歌排行",
            "Top Tracks This Week",
            "今週の再生ランキング",
            "이번 주 재생 순위"
        ]),
        ("所有时间排行", [
            "所有時間排行",
            "All-Time Top Tracks",
            "累計再生ランキング",
            "전체 기간 재생 순위"
        ]),
        ("每日推荐歌曲", [
            "每日推薦歌曲",
            "Daily Recommended Songs",
            "毎日のおすすめ曲",
            "오늘의 추천곡"
        ]),
        ("周榜", [
            "週榜",
            "Weekly",
            "週間",
            "주간"
        ]),
        ("雷达", [
            "雷達",
            "Radar",
            "レーダー",
            "레이더"
        ]),
        ("历史", [
            "歷史",
            "History",
            "履歴",
            "기록"
        ]),
        ("动态", [
            "動態",
            "Feed",
            "フィード",
            "피드"
        ]),
        ("提示：尚未登录 Spotify 账号，将先在 Spotify 曲库逐首匹配（登录后可自动写入云端歌单）。", [
            "提示：尚未登入 Spotify 帳號，將先在 Spotify 曲庫逐首配對（登入後可自動寫入雲端歌單）。",
            "Note: Not signed in to Spotify — tracks will be matched across the Spotify catalog first (sign in to save as a cloud playlist automatically).",
            "ヒント：Spotify 未ログインのため先に曲目のみ照合します（ログインするとクラウドプレイリストへ自動作成できます）。",
            "안내: Spotify에 로그인되어 있지 않아 먼저 카탈로그에서 곡을 매칭합니다 (로그인 시 클라우드 플레이리스트에 자동 저장됩니다)."
        ]),
        ("已连接 Spotify 账号：将自动逐首匹配 Spotify 曲库并新建云端歌单。", [
            "已連接 Spotify 帳號：將自動逐首配對 Spotify 曲庫並新建雲端歌單。",
            "Spotify account connected: tracks will be matched across Spotify and saved to a new cloud playlist.",
            "Spotify アカウント接続済：Spotify ライブラリから曲を照合し、新しいクラウドプレイリストを作成します。",
            "Spotify 계정 연결됨: Spotify 카탈로그에서 곡을 매칭하고 새 클라우드 플레이리스트를 생성합니다."
        ]),
        // Community feedback wave: QQ QR & Cookie diagnostics, Standalone Local Music & Lyrics Library, Trad-ZH Translation Auto-Hide
        ("QQ 扫码登录", [
            "QQ 掃碼登入",
            "QQ QR Sign In",
            "QQ でログイン",
            "QQ QR 로그인"
        ]),
        ("微信扫码登录", [
            "微信掃碼登入",
            "WeChat QR Sign In",
            "WeChat でログイン",
            "WeChat QR 로그인"
        ]),
        ("本地音乐", [
            "本地音樂",
            "Local Music",
            "ローカル音楽",
            "로컬 음악"
        ]),
        ("扫描中...", [
            "掃描中…",
            "Scanning…",
            "スキャン中…",
            "스캔 중…"
        ]),
        ("添加歌词库目录", [
            "新增歌詞庫資料夾",
            "Add Lyrics Folder",
            "歌詞フォルダを追加",
            "가사 폴더 추가"
        ]),
        ("配置 NAS", [
            "設定 NAS",
            "NAS Setup",
            "NAS 設定",
            "NAS 설정"
        ]),
        ("重新扫描", [
            "重新掃描",
            "Rescan",
            "再スキャン",
            "다시 스캔"
        ]),
        ("文件夹", [
            "資料夾",
            "Folders",
            "フォルダ",
            "폴더"
        ]),
        ("筛选本地歌曲、艺人或专辑...", [
            "篩選本地歌曲、藝人或專輯…",
            "Filter local songs, artists, or albums…",
            "ローカル曲・アーティスト・アルバムを絞り込み…",
            "로컬 노래, 아티스트 또는 앨범 필터링…"
        ]),
        ("暂无本地音乐", [
            "暫無本地音樂",
            "No Local Music",
            "ローカル音楽がありません",
            "로컬 음악이 없습니다"
        ]),
        ("正在扫描本地音乐...", [
            "正在掃描本地音樂…",
            "Scanning local music…",
            "ローカル音楽をスキャン中…",
            "로컬 음악 스캔 중…"
        ]),
        ("未找到匹配的本地艺人", [
            "未找到符合的本地藝人",
            "No matching local artists",
            "一致するローカルアーティストが見つかりません",
            "일치하는 로컬 아티스트가 없습니다"
        ]),
        ("在资源管理器中显示", [
            "在檔案總管中顯示",
            "Reveal in Explorer",
            "エクスプローラーで表示",
            "탐색기에서 표시"
        ]),
        ("本地曲库与歌词目录", [
            "本地曲庫與歌詞目錄",
            "Local Library & Lyrics Folders",
            "ローカル曲庫と歌詞フォルダ",
            "로컬 보관함 및 가사 폴더"
        ]),
        ("支持本机硬盘、SMB/UNC、WebDAV、Subsonic 与独立歌词库目录，自动读取内嵌/GBK/TTML 歌词。", [
            "支援本機硬碟、SMB/UNC、WebDAV、Subsonic 與獨立歌詞庫目錄，自動讀取內嵌/GBK/TTML 歌詞。",
            "Supports local drives, SMB/UNC, WebDAV, Subsonic, and standalone lyrics folders with automatic embedded/GBK/TTML lyrics.",
            "ローカルドライブ・SMB/UNC・WebDAV・Subsonic・歌詞フォルダに対応し、埋め込み/GBK/TTML歌詞を自動読み込みします。",
            "로컬 드라이브, SMB/UNC, WebDAV, Subsonic 및 독립 가사 폴더를 지원하며 내장/GBK/TTML 가사를 자동으로 불러옵니다."
        ]),
        ("繁体歌词自动隐藏翻译", [
            "繁體歌詞自動隱藏翻譯",
            "Auto-Hide Translation for Traditional Chinese Lyrics",
            "繁体字歌詞の翻訳を自動で隠す",
            "번체 중국어 가사 번역 자동 숨기기"
        ]),
        ("桌面悬浮歌词", [
            "桌面懸浮歌詞",
            "Desktop Floating Lyrics",
            "デスクトップ歌詞",
            "데스크톱 플로팅 가사"
        ]),
        ("解锁桌面歌词", [
            "解鎖桌面歌詞",
            "Unlock Desktop Lyrics",
            "デスクトップ歌詞のロックを解除",
            "데스크톱 가사 잠금 해제"
        ]),
        ("桌面歌词字号", [
            "桌面歌詞字級",
            "Desktop Lyrics Font Size",
            "デスクトップ歌詞の文字サイズ",
            "데스크톱 가사 글꼴 크기"
        ]),
        ("重置桌面歌词位置", [
            "重設桌面歌詞位置",
            "Reset Desktop Lyrics Position",
            "デスクトップ歌詞の位置をリセット",
            "데스크톱 가사 위치 초기화"
        ]),
        ("默认位置", [
            "預設位置",
            "Default",
            "デフォルトの位置",
            "기본 위치"
        ]),
        ("已锁定（鼠标穿透）", [
            "已鎖定（滑鼠穿透）",
            "Locked (Click-Through)",
            "ロック中（クリック透過）",
            "잠금됨 (클릭 통과)"
        ]),
        ("独立悬浮歌词窗", [
            "獨立懸浮歌詞視窗",
            "Floating Overlay Active",
            "フローティング表示中",
            "플로팅 오버레이 활성화됨"
        ]),
        ("解锁", [
            "解鎖",
            "Unlock",
            "解除",
            "해제"
        ]),
        ("词", [
            "詞",
            "Ly",
            "詞",
            "가"
        ]),
        ("AM Light 桌面歌词", [
            "AM Light 桌面歌詞",
            "AM Light Desktop Lyrics",
            "AM Light デスクトップ歌詞",
            "AM Light 데스크톱 가사"
        ]),
        // Surface style (3-way), 4-slot custom theme & solid/gradient background
        ("表面材质", ["表面材質", "Surface Style", "サーフェスの質感", "표면 스타일"]),
        ("毛玻璃", ["毛玻璃", "Frosted Glass", "すりガラス", "프로스트 글래스"]),
        ("毛玻璃不透明度", [
            "毛玻璃不透明度",
            "Frosted Glass Opacity",
            "すりガラスの不透明度",
            "프로스트 글래스 불투명도"
        ]),
        ("毛玻璃分辨率", [
            "毛玻璃解析度",
            "Frosted Glass Resolution",
            "すりガラスの解像度",
            "프로스트 글래스 해상도"
        ]),
        ("主题预设", ["主題預設", "Theme Presets", "テーマプリセット", "테마 프리셋"]),
        ("默认主题包", ["預設主題包", "Default Theme Pack", "デフォルトテーマパック", "기본 테마 팩"]),
        ("可用", ["可用", "Available", "利用可能", "사용 가능"]),
        ("已恢复默认主题包", ["已恢復預設主題包", "Restored default theme pack", "デフォルトテーマパックを復元しました", "기본 테마 팩을 복원했습니다"]),
        ("重置主题", ["重設主題", "Reset Theme", "テーマをリセット", "테마 초기화"]),
        ("深海蓝", ["深海藍", "Ocean", "深海", "오션 블루"]),
        ("墨森绿", ["墨森綠", "Forest", "森", "포레스트"]),
        ("暖杏米", ["暖杏米", "Apricot", "杏", "애프리콧"]),
        ("暮光紫", ["暮光紫", "Twilight", "夕暮れ", "트와일라잇"]),
        ("极夜黑", ["極夜黑", "Midnight", "極夜", "미드나이트"]),
        ("自定义配色", ["自訂配色", "Custom Palette", "カスタム配色", "사용자 색상"]),
        ("强调色", ["強調色", "Accent", "アクセント", "강조색"]),
        ("背景", ["背景", "Background", "背景", "배경"]),
        ("表面", ["表面", "Surface", "サーフェス", "표면"]),
        ("文字", ["文字", "Text", "テキスト", "텍스트"]),
        ("纯色 / 渐变", ["純色 / 漸層", "Solid / Gradient", "単色 / グラデーション", "단색 / 그라데이션"]),
        ("启用自定义渐变", ["啟用自訂漸層", "Custom Gradient", "カスタムグラデーション", "사용자 그라데이션"]),
        ("起点色", ["起點色", "Start", "開始色", "시작 색"]),
        ("中间色", ["中間色", "Middle", "中間色", "중간 색"]),
        ("终点色", ["終點色", "End", "終了色", "끝 색"]),
        ("+ 中间色", ["+ 中間色", "+ Middle", "+ 中間色", "+ 중간 색"]),
        ("移除中间色", ["移除中間色", "Remove Middle", "中間色を削除", "중간 색 제거"]),
        ("渐变角度", ["漸層角度", "Gradient Angle", "グラデーション角度", "그라데이션 각도"]),
        ("表面材质已切换为液态玻璃", [
            "表面材質已切換為液態玻璃",
            "Surface style set to Liquid Glass",
            "サーフェス質感を Liquid Glass に切り替えました",
            "표면 스타일이 Liquid Glass로 변경되었습니다"
        ]),
        ("表面材质已切换为毛玻璃（深色外框 + 悬停描边渐变高光）", [
            "表面材質已切換為毛玻璃（深色外框 + 懸停描邊漸層高光）",
            "Surface style set to Frosted Glass",
            "サーフェス質感をすりガラスに切り替えました",
            "표면 스타일이 프로스트 글래스로 변경되었습니다"
        ]),
        ("表面材质已切换为纯色 Solid（零模糊、零背景拷贝）", [
            "表面材質已切換為純色 Solid（零模糊、零背景拷貝）",
            "Surface style set to Solid (zero blur, zero backdrop copy)",
            "サーフェス質感を Solid（ブラー・コピーなし）に切り替えました",
            "표면 스타일이 Solid(블러 및 복사 없음)로 변경되었습니다"
        ]),
        ("置于任务栏上方", [
            "置於工作列上方",
            "Keep Above Taskbar",
            "タスクバーより手前に表示",
            "작업 표시줄 위에 표시"
        ]),
        ("逐字上浮", [
            "逐字上浮",
            "Word Lift",
            "単語ごとの浮き上がり",
            "단어별 떠오름"
        ]),
        ("逐字光学发光", [
            "逐字光學發光",
            "Optical Text Glow",
            "光学テキストグロー",
            "광학 텍스트 글로우"
        ]),
        ("发光强度", [
            "發光強度",
            "Glow Intensity",
            "発光の強さ",
            "발광 강도"
        ]),
        ("多声部与和声显示", [
            "多聲部與和聲顯示",
            "Multi-Vocal & Backing Vocals",
            "デュエット・コーラス表示",
            "듀엣 및 배경 보컬 표시"
        ]),
        ("显示模式", [
            "顯示模式",
            "Display Layout",
            "表示レイアウト",
            "표시 모드"
        ]),
        ("显示歌词翻译", [
            "顯示歌詞翻譯",
            "Show Translation",
            "翻訳を表示",
            "가사 번역 표시"
        ]),
        ("对齐方式", [
            "對齊方式",
            "Text Alignment",
            "文字揃え",
            "정렬 방식"
        ]),
        ("左对齐", [
            "靠左對齊",
            "Left",
            "左揃え",
            "왼쪽"
        ]),
        ("居中", [
            "置中",
            "Center",
            "中央",
            "가운데"
        ]),
        ("右对齐", [
            "靠右對齊",
            "Right",
            "右揃え",
            "오른쪽"
        ]),
        ("字体粗细", [
            "字體粗細",
            "Font Weight",
            "フォントの太さ",
            "글꼴 굵기"
        ]),
        ("不透明度", [
            "不透明度",
            "Opacity",
            "不透明度",
            "불투명도"
        ]),
        ("文字描边与阴影", [
            "文字描邊與陰影",
            "Text Outline & Shadow",
            "文字の縁取りと影",
            "텍스트 외곽선 및 그림자"
        ]),
        ("已唱歌词颜色", [
            "已唱歌詞顏色",
            "Sung Lyrics Color",
            "再生済み歌詞の色",
            "재생된 가사 색상"
        ]),
        ("未唱歌词颜色", [
            "未唱歌詞顏色",
            "Upcoming Lyrics Color",
            "これからの歌詞の色",
            "부르지 않은 가사 색상"
        ]),
        // Two-level Settings Home, Pill Segmented Controls & Unified Login Onboarding
        ("音源与账号登录", [
            "音源與帳號登入",
            "Sources & Accounts",
            "音源とアカウント",
            "음원 및 계정 로그인"
        ]),
        ("外观与材质", [
            "外觀與材質",
            "Appearance & Materials",
            "外観とマテリアル",
            "외관 및 재질"
        ]),
        ("歌词与桌面歌词", [
            "歌詞與桌面歌詞",
            "Lyrics & Desktop Overlay",
            "歌詞とデスクトップ歌詞",
            "가사 및 데스크톱 가사"
        ]),
        ("播放后端切换", [
            "播放後端切換",
            "Playback Backend",
            "再生バックエンド切替",
            "재생 백엔드 전환"
        ]),
        ("设置分类", [
            "設定分類",
            "Settings Categories",
            "設定カテゴリー",
            "설정 카테고리"
        ]),
        ("已连接", [
            "已連線",
            "Connected",
            "接続済み",
            "연결됨"
        ]),
        ("待配置", [
            "待設定",
            "Setup Needed",
            "要設定",
            "설정 필요"
        ]),
        ("已授权", [
            "已授權",
            "Authorized",
            "認証済み",
            "인증됨"
        ]),
        ("待登录", [
            "待登入",
            "Sign-In Pending",
            "ログイン待ち",
            "로그인 대기"
        ]),
        ("已登录", [
            "已登入",
            "Signed In",
            "ログイン済み",
            "로그인됨"
        ]),
        ("游客模式", [
            "訪客模式",
            "Guest Mode",
            "ゲストモード",
            "게스트 모드"
        ]),
        ("已配置", [
            "已設定",
            "Configured",
            "設定済み",
            "구성됨"
        ]),
        ("待添加", [
            "待新增",
            "Add Source",
            "未追加",
            "추가 필요"
        ]),
        ("云端歌单已同步", [
            "雲端歌單已同步",
            "Cloud library synced",
            "クラウドライブラリ同期済み",
            "클라우드 보관함 동기화됨"
        ]),
        ("支持 QQ / 微信扫码登录或粘贴完整 Cookie", [
            "支援 QQ / 微信掃碼登入或貼上完整 Cookie",
            "Sign in with QQ / WeChat QR or paste full Cookie",
            "QQ / WeChat QRまたはCookieでログイン",
            "QQ / 위챗 QR 로그인 또는 전체 쿠키 붙여넣기 지원"
        ]),
        ("独占输出", [
            "獨佔輸出",
            "Exclusive",
            "排他出力",
            "독점 출력"
        ]),
        ("发现新版本", [
            "發現新版本",
            "Update Available",
            "新バージョンあり",
            "새 버전 발견"
        ]),
        ("自动检查更新", [
            "自動檢查更新",
            "Auto-Check Updates",
            "自動更新確認",
            "자동 업데이트 확인"
        ]),
        ("手动检查更新", [
            "手動檢查更新",
            "Manual Update Check",
            "手動更新確認",
            "수동 업데이트 확인"
        ]),
        ("启动外部播放", [
            "啟動外部播放",
            "Play Externally",
            "外部再生開始",
            "외부 재생 시작"
        ]),
        ("当前步骤", [
            "目前步驟",
            "Current Step",
            "現在のステップ",
            "현재 단계"
        ]),
        ("已连接 Spotify 账号", [
            "已連線 Spotify 帳號",
            "Spotify account connected",
            "Spotify アカウントに接続済み",
            "Spotify 계정 연결됨"
        ]),
        ("刷新歌单", [
            "重新整理歌單",
            "Refresh Playlists",
            "プレイリストを更新",
            "플레이리스트 새로고침"
        ]),
        ("清除歌单缓存", [
            "清除歌單快取",
            "Clear Playlist Cache",
            "プレイリストのキャッシュを消去",
            "플레이리스트 캐시 지우기"
        ]),
        ("正在刷新歌单，请稍候…", [
            "正在重新整理歌單，請稍候…",
            "Refreshing playlists, please wait…",
            "プレイリストを更新しています…",
            "플레이리스트를 새로고침하는 중입니다…"
        ]),
        ("刷新过于频繁，请稍候再试（已规避风控）", [
            "重新整理過於頻繁，請稍候再試（已規避風控）",
            "Refreshing too frequently, please wait a moment (rate-limit protection)",
            "更新が頻繁すぎます。しばらくしてから再試行してください（制限回避）",
            "새로고침이 너무 잦습니다. 잠시 후 다시 시도해 주세요 (요청 제한 보호)"
        ]),
        ("正在刷新当前歌单曲目…", [
            "正在重新整理目前歌單曲目…",
            "Refreshing current playlist tracks…",
            "現在のプレイリストの曲目を更新しています…",
            "현재 플레이리스트 트랙을 새로고침하는 중…"
        ]),
        // --- Plugins & Extensions (Phase 1b) ---
        ("插件与扩展", ["外掛與擴充功能", "Plugins & Extensions", "プラグインと拡張機能", "플러그인 및 확장"]),
        ("插件", ["外掛", "Plugins", "プラグイン", "플러그인"]),
        ("安全模式已旁路", ["安全模式已略過", "Bypassed in Safe Mode", "セーフモードでバイパス", "안전 모드에서 우회됨"]),
        ("安全模式已启用", ["安全模式已啟用", "Safe Mode Active", "セーフモード有効", "안전 모드 활성화됨"]),
        ("第三方插件", ["第三方外掛", "Third-party plugins", "サードパーティ製プラグイン", "서드파티 플러그인"]),
        ("自定义着色器", ["自訂著色器", "Custom shaders", "カスタムシェーダー", "사용자 지정 셰이더"]),
        ("自定义歌词页", ["自訂歌詞頁", "Custom lyrics pages", "カスタム歌詞ページ", "사용자 지정 가사 페이지"]),
        ("原生 DSP", ["原生 DSP", "Native DSP", "ネイティブ DSP", "네이티브 DSP"]),
        ("第三方扩展", ["第三方擴充功能", "Third-party extensions", "サードパーティ拡張機能", "서드파티 확장"]),
        ("导入与管理", ["匯入與管理", "Import & Manage", "インポートと管理", "가져오기 및 관리"]),
        ("在线导入", ["線上匯入", "Import URL", "URL から追加", "URL 가져오기"]),
        ("导入文件", ["匯入檔案", "Import File", "ファイルを選択", "파일 가져오기"]),
        ("导入文件夹", ["匯入資料夾", "Import Folder", "フォルダを選択", "폴더 가져오기"]),
        ("打开目录", ["開啟目錄", "Open Folder", "フォルダを開く", "폴더 열기"]),
        ("已安装插件", ["已安裝外掛", "Installed Plugins", "インストール済みプラグイン", "설치된 플러그인"]),
        ("已启用", ["已啟用", "Enabled", "有効", "활성화됨"]),
        ("已停用", ["已停用", "Disabled", "無効", "비활성화됨"]),
        ("待信任", ["待信任", "Awaiting Trust", "信頼待ち", "신뢰 대기"]),
        ("音源", ["音源", "Source", "音源", "음원"]),
        ("转换", ["轉換", "Transform", "変換", "변환"]),
        ("评论", ["評論", "Comments", "コメント", "댓글"]),
        ("扩展", ["擴充", "Hooks", "拡張", "확장"]),
        ("主题", ["主題", "Theme", "テーマ", "테마"]),
        ("预设", ["預設", "Preset", "プリセット", "프리셋"]),
        ("着色器", ["著色器", "Shader", "シェーダー", "셰이더"]),
        ("画布歌词", ["畫布歌詞", "Canvas Lyrics", "キャンバス歌詞", "캔버스 가사"]),
        ("网页歌词", ["網頁歌詞", "Web Lyrics", "Web 歌詞", "웹 가사"]),
        ("展开设置", ["展開設定", "Show Settings", "設定を開く", "설정 펼치기"]),
        ("收起设置", ["收合設定", "Hide Settings", "設定を閉じる", "설정 접기"]),
        ("重载", ["重載", "Reload", "再読み込み", "다시 로드"]),
        ("移除", ["移除", "Remove", "削除", "제거"]),
        ("插件设置", ["外掛設定", "Plugin Settings", "プラグイン設定", "플러그인 설정"]),
        ("已加密保存", ["已加密儲存", "Encrypted", "暗号化済み", "암호화 저장됨"]),
        ("保存", ["儲存", "Save", "保存", "저장"]),
        ("选择目录", ["選擇目錄", "Choose Folder", "フォルダ選択", "폴더 선택"]),
        ("执行", ["執行", "Run", "実行", "실행"]),
        ("已移除插件", ["已移除外掛", "Plugin removed", "プラグインを削除しました", "플러그인이 제거되었습니다"]),
    ];

    let mut map = HashMap::with_capacity(entries.len() * 2);
    for &(k, v) in entries {
        map.insert(k, v);
    }
    map
});

fn pick(lang: ResolvedLang, choices: [&'static str; 4]) -> &'static str {
    match lang.idx() {
        Some(i) => choices[i],
        None => choices[0],
    }
}

pub(crate) fn has_exact_row(input: &str) -> bool {
    EXACT_TABLE.contains_key(input)
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Encodes a NUL-separated text for a Windows file dialog, such as `"歌词文件 (*.lrc)\0*.lrc\0\0"`,
/// with its names translated and its file patterns kept.
pub fn dialog_text_utf16(text: &str) -> Vec<u16> {
    let lang = active_resolved_language();
    let parts: Vec<String> = text.split('\0').map(|p| dialog_part_for(p, lang)).collect();
    parts.join("\0").encode_utf16().collect()
}

pub(crate) fn dialog_part_for(part: &str, lang: ResolvedLang) -> String {
    let (name, pattern) = part.split_at(part.find(" (*").unwrap_or(part.len()));
    format!("{}{pattern}", ui_label_for(name, lang))
}

/// Translates known AM Light UI strings and parameterized UI templates into the active language.
/// Zero-cost (`Cow::Borrowed`) when language is Simplified Chinese or when text contains no CJK
/// or is user/media metadata (song titles, artist names, album titles, lyrics) not in the UI table.
pub fn translate_ui_text<'a>(input: &'a str) -> Cow<'a, str> {
    let lang = active_resolved_language();
    translate_ui_text_for(input, lang)
}

/// Translates a short UI label such as a tab or button name. Everyday words that are also real
/// song or album names are translated only here, never by `draw_text` itself.
pub fn ui_label(input: &str) -> Cow<'_, str> {
    ui_label_for(input, active_resolved_language())
}

pub(crate) fn ui_label_for(input: &str, lang: ResolvedLang) -> Cow<'_, str> {
    crate::i18n_extra::lookup_label(input, lang).unwrap_or_else(|| translate_ui_text_for(input, lang))
}

pub fn translate_ui_text_for<'a>(input: &'a str, lang: ResolvedLang) -> Cow<'a, str> {
    match translate_ui_text_inner(input, lang) {
        Cow::Owned(text) if lang == ResolvedLang::En => Cow::Owned(singular_after_one(text)),
        out => out,
    }
}

/// "1 songs" → "1 song", "Added 1 song(s)" → "Added 1 song", "Added 3 song(s)" → "Added 3 songs".
/// Only nouns the templates count are touched, so names inside the text stay as they are.
fn singular_after_one(text: String) -> String {
    const COUNTED: [&str; 24] = [
        "songs", "albums", "artists", "tracks", "playlists", "items", "files", "folders", "plays",
        "followers", "episodes", "uploads", "parts", "picks", "warnings", "supporters", "channels",
        "commits", "results", "videos", "sources", "errors", "matches", "seconds",
    ];
    if !text.contains("(s)") && !text.contains("1 ") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    // Whether the last number was 1, and how many words ago ("1 local music folder(s)").
    let mut one: Option<usize> = None;
    let mut quoted = false;
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        // A quoted name is not a count.
        quoted |= word.contains('“');
        if quoted {
            quoted = !word.contains('”');
            out.push_str(word);
            continue;
        }
        let noun = word.trim_end_matches(|c: char| !c.is_ascii_alphabetic());
        if let Some((noun, tail)) = word.split_once("(s)") {
            out.push_str(noun);
            out.push_str(if one.is_some() { "" } else { "s" });
            out.push_str(tail);
        } else if one.is_some_and(|ago| ago <= 1) && COUNTED.contains(&noun) {
            let cut = if noun == "matches" { 2 } else { 1 };
            out.push_str(&noun[..noun.len() - cut]);
            out.push_str(&word[noun.len()..]);
        } else {
            out.push_str(word);
        }
        let number = word.trim_start_matches('(');
        if number.starts_with(|c: char| c.is_ascii_digit()) {
            one = (number == "1").then_some(0);
        } else if let Some(ago) = &mut one {
            *ago += 1;
        }
    }
    out
}

fn translate_ui_text_inner<'a>(input: &'a str, lang: ResolvedLang) -> Cow<'a, str> {
    if lang == ResolvedLang::ZhCn || input.is_empty() || !contains_cjk(input) {
        return Cow::Borrowed(input);
    }

    if let Some(&vals) = EXACT_TABLE.get(input) {
        return Cow::Borrowed(pick(lang, vals));
    }
    if let Some(hit) = crate::i18n_extra::lookup(input, lang) {
        return hit;
    }

    // Shelf headings with trailing ` ›`
    if let Some(stem) = input.strip_suffix(" ›") {
        if let Some(&vals) = EXACT_TABLE.get(stem) {
            return Cow::Owned(format!("{} ›", pick(lang, vals)));
        }
    }

    // O(1) first-char fast reject for media metadata (CJK song titles, artists, albums, lyrics)
    // before scanning parameterized UI prefixes (~10x faster on En/Ja/Ko/ZhTw locales!).
    let has_mid_dot = input.contains(" · ");
    let may_match_prefix = matches!(
        input.chars().next(),
        Some(
            '待' | '偏' | '一' | '房' | '主' | '邀' | '私' | '黑' | '实' | '播' | '前'
                | '声' | 'F' | '自' | '垂' | '当' | '源' | '正' | 'A' | '个' | '“'
                | '词' | '静' | '已' | '界' | '歌' | '背' | '艺' | 'D' | '检' | '发' | '版'
                | '出' | '预' | '会' | '命' | '切' | 'P' | '查' | '专' | '单' | '现' | '合' | '参'
                | '剩' | '定' | '本' | 'B' | '扫' | '获' | '验' | '推' | '同' | '被' | '虚' | '跟'
                | '多' | 'S' | '设' | '未' | '后' | '网' | '连' | '等' | '锁' | '看' | '目' | '尚'
                | '生' | '轮' | '管' | '匹' | '导' | '刷' | '0'..='9'
        )
    );
    if !may_match_prefix && !has_mid_dot {
        return Cow::Borrowed(input);
    }

    // Parameterized AM Light UI format templates (strictly preserving track/artist/playlist names!)
    if let Some(rest) = input.strip_prefix("查看全部 (") {
        if let Some(cnt) = rest.strip_suffix(") ›") {
            if !cnt.is_empty() && cnt.chars().all(|c| c.is_ascii_digit()) {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!("查看全部 ({cnt}) ›"),
                    ResolvedLang::En => format!("See All ({cnt}) ›"),
                    ResolvedLang::Ja => format!("すべて表示 ({cnt}) ›"),
                    ResolvedLang::Ko => format!("모두 보기 ({cnt}) ›"),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if let Some(body) = input.strip_suffix(')') {
        if let Some((cat, cnt)) = body.rsplit_once(" (") {
            if !cnt.is_empty()
                && cnt.chars().all(|c| c.is_ascii_digit())
                && matches!(
                    cat,
                    "专辑" | "单曲与 EP" | "现场专辑" | "合辑" | "参与作品"
                )
            {
                if let Some(&vals) = EXACT_TABLE.get(cat) {
                    return Cow::Owned(format!("{} ({cnt})", pick(lang, vals)));
                }
            }
        }
    }
    if let Some(rest) = input.strip_prefix("当前视频在 ") {
        if let Some(n) = rest.strip_suffix(" 个收藏夹中，将全部移除：") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("目前影片在 {n} 個收藏夾中，將全部移除："),
                ResolvedLang::En => format!("It will be removed from all {n} folders:"),
                ResolvedLang::Ja => format!("次の {n} 件のフォルダすべてから削除します："),
                ResolvedLang::Ko => format!("다음 폴더 {n}개에서 모두 제거합니다:"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(name) = input
        .strip_prefix("已从收藏夹「")
        .and_then(|s| s.strip_suffix("」移除"))
    {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("已從收藏夾「{name}」移除"),
            ResolvedLang::En => format!("Removed from \"{name}\""),
            ResolvedLang::Ja => format!("フォルダ「{name}」から削除しました"),
            ResolvedLang::Ko => format!("\"{name}\" 폴더에서 제거했습니다"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(name) = input
        .strip_prefix("已加入收藏夹「")
        .and_then(|s| s.strip_suffix('」'))
    {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("已加入收藏夾「{name}」"),
            ResolvedLang::En => format!("Added to \"{name}\""),
            ResolvedLang::Ja => format!("フォルダ「{name}」に追加しました"),
            ResolvedLang::Ko => format!("\"{name}\" 폴더에 추가했습니다"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(n) = input
        .strip_prefix("已从 ")
        .and_then(|s| s.strip_suffix(" 个收藏夹移除"))
    {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("已從 {n} 個收藏夾移除"),
            ResolvedLang::En => format!("Removed from {n} folders"),
            ResolvedLang::Ja => format!("{n} 件のフォルダから削除しました"),
            ResolvedLang::Ko => format!("폴더 {n}개에서 제거했습니다"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(err) = input.strip_prefix("获取投币状态失败，未投币：") {
        let p = pick(
            lang,
            [
                "取得投幣狀態失敗，未投幣：",
                "Could not check coin status; no coin was spent: ",
                "コインの状態を確認できないため、投入していません：",
                "코인 상태를 확인할 수 없어 코인을 주지 않았습니다: ",
            ],
        );
        return Cow::Owned(format!("{p}{err}"));
    }
    if let Some(rest) = input.strip_prefix("已刷新歌单（共 ") {
        if let Some(cnt) = rest.strip_suffix(" 个）") {
            if !cnt.is_empty() && cnt.chars().all(|c| c.is_ascii_digit()) {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!("已重新整理歌單（共 {cnt} 個）"),
                    ResolvedLang::En => format!("Playlists refreshed ({cnt} total)"),
                    ResolvedLang::Ja => format!("プレイリストを更新しました（計 {cnt} 件）"),
                    ResolvedLang::Ko => format!("플레이리스트를 새로고침했습니다 (총 {cnt}개)"),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if let Some(rest) = input.strip_prefix("偏好设置 (") {
        let p = pick(lang, ["偏好設定 (", "Preferences (", "環境設定 (", "환경설정 ("]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("一起听 · ") {
        let p = pick(lang, ["一起聽 · ", "Together · ", "一緒に聴く · ", "함께 듣기 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("房间号：") {
        let p = pick(lang, ["房間號：", "Room ID: ", "ルームID：", "방 ID: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("房间共享队列 (") {
        let p = pick(lang, ["房間共享佇列 (", "Shared Queue (", "共有キュー (", "공유 대기열 ("]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("主动邀请互关好友 (") {
        let p = pick(lang, ["主動邀請互關好友 (", "Invite Mutual Friends (", "相互フォローを招待 (", "맞팔 친구 초대 ("]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("邀请互关好友加入当前房间 (") {
        let p = pick(lang, ["邀請互關好友加入目前房間 (", "Invite Friends to Room (", "友達をルームに招待 (", "현재 방에 맞팔 초대 ("]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("私信邀请 (") {
        let p = pick(lang, ["私訊邀請 (", "Inbox Invites (", "DM 招待 (", "받은 초대 ("]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("黑胶 SVIP Lv.") {
        let p = pick(lang, ["黑膠 SVIP Lv.", "SVIP Lv.", "SVIP Lv.", "SVIP Lv."]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("黑胶 VIP Lv.") {
        let p = pick(lang, ["黑膠 VIP Lv.", "VIP Lv.", "VIP Lv.", "VIP Lv."]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("实时双向同步中 · ") {
        let p = pick(lang, ["即時雙向同步中 · ", "Live Sync Active · ", "双方向同期中 · ", "실시간 동기화 중 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("播放音量  ") {
        let p = pick(lang, ["播放音量  ", "Volume  ", "音量  ", "음량  "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("剩余 ") {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("剩餘 {rest}"),
            ResolvedLang::En => format!("{rest} left"),
            ResolvedLang::Ja => format!("残り {rest}"),
            ResolvedLang::Ko => format!("{rest} 남음"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("本地/NAS · ") {
        if let Some(n) = rest.strip_suffix(" 个源") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("本地/NAS · {n} 個來源"),
                ResolvedLang::En => format!("Local/NAS · {n} sources"),
                ResolvedLang::Ja => format!("ローカル/NAS · {n}件"),
                ResolvedLang::Ko => format!("로컬/NAS · 소스 {n}개"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("已配置 ") {
        if let Some(n) = rest.strip_suffix(" 个音乐源") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("已設定 {n} 個音樂來源"),
                ResolvedLang::En => format!("{n} music sources configured"),
                ResolvedLang::Ja => format!("{n}件の音源を設定済み"),
                ResolvedLang::Ko => format!("음악 소스 {n}개 설정됨"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("B 站 · ") {
        let p = pick(lang, ["B 站 · ", "Bilibili · ", "Bilibili · ", "Bilibili · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("验证 QQ 音乐账号失败: ") {
        let p = pick(lang, ["驗證 QQ 音樂帳號失敗: ", "QQ Music account verification failed: ", "QQ Music アカウント確認失敗: ", "QQ Music 계정 확인 실패: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("已添加 ") {
        if let Some(n) = rest.strip_suffix(" 个本地音乐文件夹，正在扫描曲库...") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("已新增 {n} 個本地音樂資料夾，正在掃描曲庫…"),
                ResolvedLang::En => format!("Added {n} local music folder(s) — scanning library…"),
                ResolvedLang::Ja => format!("ローカル音楽フォルダを {n} 件追加しました。スキャン中…"),
                ResolvedLang::Ko => format!("로컬 음악 폴더 {n}개를 추가했습니다. 보관함 스캔 중…"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("尚未添加音乐源（歌词库已索引 ") {
        if let Some(n) = rest.strip_suffix(" 份）") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("尚未新增音樂來源（歌詞庫已索引 {n} 份）"),
                ResolvedLang::En => format!("No music folders yet ({n} lyrics indexed)"),
                ResolvedLang::Ja => format!("音楽フォルダ未登録（歌詞インデックス {n} 件）"),
                ResolvedLang::Ko => format!("음악 소스 미등록 (가사 {n}개 인덱싱됨)"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("目录与歌词库 (") {
        if let Some(n) = rest.strip_suffix(") ▾") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("目錄與歌詞庫 ({n}) ▾"),
                ResolvedLang::En => format!("Folders & Lyrics ({n}) ▾"),
                ResolvedLang::Ja => format!("フォルダと歌詞庫 ({n}) ▾"),
                ResolvedLang::Ko => format!("폴더 및 가사 라이브러리 ({n}) ▾"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
        if let Some(n) = rest.strip_suffix(") ›") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("目錄與歌詞庫 ({n}) ›"),
                ResolvedLang::En => format!("Folders & Lyrics ({n}) ›"),
                ResolvedLang::Ja => format!("フォルダと歌詞庫 ({n}) ›"),
                ResolvedLang::Ko => format!("폴더 및 가사 라이브러리 ({n}) ›"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("共 ") {
        if let Some(n) = rest.strip_suffix(" 首") {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!("共 {n} 首"),
                    ResolvedLang::En => {
                        if n == "1" {
                            "1 song".to_string()
                        } else {
                            format!("{n} songs")
                        }
                    }
                    ResolvedLang::Ja => format!("全 {n} 曲"),
                    ResolvedLang::Ko => format!("총 {n}곡"),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if let Some(rest) = input.strip_prefix("· 已匹配 ") {
        if let Some(n) = rest.strip_suffix(" 首") {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!("· 已配對 {n} 首"),
                    ResolvedLang::En => format!("· {n} matched"),
                    ResolvedLang::Ja => format!("· {n} 曲マッチ済み"),
                    ResolvedLang::Ko => format!("· {n}곡 매칭됨"),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if let Some(n) = input.strip_suffix(" 首") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("{n} 首"),
                ResolvedLang::En => {
                    if n == "1" {
                        "1 song".to_string()
                    } else {
                        format!("{n} songs")
                    }
                }
                ResolvedLang::Ja => format!("{n} 曲"),
                ResolvedLang::Ko => format!("{n}곡"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("管理目录 (") {
        if let Some(n) = rest.strip_suffix(") ▾") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("管理目錄 ({n}) ▾"),
                ResolvedLang::En => format!("Manage Folders ({n}) ▾"),
                ResolvedLang::Ja => format!("フォルダ管理 ({n}) ▾"),
                ResolvedLang::Ko => format!("폴더 관리 ({n}) ▾"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
        if let Some(n) = rest.strip_suffix(") ›") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("管理目錄 ({n}) ›"),
                ResolvedLang::En => format!("Manage Folders ({n}) ›"),
                ResolvedLang::Ja => format!("フォルダ管理 ({n}) ›"),
                ResolvedLang::Ko => format!("폴더 관리 ({n}) ›"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("匹配 ") {
        if let Some(n) = rest.strip_suffix(" 项") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("符合 {n} 項"),
                ResolvedLang::En => format!("{n} matches"),
                ResolvedLang::Ja => format!("{n} 件一致"),
                ResolvedLang::Ko => format!("{n}개 일치"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some((songs, after_songs)) = input.split_once(" 首歌曲 · ") {
        if let Some((albums, after_albums)) = after_songs.split_once(" 张专辑 · ") {
            if let Some((artists, after_artists)) = after_albums.split_once(" 位艺人 · 歌词库 ") {
                if let Some(lyr) = after_artists.strip_suffix(" 份") {
                    return Cow::Owned(match lang {
                        ResolvedLang::ZhTw => format!("{songs} 首歌曲 · {albums} 張專輯 · {artists} 位藝人 · 歌詞庫 {lyr} 份"),
                        ResolvedLang::En => format!("{songs} songs · {albums} albums · {artists} artists · {lyr} lyrics"),
                        ResolvedLang::Ja => format!("{songs} 曲 · {albums} アルバム · {artists} アーティスト · 歌詞 {lyr} 件"),
                        ResolvedLang::Ko => format!("{songs}곡 · 앨범 {albums}개 · 아티스트 {artists}명 · 가사 {lyr}개"),
                        ResolvedLang::ZhCn => input.to_string(),
                    });
                }
            } else if let Some(after_lyr) = after_albums.strip_prefix("歌词库 ") {
                if let Some(lyr) = after_lyr.strip_suffix(" 份 · 扫描中...") {
                    return Cow::Owned(match lang {
                        ResolvedLang::ZhTw => format!("{songs} 首歌曲 · {albums} 張專輯 · 歌詞庫 {lyr} 份 · 掃描中…"),
                        ResolvedLang::En => format!("{songs} songs · {albums} albums · {lyr} lyrics · Scanning…"),
                        ResolvedLang::Ja => format!("{songs} 曲 · {albums} アルバム · 歌詞 {lyr} 件 · スキャン中…"),
                        ResolvedLang::Ko => format!("{songs}곡 · 앨범 {albums}개 · 가사 {lyr}개 · 스캔 중…"),
                        ResolvedLang::ZhCn => input.to_string(),
                    });
                }
                if let Some(lyr) = after_lyr.strip_suffix(" 份") {
                    return Cow::Owned(match lang {
                        ResolvedLang::ZhTw => format!("{songs} 首歌曲 · {albums} 張專輯 · 歌詞庫 {lyr} 份"),
                        ResolvedLang::En => format!("{songs} songs · {albums} albums · {lyr} lyrics"),
                        ResolvedLang::Ja => format!("{songs} 曲 · {albums} アルバム · 歌詞 {lyr} 件"),
                        ResolvedLang::Ko => format!("{songs}곡 · 앨범 {albums}개 · 가사 {lyr}개"),
                        ResolvedLang::ZhCn => input.to_string(),
                    });
                }
            }
        }
    }
    if let Some(err) = input.strip_prefix("代理服务器地址无效: ") {
        let p = pick(lang, ["代理伺服器位址無效: ", "Invalid proxy server address: ", "プロキシサーバーアドレスが無効です: ", "프록시 서버 주소가 잘못되었습니다: "]);
        return Cow::Owned(format!("{p}{err}"));
    }
    if let Some(rest) = input.strip_prefix("前往艺人 · ") {
        let p = pick(lang, ["前往藝人 · ", "Go to Artist · ", "アーティストへ · ", "아티스트로 이동 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("前往艺人 (") {
        if let Some(count) = rest.strip_suffix(" 位) ›") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("前往藝人 ({count} 位) ›"),
                ResolvedLang::En => format!("Go to Artist ({count}) ›"),
                ResolvedLang::Ja => format!("アーティストへ ({count} 組) ›"),
                ResolvedLang::Ko => format!("아티스트로 이동 ({count}명) ›"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
        if let Some(count) = rest.strip_suffix(" 位) ▾") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("前往藝人 ({count} 位) ▾"),
                ResolvedLang::En => format!("Go to Artist ({count}) ▾"),
                ResolvedLang::Ja => format!("アーティストへ ({count} 組) ▾"),
                ResolvedLang::Ko => format!("아티스트로 이동 ({count}명) ▾"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
        if let Some(count) = rest.strip_suffix(" 位)") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("前往藝人 ({count} 位)"),
                ResolvedLang::En => format!("Go to Artist ({count})"),
                ResolvedLang::Ja => format!("アーティストへ ({count} 組)"),
                ResolvedLang::Ko => format!("아티스트로 이동 ({count}명)"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("前往专辑 · ") {
        let p = pick(lang, ["前往專輯 · ", "Go to Album · ", "アルバムへ · ", "앨범으로 이동 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("前往播放列表 · ") {
        let p = pick(lang, ["前往播放清單 · ", "Go to Playlist · ", "プレイリストへ · ", "재생목록으로 이동 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("声场宽度  ") {
        let p = pick(lang, ["聲場寬度  ", "Stage Width  ", "音場幅  ", "음장 폭  "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("房间混响  ") {
        let p = pick(lang, ["房間混響  ", "Room Ambience  ", "リバーブ  ", "공간 잔향  "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("FFT 频谱 · ") {
        let p = pick(lang, ["FFT 頻譜 · ", "FFT Spectrum · ", "FFT スペクトラム · ", "FFT 스펙트럼 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("声谱瀑布 · ") {
        let p = pick(lang, ["聲譜瀑布 · ", "Spectrogram · ", "スペクトログラム · ", "스펙트로그램 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("实测 · 置信度 ") {
        let p = pick(lang, ["實測 · 信心度 ", "Measured · Confidence ", "実測 · 信頼度 ", "실측 · 신뢰도 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("实测 · ") {
        let p = pick(lang, ["實測 · ", "Measured · ", "実測 · ", "실측 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("自适应 ") {
        let p = pick(lang, ["自適應 ", "Adaptive ", "自動 ", "자동 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("垂直同步 ") {
        let p = pick(lang, ["垂直同步 ", "VSync ", "VSync ", "수직동기화 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("自定义 ") {
        let p = pick(lang, ["自訂 ", "Custom ", "カスタム ", "사용자 지정 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("当前屏幕 ") {
        if let Some((hz, tgt)) = rest.split_once(" · 目标刷新率：") {
            let tgt_tr = translate_ui_text_for(tgt, lang);
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("目前螢幕 {hz} · 目標更新率：{tgt_tr}"),
                ResolvedLang::En => format!("Display {hz} · Target: {tgt_tr}"),
                ResolvedLang::Ja => format!("現在の画面 {hz} · 目標: {tgt_tr}"),
                ResolvedLang::Ko => format!("현재 디스플레이 {hz} · 목표: {tgt_tr}"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("当前 ") {
        if let Some((px, _)) = rest.split_once(" · 可选直角或拖动滑杆") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("目前 {px} · 可選直角或拖動滑桿精細調節圓角大小"),
                ResolvedLang::En => format!("Current {px} · Pick a preset or drag slider to fine-tune corners"),
                ResolvedLang::Ja => format!("現在 {px} · プリセット選択またはスライダーで角丸を調整"),
                ResolvedLang::Ko => format!("현재 {px} · 프리셋 선택 또는 슬라이더로 모서리 조절"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("源歌单：「") {
        if let Some((title, tail)) = rest.split_once("」 · 共 ") {
            let num = tail.trim_end_matches(" 首歌曲");
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("來源歌單：「{title}」 · 共 {num} 首歌曲"),
                ResolvedLang::En => format!("Source: \"{title}\" · {num} tracks"),
                ResolvedLang::Ja => format!("元プレイリスト：「{title}」・全 {num} 曲"),
                ResolvedLang::Ko => format!("원본: \"{title}\" · 총 {num}곡"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("正在匹配歌曲... 已命中 ") {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("正在配對歌曲… 已命中 {rest}"),
            ResolvedLang::En => format!("Matching tracks… Matched {rest}"),
            ResolvedLang::Ja => format!("楽曲を照合中… 一致 {rest}"),
            ResolvedLang::Ko => format!("곡 매칭 중… 일치 {rest}"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("发现新版本 ") {
        let p = pick(lang, ["發現新版本 ", "Update Available: ", "新バージョン ", "새 버전 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("当前版本 ") {
        let p = pick(lang, ["目前版本 ", "Current ", "現在 ", "현재 버전 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("正在下载更新 ") {
        let p = pick(lang, ["正在下載更新 ", "Downloading update ", "アップデートをダウンロード中 ", "업데이트 다운로드 중 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("已更新至 ") {
        let p = pick(lang, ["已更新至 ", "Updated to ", "更新完了: ", "업데이트 완료: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("版本 ") {
        let p = pick(lang, ["版本 ", "Version ", "バージョン ", "버전 "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("AM Light · ") {
        let sub = translate_ui_text_for(rest, lang);
        return Cow::Owned(format!("AM Light · {sub}"));
    }
    if let Some(rest) = input.strip_prefix("个人资料库授权：已持久保存 (") {
        let inner = rest.trim_end_matches(')').trim_end_matches(" 字符");
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("個人資料庫授權：已持久儲存 ({inner} 字元)"),
            ResolvedLang::En => format!("Library Token: Saved ({inner} chars)"),
            ResolvedLang::Ja => format!("ライブラリToken：保存済み ({inner} 文字)"),
            ResolvedLang::Ko => format!("보관함 토큰: 저장됨 ({inner}자)"),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("“") {
        if let Some(q) = rest.strip_suffix("” 的搜索结果") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("「{q}」的搜尋結果"),
                ResolvedLang::En => format!("Search results for \"{q}\""),
                ResolvedLang::Ja => format!("「{q}」の検索結果"),
                ResolvedLang::Ko => format!("\"{q}\" 검색 결과"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("词曲作者：") {
        let p = pick(lang, ["詞曲作者：", "Songwriters: ", "作詞・作曲：", "작사·작곡: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("当前接管：") {
        let p = pick(lang, ["目前接管：", "Connected: ", "連携中：", "연동 중: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("歌词来源已切换为：") {
        let p = pick(lang, ["歌詞來源已切換為：", "Lyrics source set to: ", "歌詞ソースを切替：", "가사 소스 변경: "]);
        let tail = translate_ui_text_for(rest, lang);
        return Cow::Owned(format!("{p}{tail}"));
    }
    if let Some(rest) = input.strip_prefix("歌词来源：") {
        let p = pick(lang, ["歌詞來源：", "Lyrics Source: ", "歌詞ソース：", "가사 소스: "]);
        let tail = translate_ui_text_for(rest, lang);
        return Cow::Owned(format!("{p}{tail}"));
    }
    if let Some(rest) = input.strip_prefix("已缓存 ") {
        if let Some((cnt, _)) = rest.split_once(" 个详情页") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("已快取 {cnt} 個詳情頁 · 按 F5 可隨時強制重新整理目前頁面"),
                ResolvedLang::En => format!("{cnt} detail pages cached · Press F5 anytime to force refresh"),
                ResolvedLang::Ja => format!("{cnt} 件の詳細をキャッシュ済 · F5 キーでいつでも強制更新"),
                ResolvedLang::Ko => format!("상세 페이지 {cnt}개 캐시됨 · F5 키로 언제든 강제 새로고침"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
        if let Some((cnt, _)) = rest.split_once(" 项") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("已快取 {cnt} 項"),
                ResolvedLang::En => format!("{cnt} cached"),
                ResolvedLang::Ja => format!("{cnt} 件キャッシュ済"),
                ResolvedLang::Ko => format!("{cnt}개 캐시됨"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("艺人 · ") {
        let p = pick(lang, ["藝人 · ", "Artist · ", "アーティスト · ", "아티스트 · "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("DRM 授权状态正常") {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("DRM 授權狀態正常{rest}"),
            ResolvedLang::En => "DRM authorization healthy (ADI identity files writable)".to_string(),
            ResolvedLang::Ja => "DRM認証ステータス正常（ADIファイル書込可能）".to_string(),
            ResolvedLang::Ko => "DRM 인증 상태 정상 (ADI 파일 쓰기 가능)".to_string(),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("DRM 目录状态正常") {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("DRM 目錄狀態正常{rest}"),
            ResolvedLang::En => "DRM folder healthy (identity files initialize on first official playback)".to_string(),
            ResolvedLang::Ja => "DRMフォルダ正常（初回再生時に自動初期化）".to_string(),
            ResolvedLang::Ko => "DRM 폴더 상태 정상 (첫 재생 시 자동 초기화)".to_string(),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("检测到 DRM 身份文件不可写") {
        return Cow::Owned(match lang {
            ResolvedLang::ZhTw => format!("偵測到 DRM 身分檔案不可寫{rest}"),
            ResolvedLang::En => "Read-only DRM identity files detected — click 1-Click Repair to fix".to_string(),
            ResolvedLang::Ja => "書込不可のDRMファイルを検出 — ワンクリック修復を実行してください".to_string(),
            ResolvedLang::Ko => "쓰기 불가 DRM 파일 감지됨 — 원클릭 복구를 실행하세요".to_string(),
            ResolvedLang::ZhCn => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("出现错误 (") {
        if let Some(cnt) = rest.strip_suffix(") · 点击查看") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("出現錯誤 ({cnt}) · 點擊查看"),
                ResolvedLang::En => format!("Errors ({cnt}) · Click to view"),
                ResolvedLang::Ja => format!("エラー ({cnt}) · クリックして確認"),
                ResolvedLang::Ko => format!("오류 ({cnt}) · 클릭하여 확인"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("播放异常详情 (") {
        if let Some((cnt, tail)) = rest.split_once(" 条 · ") {
            let ts = tail.trim_end_matches(')');
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("播放異常詳情 ({cnt} 條 · {ts})"),
                ResolvedLang::En => format!("Playback Mismatch Details ({cnt} · {ts})"),
                ResolvedLang::Ja => format!("再生異常の詳細 ({cnt} 件 · {ts})"),
                ResolvedLang::Ko => format!("재생 오류 상세 ({cnt}건 · {ts})"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("发送指令：") {
        let (cmd_part, err_part) = match rest.split_once(" · 返回错误码：") {
            Some((c, e)) => (c, Some(e)),
            None => (rest, None),
        };
        return Cow::Owned(match (lang, err_part) {
            (ResolvedLang::ZhTw, Some(e)) => format!("發送指令：{cmd_part} · 返回錯誤碼：{e}"),
            (ResolvedLang::ZhTw, None) => format!("發送指令：{cmd_part}"),
            (ResolvedLang::En, Some(e)) => format!("Sent Command: {cmd_part} · Error Code: {e}"),
            (ResolvedLang::En, None) => format!("Sent Command: {cmd_part}"),
            (ResolvedLang::Ja, Some(e)) => format!("送信コマンド：{cmd_part} · エラーコード：{e}"),
            (ResolvedLang::Ja, None) => format!("送信コマンド：{cmd_part}"),
            (ResolvedLang::Ko, Some(e)) => format!("전송 명령: {cmd_part} · 오류 코드: {e}"),
            (ResolvedLang::Ko, None) => format!("전송 명령: {cmd_part}"),
            (ResolvedLang::ZhCn, _) => input.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("预期曲目：") {
        let p = pick(lang, ["預期曲目：", "Expected Track: ", "期待した曲：", "예상 트랙: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("实际播放：") {
        let p = pick(lang, ["實際播放：", "Actual Playing: ", "実際の再生：", "실제 재생: "]);
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("会话内已记录最近 ") {
        if let Some((cnt, _)) = rest.split_once(" 条异常，完整诊断上下文均已写入 amlight.log") {
            return Cow::Owned(match lang {
                ResolvedLang::ZhTw => format!("工作階段內已記錄最近 {cnt} 條異常，完整診斷內容均已寫入 amlight.log"),
                ResolvedLang::En => format!("{cnt} recent mismatch events recorded this session — full diagnostics written to amlight.log"),
                ResolvedLang::Ja => format!("このセッションで直近 {cnt} 件の異常を記録済み（詳細は amlight.log に出力）"),
                ResolvedLang::Ko => format!("이 세션에서 최근 {cnt}건의 오류가 기록되었습니다 (상세 로그: amlight.log)"),
                ResolvedLang::ZhCn => input.to_string(),
            });
        }
    }
    if let Some(rest) = input.strip_prefix("推送至 Apple Music (") {
        let p = pick(
            lang,
            [
                "推送至 Apple Music (",
                "Send to Apple Music (",
                "Apple Music へ送信 (",
                "Apple Music으로 전송 (",
            ],
        );
        return Cow::Owned(format!("{p}{rest}"));
    }
    if let Some(rest) = input.strip_prefix("待同步至 Apple Music 资料库（") {
        let p = pick(
            lang,
            [
                "待同步至 Apple Music 資料庫（",
                "Pending Sync to Apple Music Library (",
                "Apple Music ライブラリ同期待ち（",
                "Apple Music 보관함 동기화 대기 (",
            ],
        );
        let tail = if matches!(lang, ResolvedLang::En | ResolvedLang::Ko) {
            rest.replace(" 首）", " tracks)").replace('）', ")")
        } else {
            rest.to_string()
        };
        return Cow::Owned(format!("{p}{tail}"));
    }
    if let Some(rest) = input.strip_prefix("跟随系统默认 (") {
        if let Some(dev) = rest.strip_suffix(')') {
            let p = pick(
                lang,
                [
                    "跟隨系統預設 (",
                    "Follow System Default (",
                    "システム既定に従う (",
                    "시스템 기본값 따르기 (",
                ],
            );
            return Cow::Owned(format!("{p}{dev})"));
        }
    }
    if let Some(rest) = input.strip_prefix("检测到锁重入死锁保护 [") {
        if let Some((lock, tail)) = rest.split_once("]（持有点: ") {
            if let Some((held_at, tail2)) = tail.split_once(" -> 重入点: ") {
                if let Some(attempted_at) = tail2.strip_suffix("），已自动拦截避免卡死") {
                    return Cow::Owned(match lang {
                        ResolvedLang::ZhTw => format!(
                            "偵測到鎖重入死鎖保護 [{lock}]（持有點: {held_at} -> 重入點: {attempted_at}），已自動攔截避免卡死"
                        ),
                        ResolvedLang::En => format!(
                            "Reentrant lock guard triggered [{lock}] (held at: {held_at} -> re-entered at: {attempted_at}); blocked automatically to prevent freeze"
                        ),
                        ResolvedLang::Ja => format!(
                            "ロック再入デッドロック保護を検出 [{lock}]（保持箇所: {held_at} -> 再入箇所: {attempted_at}）。フリーズ防止のため自動遮断しました"
                        ),
                        ResolvedLang::Ko => format!(
                            "재진입 잠금 데드락 보호 감지 [{lock}] (보유 위치: {held_at} -> 재진입 위치: {attempted_at}). 응답 없음 방지를 위해 자동 차단했습니다"
                        ),
                        ResolvedLang::ZhCn => input.to_string(),
                    });
                }
            }
        }
    }
    if let Some(rest) = input.strip_prefix("等待锁超时 [") {
        if let Some((lock, tail)) = rest.split_once("]（持锁线程 ") {
            if let Some((holder_tid, tail2)) = tail.split_once(" @ ") {
                if let Some((held_at, tail3)) = tail2.split_once("，已持有 ") {
                    if let Some((held_ms, tail4)) = tail3.split_once("ms，等待 ") {
                        if let Some((waited_ms, tail5)) = tail4.split_once("ms，请求点: ") {
                            if let Some(attempted_at) = tail5.strip_suffix("），已自动报错兜底") {
                                return Cow::Owned(match lang {
                                    ResolvedLang::ZhTw => format!(
                                        "等待鎖逾時 [{lock}]（持鎖執行緒 {holder_tid} @ {held_at}，已持有 {held_ms}ms，等待 {waited_ms}ms，請求點: {attempted_at}），已自動報錯兜底"
                                    ),
                                    ResolvedLang::En => format!(
                                        "Lock wait timed out [{lock}] (holder thread {holder_tid} @ {held_at}, held {held_ms}ms, waited {waited_ms}ms, site: {attempted_at}); recovered safely"
                                    ),
                                    ResolvedLang::Ja => format!(
                                        "ロック待機がタイムアウトしました [{lock}]（保持スレッド {holder_tid} @ {held_at}、保持 {held_ms}ms、待機 {waited_ms}ms、要求箇所: {attempted_at}）。安全に復帰しました"
                                    ),
                                    ResolvedLang::Ko => format!(
                                        "잠금 대기 시간 초과 [{lock}] (보유 스레드 {holder_tid} @ {held_at}, 보유 {held_ms}ms, 대기 {waited_ms}ms, 요청 위치: {attempted_at}). 안전하게 복구했습니다"
                                    ),
                                    ResolvedLang::ZhCn => input.to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(rest) = input.strip_prefix("锁状态已损坏并自动恢复 [") {
        if let Some((lock, tail)) = rest.split_once("]（请求点: ") {
            if let Some(site) = tail.strip_suffix("），已执行兜底清理") {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!(
                        "鎖狀態已損毀並自動恢復 [{lock}]（請求點: {site}），已執行兜底清理"
                    ),
                    ResolvedLang::En => format!(
                        "Poisoned lock recovered [{lock}] (site: {site}); fallback cleanup completed"
                    ),
                    ResolvedLang::Ja => format!(
                        "破損したロック状態を自動回復しました [{lock}]（要求箇所: {site}）。フォールバック整理を完了しました"
                    ),
                    ResolvedLang::Ko => format!(
                        "손상된 잠금 상태를 자동 복구했습니다 [{lock}] (요청 위치: {site}). 안전 정리를 완료했습니다"
                    ),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if let Some(rest) = input.strip_prefix("锁状态已损坏 [") {
        if let Some((lock, tail)) = rest.split_once("]（请求点: ") {
            if let Some(site) = tail.strip_suffix("），已自动拦截避免卡死") {
                return Cow::Owned(match lang {
                    ResolvedLang::ZhTw => format!(
                        "鎖狀態已損毀 [{lock}]（請求點: {site}），已自動攔截避免卡死"
                    ),
                    ResolvedLang::En => format!(
                        "Lock state poisoned [{lock}] (site: {site}); blocked automatically to prevent freeze"
                    ),
                    ResolvedLang::Ja => format!(
                        "ロック状態が破損しています [{lock}]（要求箇所: {site}）。フリーズ防止のため自動遮断しました"
                    ),
                    ResolvedLang::Ko => format!(
                        "잠금 상태가 손상되었습니다 [{lock}] (요청 위치: {site}). 응답 없음 방지를 위해 자동 차단했습니다"
                    ),
                    ResolvedLang::ZhCn => input.to_string(),
                });
            }
        }
    }
    if !input.contains(" · ") {
        if let Some(rest) = input.strip_prefix("已登录：") {
            let p = pick(lang, ["已登入：", "Signed in: ", "ログイン中：", "로그인됨: "]);
            return Cow::Owned(format!("{p}{rest}"));
        }
    }
    if let Some(translated_pe) = translate_pe_static_segment(input, lang) {
        return Cow::Owned(translated_pe);
    }
    if let Some(translated_hist) = translate_history_badge_segment(input, lang) {
        return Cow::Owned(translated_hist);
    }
    if let Some(translated_loc) = translate_local_lyrics_segment(input, lang) {
        return Cow::Owned(translated_loc);
    }
    if input.contains(" · ") {
        // Translate known UI-only composite quality/channel/diagnostic badges
        // (e.g. "Hi-Res 无损 · 杜比全景声", "1.1792.39942.0 · 1.1792+ 标准分支 · PE 静态解析 (56 项)")
        let parts: Vec<&str> = input.split(" · ").collect();
        let mut any_hit = false;
        let mapped: Vec<Cow<'_, str>> = parts
            .iter()
            .map(|p| {
                if let Some(&vals) = EXACT_TABLE.get(*p) {
                    any_hit = true;
                    Cow::Borrowed(pick(lang, vals))
                } else if let Some(hit) = crate::i18n_extra::lookup(p, lang) {
                    any_hit = true;
                    hit
                } else if let Some(pe) = translate_pe_static_segment(p, lang) {
                    any_hit = true;
                    Cow::Owned(pe)
                } else if let Some(hist) = translate_history_badge_segment(p, lang) {
                    any_hit = true;
                    Cow::Owned(hist)
                } else if let Some(loc) = translate_local_lyrics_segment(p, lang) {
                    any_hit = true;
                    Cow::Owned(loc)
                } else if let Some(cache) = translate_cache_detail_segment(p, lang) {
                    any_hit = true;
                    Cow::Owned(cache)
                } else if let Some(rest) = p.strip_prefix("已登录：") {
                    any_hit = true;
                    let pre = pick(lang, ["已登入：", "Signed in: ", "ログイン中：", "로그인됨: "]);
                    Cow::Owned(format!("{pre}{rest}"))
                } else if p.starts_with(|c: char| c.is_ascii_digit()) {
                    // A count such as "12 首"; names are left alone.
                    let count = translate_ui_text_inner(p, lang);
                    any_hit |= count != *p;
                    count
                } else {
                    Cow::Borrowed(*p)
                }
            })
            .collect();
        if any_hit {
            return Cow::Owned(mapped.join(" · "));
        }
    }

    Cow::Borrowed(input)
}

fn translate_history_badge_segment(seg: &str, lang: ResolvedLang) -> Option<String> {
    if let Some(pnum) = seg.strip_prefix("播放 P") {
        if !pnum.is_empty() && pnum.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("播放 P{pnum}"),
                ResolvedLang::En => format!("Play P{pnum}"),
                ResolvedLang::Ja => format!("P{pnum} を再生"),
                ResolvedLang::Ko => format!("P{pnum} 재생"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(rest) = seg.strip_prefix("播放 ") {
        if let Some(cnt) = rest.strip_suffix(" 次") {
            if !cnt.is_empty() && cnt.chars().all(|c| c.is_ascii_digit()) {
                return Some(match lang {
                    ResolvedLang::ZhTw => format!("播放 {cnt} 次"),
                    ResolvedLang::En => format!("{cnt} plays"),
                    ResolvedLang::Ja => format!("{cnt} 回再生"),
                    ResolvedLang::Ko => format!("{cnt}회 재생"),
                    ResolvedLang::ZhCn => seg.to_string(),
                });
            }
        }
    }
    if let Some(cnt) = seg.strip_suffix(" 次") {
        if !cnt.is_empty() && cnt.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("{cnt} 次"),
                ResolvedLang::En => format!("{cnt} plays"),
                ResolvedLang::Ja => format!("{cnt} 回"),
                ResolvedLang::Ko => format!("{cnt}회"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(ts) = seg.strip_prefix("看到 ") {
        if !ts.is_empty() && ts.chars().all(|c| c.is_ascii_digit() || c == ':') {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("看到 {ts}"),
                ResolvedLang::En => format!("At {ts}"),
                ResolvedLang::Ja => format!("{ts} まで再生"),
                ResolvedLang::Ko => format!("{ts}까지 재생"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(n) = seg.strip_suffix(" 分钟前") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("{n} 分鐘前"),
                ResolvedLang::En => format!("{n}m ago"),
                ResolvedLang::Ja => format!("{n} 分前"),
                ResolvedLang::Ko => format!("{n}분 전"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(n) = seg.strip_suffix(" 小时前") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("{n} 小時前"),
                ResolvedLang::En => format!("{n}h ago"),
                ResolvedLang::Ja => format!("{n} 時間前"),
                ResolvedLang::Ko => format!("{n}시간 전"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(n) = seg.strip_suffix(" 天前") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("{n} 天前"),
                ResolvedLang::En => format!("{n}d ago"),
                ResolvedLang::Ja => format!("{n} 日前"),
                ResolvedLang::Ko => format!("{n}일 전"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    None
}

fn translate_local_lyrics_segment(seg: &str, lang: ResolvedLang) -> Option<String> {
    if let Some(n) = seg.strip_suffix(" 首歌曲") {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Some(match lang {
                ResolvedLang::ZhTw => format!("{n} 首歌曲"),
                ResolvedLang::En => format!("{n} songs"),
                ResolvedLang::Ja => format!("{n} 曲"),
                ResolvedLang::Ko => format!("{n}곡"),
                ResolvedLang::ZhCn => seg.to_string(),
            });
        }
    }
    if let Some(rest) = seg.strip_prefix("歌词库 ") {
        if let Some(n) = rest.strip_suffix(" 份") {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return Some(match lang {
                    ResolvedLang::ZhTw => format!("歌詞庫 {n} 份"),
                    ResolvedLang::En => format!("{n} Lyrics"),
                    ResolvedLang::Ja => format!("歌詞庫 {n} 件"),
                    ResolvedLang::Ko => format!("가사 {n}개"),
                    ResolvedLang::ZhCn => seg.to_string(),
                });
            }
        }
    }
    if let Some(rest) = seg.strip_prefix("已配置 ") {
        if let Some(n) = rest.strip_suffix(" 个音乐源") {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                return Some(match lang {
                    ResolvedLang::ZhTw => format!("已設定 {n} 個音樂來源"),
                    ResolvedLang::En => format!("{n} music sources configured"),
                    ResolvedLang::Ja => format!("{n}件の音源を設定済み"),
                    ResolvedLang::Ko => format!("음악 소스 {n}개 설정됨"),
                    ResolvedLang::ZhCn => seg.to_string(),
                });
            }
        }
    }
    if let Some((l_part, rest)) = seg.split_once(" 个歌词库目录（") {
        if let Some(n_part) = rest.strip_suffix(" 份歌词）") {
            if !l_part.is_empty()
                && l_part.chars().all(|c| c.is_ascii_digit())
                && !n_part.is_empty()
                && n_part.chars().all(|c| c.is_ascii_digit())
            {
                return Some(match lang {
                    ResolvedLang::ZhTw => format!("{l_part} 個歌詞庫目錄（{n_part} 份歌詞）"),
                    ResolvedLang::En => format!("{l_part} lyrics folders ({n_part} files)"),
                    ResolvedLang::Ja => format!("歌詞フォルダ {l_part} 件（{n_part} 曲分）"),
                    ResolvedLang::Ko => format!("가사 폴더 {l_part}개 ({n_part}개 가사)"),
                    ResolvedLang::ZhCn => seg.to_string(),
                });
            }
        }
    }
    None
}

/// Segments of the artwork and local music rows on the cache page, such as
/// `本地封面 1.2 MB (3 张，保留)`.
fn translate_cache_detail_segment(seg: &str, lang: ResolvedLang) -> Option<String> {
    const HEADS: [(&str, [&str; 4]); 4] = [
        ("在线封面 ", ["線上封面 ", "Online artwork ", "オンラインアートワーク ", "온라인 아트워크 "]),
        ("本地封面 ", ["本地封面 ", "Local artwork ", "ローカルアートワーク ", "로컬 아트워크 "]),
        ("歌词 ", ["歌詞 ", "Lyrics ", "歌詞 ", "가사 "]),
        ("索引/歌单 ", ["索引/歌單 ", "Index/playlists ", "索引/プレイリスト ", "색인/플레이리스트 "]),
    ];
    if let Some(n) = seg.strip_prefix("本地 ").and_then(|r| r.strip_suffix(" 曲")) {
        n.parse::<usize>().ok()?;
        return Some(match lang {
            ResolvedLang::ZhTw => format!("本地 {n} 曲"),
            ResolvedLang::En => format!("{n} local songs"),
            ResolvedLang::Ja => format!("ローカル {n} 曲"),
            ResolvedLang::Ko => format!("로컬 {n}곡"),
            ResolvedLang::ZhCn => seg.to_string(),
        });
    }
    let (heads, rest) = HEADS
        .iter()
        .find_map(|(zh, heads)| seg.strip_prefix(zh).map(|rest| (heads, rest)))?;
    let (size, note) = rest.strip_suffix(')')?.split_once(" (")?;
    let kept = pick(lang, ["保留", "kept", "保持", "유지"]);
    let note = if note == "保留" {
        kept.to_string()
    } else if let Some(n) = note.strip_suffix(" 张，保留") {
        match lang {
            ResolvedLang::ZhTw => format!("{n} 張，{kept}"),
            ResolvedLang::En => format!("{n}, {kept}"),
            ResolvedLang::Ja => format!("{n} 枚、{kept}"),
            _ => format!("{n}개, {kept}"),
        }
    } else if let Some(n) = note.strip_suffix(" 张").or_else(|| note.strip_suffix(" 首")) {
        n.parse::<usize>().ok()?;
        match lang {
            ResolvedLang::ZhTw => note.replace('张', "張"),
            ResolvedLang::En => n.to_string(),
            ResolvedLang::Ja => format!("{n} 件"),
            _ => format!("{n}개"),
        }
    } else {
        return None;
    };
    Some(format!("{}{size} ({note})", pick(lang, *heads)))
}

fn translate_pe_static_segment(seg: &str, lang: ResolvedLang) -> Option<String> {
    let rest = seg.strip_prefix("PE 静态解析 (")?;
    let cnt = rest.strip_suffix(" 项)")?;
    Some(match lang {
        ResolvedLang::ZhTw => format!("PE 靜態解析 ({cnt} 項)"),
        ResolvedLang::En => format!("PE Static ({cnt} cmds)"),
        ResolvedLang::Ja => format!("PE 静的解析 ({cnt} 件)"),
        ResolvedLang::Ko => format!("PE 정적 분석 ({cnt}개)"),
        ResolvedLang::ZhCn => seg.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compat_and_mismatch_ui_strings_translate_in_all_five_locales() {
        let exact_keys = [
            "出现播放错误 · 点击查看",
            "检测中…",
            "安装 Apple Music",
            "未检测到微软商店版 Apple Music 客户端",
            "打开日志目录",
            "正在检测…",
            "已清除记录",
            "播放异常，建议更新 Apple Music",
            "播放的歌曲与所选不一致",
            "未能切换歌曲，请重试",
            "播放异常，请重试",
        ];

        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(
                !contains_cjk(&en),
                "English translation still contains CJK: {en}"
            );
        }

        // Dynamic templates & composite ` · ` lines
        let templates = [
            "出现错误 (3) · 点击查看",
            "播放失败，请重试（-50）",
            "1.1540.23042.0 版本较旧，已使用兼容模式。建议更新至 1.1792 或更高版本",
            "播放异常详情 (2 条 · 14:32:08)",
            "发送指令：StartOrQueuePlayback (ID 5000) · 返回错误码：-50",
            "发送指令：SkipToNextItem (ID 5007)",
            "预期曲目：Song A (ID: 12345)",
            "实际播放：Song B (ID: 67890)",
            "会话内已记录最近 4 条异常，完整诊断上下文均已写入 amlight.log",
            "1.1792.39942.0 · 1.1792+ 标准分支 · PE 静态解析 (56 项)",
            "1.1540.23042.0 · 已切换旧版兼容模式（建议升级至 1.1792+）",
            "1.1792.39942.0，兼容性正常",
        ];

        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(
                    tr.as_ref(),
                    sample,
                    "template failed to translate '{sample}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(
                !contains_cjk(&en),
                "English template translation still contains CJK: {en}"
            );
        }
    }

    #[test]
    fn artist_release_categories_and_tabs_translate_in_all_five_locales() {
        let exact_cases: &[(&str, &str, &str, &str, &str)] = &[
            ("全部", "全部", "All", "すべて", "전체"),
            ("专辑", "專輯", "Albums", "アルバム", "앨범"),
            ("专辑与单曲", "專輯與單曲", "Albums & Singles", "アルバム＆シングル", "앨범 및 싱글"),
            ("单曲与 EP", "單曲與 EP", "Singles & EPs", "シングル＆EP", "싱글 및 EP"),
            ("现场专辑", "現場專輯", "Live Albums", "ライブアルバム", "라이브 앨범"),
            ("合辑", "合輯", "Compilations", "コンピレーション", "컴필레이션"),
            ("参与作品", "參與作品", "Appears On", "参加作品", "참여 앨범"),
            ("查看全部", "查看全部", "See All", "すべて表示", "모두 보기"),
        ];

        for &(zh_cn, zh_tw, en, ja, ko) in exact_cases {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(
                !contains_cjk(en),
                "English artist category still contains CJK: {en}"
            );
        }

        let dynamic_cases: &[(&str, &str, &str, &str, &str)] = &[
            ("专辑 (13)", "專輯 (13)", "Albums (13)", "アルバム (13)", "앨범 (13)"),
            ("单曲与 EP (42)", "單曲與 EP (42)", "Singles & EPs (42)", "シングル＆EP (42)", "싱글 및 EP (42)"),
            ("现场专辑 (2)", "現場專輯 (2)", "Live Albums (2)", "ライブアルバム (2)", "라이브 앨범 (2)"),
            ("合辑 (2)", "合輯 (2)", "Compilations (2)", "コンピレーション (2)", "컴필레이션 (2)"),
            ("参与作品 (10)", "參與作品 (10)", "Appears On (10)", "参加作品 (10)", "참여 앨범 (10)"),
            ("查看全部 (42) ›", "查看全部 (42) ›", "See All (42) ›", "すべて表示 (42) ›", "모두 보기 (42) ›"),
            ("查看全部 (2) ›", "查看全部 (2) ›", "See All (2) ›", "すべて表示 (2) ›", "모두 보기 (2) ›"),
        ];

        for &(zh_cn, zh_tw, en, ja, ko) in dynamic_cases {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(
                !contains_cjk(en),
                "English dynamic artist tab/button still contains CJK: {en}"
            );
        }

        // Negative guard: non-numeric parenthetical titles must never be mangled
        assert_eq!(
            translate_ui_text_for("专辑 (Deluxe)", ResolvedLang::En),
            "专辑 (Deluxe)"
        );
        assert_eq!(
            translate_ui_text_for("参与作品 (Live)", ResolvedLang::Ja),
            "参与作品 (Live)"
        );
    }

    #[test]
    fn local_nas_bilibili_and_sleep_timer_translate_in_all_five_locales() {
        let exact_keys = [
            "本地与 NAS",
            "B 站音频",
            "本地与 NAS 音乐库",
            "B 站音频 · 助眠与电台",
            "添加本地文件夹",
            "打开音频文件",
            "添加网络源",
            "重新扫描曲库",
            "测试连接",
            "保存并扫描",
            "音频音质档位",
            "省流 64k",
            "标准 132k",
            "极高 192k",
            "无损 FLAC · 杜比",
            "定时关闭",
            "播完当前曲目后暂停",
            "定时关闭：已暂停播放",
            "播完后",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "剩余 28:14",
            "30 分钟后暂停播放",
            "本地/NAS · 2 个源",
            "已配置 3 个音乐源",
            "B 站 · 助眠电台",
            "将在下一首播放 4 首歌曲",
            "已添加 4 首歌曲到待播清单",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
        }
        assert!(!contains_cjk(&translate_ui_text_for("剩余 28:14", ResolvedLang::En)));
        assert!(!contains_cjk(&translate_ui_text_for("30 分钟后暂停播放", ResolvedLang::En)));
        assert!(!contains_cjk(&translate_ui_text_for("本地/NAS · 2 个源", ResolvedLang::En)));
        assert!(!contains_cjk(&translate_ui_text_for("将在下一首播放 4 首歌曲", ResolvedLang::En)));
    }

    #[test]
    fn am_upload_virtual_playlist_and_sync_strings_translate_in_all_five_locales() {
        let exact_keys = [
            "未命中歌曲自动下载转码并上传 Apple Music 资料库",
            "打开导入目录",
            "上传本地音频",
            "正在上传…",
            "同步至 Apple Music",
            "同步资料库",
            "正在同步…",
            "取消同步",
            "重新同步",
            "从播放列表中移除",
            "移除",
            "删除播放列表",
            "添加到播放列表",
            "被 Apple Music 拒收 (Not Added)",
            "被拒收 · 重试",
            "本地播放列表",
            "混合播放列表",
            "播放列表与文件夹",
            "已取消同步",
            "授权已过期，请在设置中重新配置个人资料库授权",
            "待同步",
            "上传到 Apple Music",
            "待同步",
            "等待云端确认",
            "未验证 · 重试",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "推送至 Apple Music (3)",
            "同步资料库（4）",
            "同步（2）",
            "待同步至 Apple Music 资料库（5 首）",
            "Apple Music 不支持此文件：corrupt.m4a",
            "本地播放列表 · 3 首",
            "待同步 6 首（实验性）",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
        }
        assert!(!contains_cjk(&translate_ui_text_for("待同步至 Apple Music 资料库（5 首）", ResolvedLang::En)));
        assert!(!contains_cjk(&translate_ui_text_for("同步（2）", ResolvedLang::En)));
        assert!(!contains_cjk(&translate_ui_text_for("待同步 6 首（实验性）", ResolvedLang::En)));
    }

    #[test]
    fn tray_output_popover_heartbeat_and_fm_translate_in_all_five_locales() {
        let exact_keys = [
            "显示主窗口",
            "播放 / 暂停",
            "上一首",
            "下一首",
            "退出 AM Light",
            "关闭 AM Light",
            "要最小化到托盘还是退出？",
            "记住我的选择（可在设置中修改）",
            "最小化到托盘",
            "直接退出",
            "关闭窗口时",
            "每次询问",
            "AM Light 已最小化到托盘",
            "点击托盘图标可恢复窗口",
            "托盘图标不可用，已最小化到任务栏",
            "跟随系统默认",
            "使用 Windows 默认设备",
            "系统默认",
            "输出设备",
            "未检测到输出设备",
            "心动模式",
            "请先登录网易云音乐",
            "“我喜欢的音乐”中没有歌曲",
            "私人 FM 已自动补充新曲",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "跟随系统默认 (Speakers Realtek)",
            "已开启心动模式",
            "已开启私人 FM",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn visual_render_tier_strings_translate_in_all_five_locales() {
        let keys = [
            "视觉渲染档位",
            "歌词标注强调效果",
            "自动检测强调效果",
            "发光",
            "原装后端配置引导",
            "配置已完成 · 查看教程",
            "已完成 0/3 步 · 点击展开配置教程",
            "已完成 1/3 步 · 点击展开配置教程",
            "已完成 2/3 步 · 点击展开配置教程",
            "打开商店",
            "1. 安装并登录原装客户端",
            "从 Microsoft Store 安装 Apple Music（推荐 >= 1.1792），登录已订阅账号并任选曲目播放 1 秒激活本机权限。",
            "2. 同步原装端账号与地区",
            "点击右侧「同步原装端」自动读取订阅状态与内容地区。",
            "3. 配置个人资料库 Token",
            "点击「打开网页端」登录 music.apple.com，按 F12 → Application → Cookies 复制 media-user-token 并点「粘贴保存」。",
            "4. 播放异常 / 点歌秒切修复",
            "若出现无声或秒切，点击「重新检测」或下方「一键修复」处理 Anisette / DRM 权限。",
        ];
        for key in keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        // Exact check for single-char tier labels (`高`/`中`/`低`) & shared-glyph chips (`放大`/`飘动`)
        assert_eq!(translate_ui_text_for("高", ResolvedLang::ZhCn), "高");
        assert_eq!(translate_ui_text_for("高", ResolvedLang::ZhTw), "高");
        assert_eq!(translate_ui_text_for("高", ResolvedLang::En), "High");
        assert_eq!(translate_ui_text_for("高", ResolvedLang::Ja), "高");
        assert_eq!(translate_ui_text_for("高", ResolvedLang::Ko), "높음");

        assert_eq!(translate_ui_text_for("中", ResolvedLang::ZhCn), "中");
        assert_eq!(translate_ui_text_for("中", ResolvedLang::ZhTw), "中");
        assert_eq!(translate_ui_text_for("中", ResolvedLang::En), "Medium");
        assert_eq!(translate_ui_text_for("中", ResolvedLang::Ja), "中");
        assert_eq!(translate_ui_text_for("中", ResolvedLang::Ko), "중간");

        assert_eq!(translate_ui_text_for("低", ResolvedLang::ZhCn), "低");
        assert_eq!(translate_ui_text_for("低", ResolvedLang::ZhTw), "低");
        assert_eq!(translate_ui_text_for("低", ResolvedLang::En), "Low");
        assert_eq!(translate_ui_text_for("低", ResolvedLang::Ja), "低");
        assert_eq!(translate_ui_text_for("低", ResolvedLang::Ko), "낮음");

        for (zh_cn, zh_tw, en, ja, ko) in [
            ("发光", "發光", "Glow", "発光", "발광"),
            ("放大", "放大", "Scale", "拡大", "확대"),
            ("飘动", "飄動", "Float", "浮遊", "부유"),
        ] {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
        }
    }

    #[test]
    fn spotify_and_experimental_upload_strings_translate_in_all_five_locales() {
        let exact_keys = [
            "Spotify (实验性)",
            "实验性功能：通过内置 Edge 网页引擎（Widevine）与 Spotify Web API 播放与控制曲库，目前处于测试阶段，可能存在较多 Bug",
            "搜索 Spotify 歌曲、专辑、艺人，或粘贴 Spotify 链接",
            "Spotify (实验性) · 主页",
            "Spotify · 发现与新发行",
            "Spotify · 随心听",
            "Spotify · 喜欢的歌曲",
            "Spotify 网页播放引擎 (实验性)",
            "实验性 / 测试功能：基于内置 Edge 网页引擎与 Spotify Web API，当前可能存在登录失效、限流或播控异常，欢迎反馈",
            "连接 Spotify 账号 (实验性)",
            "打开 Spotify 登录窗口",
            "同步网页令牌",
            "粘贴令牌",
            "验证账号",
            "关闭网页引擎",
            "同步到 Apple Music（实验性）",
            "上传歌曲（实验性）",
            "同步到 Apple Music（实验性）",
            "本地播放列表 · 未同步",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "待同步 3 首（实验性）",
            "已登录：Alice · 音质：128k AAC · 已同步登录状态",
            "音质：128k AAC",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn lyrics_cover_clarity_strings_translate_in_all_five_locales() {
        let exact_cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "歌词页封面清晰度",
                "歌詞頁封面清晰度",
                "Lyrics Cover Clarity",
                "歌詞画面のカバー画質",
                "가사 화면 커버 선명도",
            ),
            ("自动", "自動", "Auto", "自動", "자동"),
            ("开启压缩", "開啟壓縮", "Compressed", "圧縮オン", "압축 켜기"),
            ("关闭压缩", "關閉壓縮", "Uncompressed", "圧縮オフ", "압축 끄기"),
        ];

        for &(zh_cn, zh_tw, en, ja, ko) in exact_cases {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(
                !contains_cjk(en),
                "English lyrics cover clarity string still contains CJK: {en}"
            );
        }
    }

    #[test]
    fn multi_artist_picker_and_submenu_strings_translate_in_all_five_locales() {
        let exact_cases: &[(&str, &str, &str, &str, &str)] = &[(
            "选择要前往的艺人",
            "選擇要前往的藝人",
            "Choose Artist",
            "アーティストを選択",
            "아티스트 선택",
        )];
        for &(zh_cn, zh_tw, en, ja, ko) in exact_cases {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(!contains_cjk(en), "English string contains CJK: {en}");
        }

        let templates: &[(&str, &str, &str, &str, &str)] = &[
            (
                "前往艺人 (3 位) ›",
                "前往藝人 (3 位) ›",
                "Go to Artist (3) ›",
                "アーティストへ (3 組) ›",
                "아티스트로 이동 (3명) ›",
            ),
            (
                "前往艺人 (2 位) ▾",
                "前往藝人 (2 位) ▾",
                "Go to Artist (2) ▾",
                "アーティストへ (2 組) ▾",
                "아티스트로 이동 (2명) ▾",
            ),
            (
                "前往艺人 · Tyler, The Creator",
                "前往藝人 · Tyler, The Creator",
                "Go to Artist · Tyler, The Creator",
                "アーティストへ · Tyler, The Creator",
                "아티스트로 이동 · Tyler, The Creator",
            ),
            (
                "未找到艺人“SZA”",
                "未找到藝人「SZA」",
                "Artist “SZA” not found",
                "アーティスト「SZA」が見つかりません",
                "아티스트 ‘SZA’을(를) 찾을 수 없습니다",
            ),
            (
                "将在下一首播放《Song》",
                "將在下一首播放《Song》",
                "“Song” will play next",
                "「Song」を次に再生します",
                "‘Song’이(가) 다음에 재생됩니다",
            ),
        ];
        for &(zh_cn, zh_tw, en, ja, ko) in templates {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(!contains_cjk(en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn native_player_device_and_ogg_errors_translate_in_all_five_locales() {
        let exact_cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "音频输出设备切换失败，请检查输出设备设置",
                "音訊輸出裝置切換失敗，請檢查輸出裝置設定",
                "Failed to switch audio output device. Please check your output device settings.",
                "オーディオ出力デバイスの切替に失敗しました。出力デバイス設定を確認してください",
                "오디오 출력 장치 전환에 실패했습니다. 출력 장치 설정을 확인해 주세요",
            ),
            (
                "当前系统未安装 OGG/Vorbis 解码器（可在 Microsoft Store 安装「Web 媒体扩展」），无法播放此 .ogg 文件",
                "目前系統未安裝 OGG/Vorbis 解碼器（可在 Microsoft Store 安裝「Web 媒體延伸模組」），無法播放此 .ogg 檔案",
                "OGG/Vorbis decoder is not installed on this system (install \"Web Media Extensions\" from Microsoft Store) - unable to play this .ogg file",
                "このシステムには OGG/Vorbis デコーダーがインストールされていません（Microsoft Store で「Web メディア拡張機能」をインストールしてください）。この .ogg ファイルを再生できません",
                "이 시스템에 OGG/Vorbis 디코더가 설치되어 있지 않아 이 .ogg 파일을 재생할 수 없습니다 (Microsoft Store에서 '웹 미디어 확장'을 설치하세요)",
            ),
        ];

        for &(zh_cn, zh_tw, en, ja, ko) in exact_cases {
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhCn), zh_cn);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::ZhTw), zh_tw);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::En), en);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ja), ja);
            assert_eq!(translate_ui_text_for(zh_cn, ResolvedLang::Ko), ko);
            assert!(
                !contains_cjk(en),
                "English native playback error still contains CJK: {en}"
            );
        }
    }

    #[test]
    fn web_am_zero_render_strings_translate_in_all_five_locales() {
        let exact_keys = [
            "网页版 Apple Music 播放引擎 (后台零渲染引擎)",
            "启动 / 网页登录",
            "显示网页窗口",
            "切回后台无窗",
            "默认使用无窗后台模式运行 MusicKit JS（支持 Widevine 完整曲库与电台，登录后自动切换至后台零渲染引擎并同步 Token）",
            "未启动",
            "正在启动…",
            "未登录，仅可试听",
            "请在打开的窗口中登录 Apple ID",
            "已登录 Apple ID",
            "已停止 Apple Music 网页版",
            "网页 Apple Music 引擎已关闭",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "无法打开 Apple Music：timeout",
            "已登录 Apple ID（CN 区）",
            "已登录 Apple ID（US 区）",
            "已登录 Apple ID（JP 区）",
            "连接失败：timeout",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn freeze_guard_idle_timeout_and_diag_banners_translate_in_all_five_locales() {
        let exact_keys = [
            "当前没有正在播放的歌曲",
            "已是最后一首",
            "已是第一首",
            "请先选择歌曲",
            "操作超时，请重试",
            "播放启动超时，已自动恢复界面，请在设置查看日志",
            "上次运行时异常退出，可在设置中查看日志",
            "正在关闭 Spotify 网页引擎...",
            "无法解析一起听房间曲目信息，请稍后重试",
            "无法访问文件，请检查网络连接",
            "音频流解码出错（MF_SOURCE_READERF_ERROR）",
            "Edge CDP 写入超时",
            "无效的数值参数",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "检测到锁重入死锁保护 [native_player::PLAYER]（持有点: control -> 重入点: get_playback_state），已自动拦截避免卡死",
            "等待锁超时 [native_player::PLAYER]（持锁线程 42 @ render_loop，已持有 3500ms，等待 3500ms，请求点: control），已自动报错兜底",
            "锁状态已损坏 [web_am_player::RUNTIME]（请求点: control），已自动拦截避免卡死",
            "锁状态已损坏并自动恢复 [spotify_player::RUNTIME]（请求点: shutdown），已执行兜底清理",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(
                    tr.as_ref(),
                    sample,
                    "missing lock-fault template for '{sample}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(
                !contains_cjk(&en),
                "English lock-fault template contains CJK: {en}"
            );
        }
    }

    #[test]
    fn phase2b_multiplatform_ui_strings_translate_in_all_five_locales() {
        let exact_keys = [
            "B 站音频 · 音乐与电台",
            "标准 128k AAC",
            "高音质 256k AAC",
            "自动优选",
            "阿里云 UPOS",
            "腾讯云 UPOS",
            "华为云 UPOS",
            "海外 Akamai",
            "Hi-Res 无损",
            "Spotify · 主页",
            "Spotify · 设置",
            "登录 Spotify",
            "粘贴令牌 / sp_dc",
            "Spotify 音质",
            "听歌记录上报 (Scrobble)",
            "CDN 节点优选",
            "听歌记录",
            "最近添加与播放",
            "最近播放",
            "听歌排行 · 周榜",
            "听歌排行 · 总榜",
            "最近歌单与专辑",
            "清空记录",
            "暂无听歌记录",
            "暂无听歌排行数据",
            "暂无最近歌单与专辑",
            "收起 ▴",
            "刚刚",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "已应用“Night”",
            "已添加 A.ttf",
            "播放 42 次",
            "看到 03:15",
            "12 分钟前",
            "5 小时前",
            "3 天前",
            "Artist · 播放 7 次",
            "Artist · 看到 01:02",
            "查看全部 ›",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(tr.as_ref(), sample, "missing template for '{sample}' in {lang:?}");
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn audit_ui_docs_five_locale_translations() {
        let exact_keys = [
            "暂无记录",
            "暂无听歌排行",
            "暂无听歌记录",
            "臻品母带 FLAC",
            "本周听歌排行",
            "所有时间排行",
            "每日推荐歌曲",
            "个性化推荐",
            "周榜",
            "雷达",
            "历史",
            "动态",
            "请先登录 Spotify",
            "播放代理服务器",
            "播放代理地址",
            "检查更新使用代理",
            "更新代理地址",
            "按 Enter 保存，Esc 取消。",
            "提示：尚未登录 Spotify 账号，将先在 Spotify 曲库逐首匹配（登录后可自动写入云端歌单）。",
            "已连接 Spotify 账号：将自动逐首匹配 Spotify 曲库并新建云端歌单。",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "5 分钟前 · 3 次",
            "刚刚 · 3 次",
            "已复制到“My Mix”：12/15 首",
            "已匹配 8/10 首，登录 Spotify 后可保存为歌单",
            "已创建歌单，但未能添加歌曲：403",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(
                    tr.as_ref(),
                    sample,
                    "missing template translation for '{sample}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
        assert_eq!(
            translate_ui_text_for("5 分钟前 · 3 次", ResolvedLang::En),
            "5m ago · 3 plays"
        );
        assert_eq!(
            translate_ui_text_for("刚刚 · 3 次", ResolvedLang::En),
            "Just now · 3 plays"
        );
    }

    #[test]
    fn community_feedback_wave_five_locale_translations() {
        let exact_keys = [
            "QQ 扫码登录",
            "微信扫码登录",
            "Cookie 缺少 qm_keyst，请重新登录",
            "未登录时可播放免费歌曲",
            "正在生成二维码…",
            "正在同步账号…",
            "已登录",
            "登录失败，请重试或粘贴 Cookie",
            "Cookie 缺少 qm_keyst，请改用扫码登录",
            "正在验证账号…",
            "本地音乐",
            "扫描中...",
            "添加歌词库目录",
            "配置 NAS",
            "重新扫描",
            "文件夹",
            "筛选本地歌曲、艺人或专辑...",
            "暂无本地音乐",
            "正在扫描本地音乐...",
            "没有匹配的歌曲",
            "没有匹配的专辑",
            "未找到匹配的本地艺人",
            "没有匹配的文件夹",
            "在资源管理器中显示",
            "找不到此歌曲的文件",
            "此文件夹已添加，正在刷新…",
            "正在读取歌词…",
            "已移除歌词文件夹",
            "本地曲库与歌词目录",
            "支持本机硬盘、SMB/UNC、WebDAV、Subsonic 与独立歌词库目录，自动读取内嵌/GBK/TTML 歌词。",
            "繁体歌词自动隐藏翻译",
            "歌词背景渲染管线",
            "新版高精度",
            "经典轻量",
            "背景渲染：标准",
            "背景渲染：轻量",
            "应用背景",
            "默认深黑",
            "纯色背景",
            "图片 / 矢量",
            "背景文件",
            "选择文件",
            "位图",
            "动图",
            "矢量 SVG",
            "动态 SVG",
            "视频",
            "已应用自定义背景文件",
            "已恢复默认背景",
        ];
        for key in exact_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "歌词库 15 份",
            "目录与歌词库 (3) ▾",
            "目录与歌词库 (3) ›",
            "2 个播放列表 · 3 个文件夹",
            "尚未添加音乐源（歌词库已索引 8 份）",
            "已配置 2 个音乐源 · 1 个歌词库目录（12 份歌词）",
            "无法验证账号：timeout",
            "无法加载内容：network",
            "服务器返回错误（502）",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(
                    tr.as_ref(),
                    sample,
                    "missing template translation for '{sample}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
        assert_eq!(translate_ui_text_for("42 首歌曲", ResolvedLang::En), "42 songs");
        assert_eq!(translate_ui_text_for("42 首歌曲", ResolvedLang::Ja), "42 曲");
        assert_eq!(translate_ui_text_for("42 首歌曲", ResolvedLang::Ko), "42곡");
    }

    #[test]
    fn wave2_v030_ui_strings_five_locale_translations() {
        let strict_five_locale_keys = [
            "歌词字体大小",
            "歌词字体粗细",
            "歌词斜体显示",
            "自定义歌词字体",
            "中文歌词字体",
            "西文歌词字体",
            "按语种设置字体",
            "更多语种",
            "搜索语种",
            "全部语种",
            "常用语种",
            "没有匹配的语种",
            "已恢复默认字体",
            "自定义字体",
            "导入字体…",
            "恢复默认",
            "全局媒体快捷键",
            "独立于 Windows 媒体键，后台或托盘时直接控制播放",
            "播放 / 暂停",
            "未设置",
            "已被占用",
            "兼容模式已生效",
            "已恢复默认快捷键",
            "请搭配 Ctrl / Alt / Shift 等修饰键，或使用 F1-F12 / 媒体键",
            "细体",
            "常规",
            "粗体",
            "管理目录 ▾",
            "管理目录 ›",
            "+ 添加文件夹",
            "音乐来源",
            "尚未添加音乐目录",
            "歌词库目录",
            "尚未添加歌词库目录",
            "歌单",
            "筛选本地专辑...",
            "筛选本地艺人...",
            "筛选本地文件夹...",
            "筛选本地歌单...",
            "清除筛选",
            "未找到匹配的本地歌单",
            "暂无本地歌单",
            "添加音乐",
            "支持 FLAC、ALAC、WAV、MP3、AAC 和 Opus，也可将文件拖到此处",
            "导出 JSON",
            "导出播放列表…",
            "打开播放列表",
            "正在导出…",
            "没有可导出的歌曲",
            "只能添加同一平台的歌曲",
            "无法添加到此歌单",
            "Hi-Res 无损专区",
            "Hi-Res 演唱会与现场",
            "Hi-Res 器乐与古典",
            "Hi-Res 原创与翻唱",
            "Hi-Res 动漫与原声 OST",
            "Hi-Res 分类精选",
            "更多 Hi-Res 分类",
            "视频分 P 与合集",
            "B 站无损音质精选 · 优先拉取 FLAC 30251 纯音频流",
            "B 站无损音质精选 · 登录大会员可解锁 FLAC 30251",
            "无损母带 · 音乐现场 · 器乐古典 · 原创翻唱 · ACG 原声",
            "稍后再看 · 云端历史 · Hi-Res 专区 · 音乐榜单",
            "无损音乐 · FLAC 30251",
            "B 站无损音质 · 精选 Hi-Res 音乐与现场",
            "音乐现场 · 无损录音室与高能 Live",
            "交响乐 · 钢琴独奏与发烧级器乐纯享",
            "高规格原创词曲 · 人声无损翻唱精选",
            "ACG 燃曲 · 影视游戏无损原声合集",
            "B 站 Hi-Res 精选 · 无损纯音频",
            "精选 B 站音乐区 Hi-Res / FLAC 无损音频内容；音质设为「无损 FLAC · 杜比」时大会员将优先解析 30251 无损流，非大会员自动回落至高码率纯音频。",
            "精选 B 站音乐区 Hi-Res / FLAC 无损音频内容；免登录即可收听纯音频流，登录 B 站大会员可进一步解锁 30251 无损 FLAC。",
            "Hi-Res 现场",
            "Hi-Res 器乐",
            "Hi-Res 原创",
            "无损优先",
            "免登录可播",
            "音乐精选",
            "无效的 B 站 Hi-Res 专区分类 ID",
            "暂时无法加载 B 站 Hi-Res 无损专区，请检查网络后重试",
        ];
        for key in strict_five_locale_keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        // Shared ZhCn/ZhTw glyph keys (e.g. 中等/半粗/特粗/杜比) verified across En/Ja/Ko
        for key in ["中等", "半粗", "特粗", "杜比"] {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhTw), key);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr.as_ref(), key, "missing translation for '{key}' in {lang:?}");
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }

        let templates = [
            "管理目录 (3) ▾",
            "管理目录 (3) ›",
            "匹配 12 项",
            "128 首歌曲 · 14 张专辑 · 9 位艺人 · 歌词库 42 份",
            "128 首歌曲 · 14 张专辑 · 歌词库 42 份 · 扫描中...",
            "128 首歌曲 · 14 张专辑 · 歌词库 42 份",
            "已导出 25 首歌曲：MyPlaylist.json",
            "导出失败：permission denied",
            "无法刷新歌单：timeout",
            "已导入字体“Noto Serif SC”",
            "无法导入字体：invalid magic",
            "《Song》已就绪，在“已下载”中同步后可用",
            "《Song》已就绪，在“已下载”中同步后可用，2 首已存在",
        ];
        for sample in templates {
            assert_eq!(translate_ui_text_for(sample, ResolvedLang::ZhCn), sample);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(sample, lang);
                assert_ne!(
                    tr.as_ref(),
                    sample,
                    "missing template translation for '{sample}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(sample, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English template contains CJK: {en}");
        }
    }

    #[test]
    fn settings_plan_e_strings_translate_in_all_five_locales() {
        let keys = [
            "音乐源",
            "音频",
            "外观",
            "性能",
            "歌词",
            "可视化",
            "关于",
            "自定义设备",
            "标准材质",
            "液态玻璃",
            "自动强调",
            "逐字同步",
            "动态封面",
            "静态封面",
            "系统默认",
            "诊断与修复",
            "高级显示与动效",
            "排版与字体",
            "动效与刷新率",
            "正常",
            "发现异常",
            "有播放异常",
            "检测中",
            "低透明",
        ];
        for key in keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                if key == "外观" && lang == ResolvedLang::Ja {
                    assert_eq!(tr.as_ref(), "外観");
                } else if key == "歌词" && lang == ResolvedLang::Ja {
                    assert_eq!(tr.as_ref(), "歌詞");
                } else if key == "正常" && lang == ResolvedLang::Ja {
                    assert_eq!(tr.as_ref(), "正常");
                } else {
                    assert_ne!(
                        tr.as_ref(),
                        key,
                        "missing translation for '{key}' in {lang:?}"
                    );
                }
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }
    }

    #[test]
    fn desktop_lyrics_strings_translate_in_all_five_locales() {
        let keys = [
            "桌面悬浮歌词",
            "解锁桌面歌词",
            "锁定桌面歌词",
            "关闭桌面歌词",
            "桌面歌词字号",
            "重置桌面歌词位置",
            "默认位置",
            "已锁定（鼠标穿透）",
            "独立悬浮歌词窗",
            "解锁",
            "词",
            "AM Light 桌面歌词",
            "桌面歌词已锁定，可在托盘菜单或设置中解锁",
            "已锁定，可在托盘菜单或设置中解锁",
            "置于任务栏上方",
            "逐字上浮",
            "逐字光学发光",
            "发光强度",
            "多声部与和声显示",
            "显示模式",
            "显示歌词翻译",
            "对齐方式",
            "左对齐",
            "居中",
            "右对齐",
            "字体粗细",
            "常规",
            "半粗",
            "粗体",
            "不透明度",
            "文字描边与阴影",
            "已唱歌词颜色",
            "未唱歌词颜色",
        ];
        for key in keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [ResolvedLang::ZhTw, ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert!(!tr.is_empty(), "empty translation for '{key}' in {lang:?}");
                if lang != ResolvedLang::ZhTw && !(key == "不透明度" && lang == ResolvedLang::Ja) {
                    assert_ne!(
                        tr.as_ref(),
                        key,
                        "missing translation for '{key}' in {lang:?}"
                    );
                }
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }
    }

    #[test]
    fn settings_ux_redesign_strings_translate_in_all_five_locales() {
        let keys = [
            "音源与账号登录",
            "外观与材质",
            "音频与播放",
            "歌词与桌面歌词",
            "性能与缓存",
            "关于与更新",
            "播放后端切换",
            "设置分类",
            "已连接",
            "待配置",
            "已授权",
            "待登录",
            "已登录",
            "游客模式",
            "已配置",
            "待添加",
            "当前步骤",
            "查看帮助",
            "登录网易云音乐",
            "登录 QQ 音乐",
            "登录 B 站",
        ];
        for key in keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert!(!tr.is_empty(), "empty translation for '{key}' in {lang:?}");
                if lang != ResolvedLang::ZhTw {
                    assert_ne!(
                        tr.as_ref(),
                        key,
                        "missing translation for '{key}' in {lang:?}"
                    );
                }
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }
    }

    #[test]
    fn bilibili_page_strings_translate_in_all_five_locales() {
        for key in [
            "加载更多",
            "正在加载…",
            "视频选集",
            "8K 超清",
            "4K 超清",
            "1080P 高清",
            "投币",
            "投出 1 枚硬币？",
            "硬币投出后无法撤回。",
            "已为该视频投过币",
            "从所有收藏夹移除？",
            "弹幕最多 100 字，超出部分已截去",
            "当前视频在 3 个收藏夹中，将全部移除：",
            "已从 3 个收藏夹移除",
            "获取投币状态失败，未投币：HTTP 503",
            "全部移除",
        ] {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
            for lang in [ResolvedLang::Ja, ResolvedLang::Ko] {
                assert_ne!(translate_ui_text_for(key, lang), key, "{lang:?}");
            }
            if key != "全部移除" {
                assert_ne!(translate_ui_text_for(key, ResolvedLang::ZhTw), key);
            }
        }
        // Folder names stay as the user wrote them.
        for key in ["已从收藏夹「歌曲」移除", "已加入收藏夹「歌曲」"] {
            for lang in [ResolvedLang::ZhTw, ResolvedLang::En, ResolvedLang::Ja, ResolvedLang::Ko] {
                let tr = translate_ui_text_for(key, lang);
                assert_ne!(tr, key);
                assert!(tr.contains("歌曲"), "{tr}");
            }
        }
    }

    #[test]
    fn manual_playlist_refresh_strings_translate_in_all_five_locales() {
        let keys = [
            "刷新歌单",
            "清除歌单缓存",
            "正在刷新歌单，请稍候…",
            "刷新过于频繁，请稍候再试（已规避风控）",
            "正在刷新歌单…",
            "请先登录当前音源",
            "正在刷新当前歌单曲目…",
            "已刷新歌单（共 12 个）",
            "无法刷新歌单：HTTP 503",
        ];
        for key in keys {
            assert_eq!(translate_ui_text_for(key, ResolvedLang::ZhCn), key);
            for lang in [
                ResolvedLang::ZhTw,
                ResolvedLang::En,
                ResolvedLang::Ja,
                ResolvedLang::Ko,
            ] {
                let tr = translate_ui_text_for(key, lang);
                assert!(!tr.is_empty(), "empty translation for '{key}' in {lang:?}");
                assert_ne!(
                    tr.as_ref(),
                    key,
                    "missing translation for '{key}' in {lang:?}"
                );
            }
            let en = translate_ui_text_for(key, ResolvedLang::En);
            assert!(!contains_cjk(&en), "English translation contains CJK: {en}");
        }
    }
}
