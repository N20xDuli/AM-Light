<div align="center">

<img src="icons/128x128.png" alt="AM Light Logo" width="88" height="88" />

# AM Light

基于 Rust、Direct2D 与 DirectComposition 的 Windows 多后端桌面音乐播放器。

<p>
  <a href="https://github.com/N20xDuli/AM-Light/releases">
    <img src="https://img.shields.io/github/v/release/N20xDuli/AM-Light?style=flat-square&color=FA233B&label=Release" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Engine-Rust%20%2B%20Direct2D%20%2F%20DComp-18181B?style=flat-square" alt="Rust Direct2D" />
  <img src="https://img.shields.io/badge/i18n-%E7%AE%80%E4%BD%93%20%7C%20%E7%B9%81%E9%AB%94%20%7C%20EN%20%7C%20%E6%97%A5%E6%9C%AC%E8%AA%9E%20%7C%20%ED%95%9C%EA%B5%AD%EC%96%B4-6366F1?style=flat-square" alt="5 UI Languages" />
  <img src="https://img.shields.io/badge/QQ%20%E4%BA%A4%E6%B5%81%E7%BE%A4-1124966703-12B7F5?style=flat-square" alt="QQ 交流群 1124966703" />
  <a href="https://afdian.com/a/amlight">
    <img src="https://img.shields.io/badge/%E7%88%B1%E5%8F%91%E7%94%B5-amlight-946CE6?style=flat-square" alt="爱发电支持" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-22C55E?style=flat-square" alt="MIT License" />
  </a>
</p>

<p>
  <strong>简体中文</strong> · <a href="README_EN.md">English</a>
</p>

<img src="docs/screenshots/home.png" alt="AM Light 主页预览" width="94%" />

</div>

> [!WARNING]
> **稳定性与免责声明**
> - 本项目处于实验阶段，可能存在界面、兼容性或播放同步缺陷。
> - 本项目由个人维护，可能随时停止更新或下架，不承诺长期维护。
> - 本软件仅供学习与技术研究使用。作者与贡献者不对使用本项目造成的系统异常、账号风险或数据损失承担责任。

## 界面预览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/lyrics.png" alt="逐字歌词与流光背景" width="100%" />
      <br />
      <sub><b>逐字歌词与流光背景</b>。封面取色极光、GPU 柔焦与沉浸模式。</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/visualizer.png" alt="WASAPI 音频鉴真与可视化" width="100%" />
      <br />
      <sub><b>WASAPI 实时音频可视化</b>。0 到 48 kHz 声谱瀑布、FFT 频谱与声场散点。</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/home.png" alt="Direct2D 主页" width="100%" />
      <br />
      <sub><b>原生 Direct2D 主页</b>。视口自适应动态封面、迷你播控与弹簧侧栏。</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/settings-en.png" alt="多后端与多语言设置" width="100%" />
      <br />
      <sub><b>多后端与多语言设置</b>。11 个播放后端、5 种界面语言与更新通道选择。</sub>
    </td>
  </tr>
  <tr>
    <td align="center" colspan="2">
      <img src="docs/screenshots/netease.png" alt="网易云音乐新版主页" width="76%" />
      <br />
      <sub><b>网易云音乐新版界面</b>。推荐特征卡、榜单精选、歌单分组与私信浮窗。</sub>
    </td>
  </tr>
</table>

## 开发版（dev）更新要点

以下为 `v0.5.0` 之后的开发版（当前目标 `v0.5.1-dev`）累计改动，预发布安装包见 [dev 预发布页](https://github.com/N20xDuli/AM-Light/releases/tag/dev)。

### 新增内容
- 新增歌单与合集「插播到下一首（实验性）」功能。
- 新增在线歌单「从播放列表中移除」操作（支持网易云、QQ 音乐自建歌单、B 站收藏夹/稍后再看与 Spotify 喜欢）。
- 新增「从资料库移除」操作（支持 Apple Music、网易云、QQ 音乐收藏歌单与 Spotify，移除合集前弹确认提示）。
- 新增酷狗概念版 App 扫码登录入口。
- 新增登录二维码点击查看大图弹窗，支持实时状态同步与按 `Esc` 关闭。
- 下载音频支持自动内嵌标题、艺人、专辑、高清封面与同步歌词（支持 FLAC、MP3、M4A、OGG、Opus、WAV），并可选同步导出同名 .lrc 歌词文件。
- 本地音乐右键菜单新增「写入音频标签」，支持为已有本地音频补全并写入封面与歌词。
- 调整歌词背景「封面流光」为四阶段动态渲染管线，保留「轻量背景」与「像素矩阵」AudioLink 背景，并开放实时参数调节与基础文字发光选项。
- 新增圆角磨砂系统托盘右键菜单，支持查看封面与曲目信息、红心收藏、播控及桌面歌词/锁定/迷你窗口快捷开关。
- 扩展全局快捷键至 13 项并支持单条独立启停，新增可视化键盘编辑器、修饰键层切换与点击一键绑定。
- 设置「关于」页新增与常规设置同步的更新通道切换（稳定版 / 抢鲜体验）。
- 新增歌词页「丝绸流光」「隐现像素」AudioLink 背景样式，并支持背景切换平滑渐变过渡。
- 新增歌词背景「音频律动 (AudioLink)」开关（设置与歌词显示菜单均提供）。
- 新增纯 Rust 流式 WAV / RF64 解码器，支持 600 MB 以上及 4 GB 以上大体积音频播放。
- 新增高级设置「性能监视窗口」（默认关闭，独立置顶可拖动窗口），仅统计 AM-Light 本进程帧耗时峰值、CPU/GPU、内存/显存与磁盘/网络图表。
- 新增歌词页弹簧上浮、重音波动、回声与已唱高光动效选项（默认可按需开启调整）。
- 合入纯 Rust Apple Music 网页后端、杜比全景声双耳渲染 / 7.1.4 扬声器 / 直通输出及可视化声场交互。
- 新增 Apple Music 原生与网页后端曲目下载按钮（列表快捷按钮与菜单入口），支持通过网页版登录态或自定义音源下载。
- 新增网易云音乐软件内红心喜欢/取消喜欢按钮（底部播放栏、歌词页及曲目菜单）与喜欢列表同步。
- 新增歌词页与显示菜单「关闭歌词模糊」选项，可移除未唱歌词景深模糊并降低显卡占用。
- 新增杜比全景声声场通道预设（均衡、人声突出、环绕沉浸、天空声道、影院氛围）与「重置方向」「重置音量」快捷按钮。
- 新增「启用旧版歌词动效」开关（默认关闭），更新后默认启用新版歌词动效。
- 新增杜比全景声「耳机空间直通」模式，支持系统空间音频与双耳渲染自动回退。
- 新增「使用星标替代红心收藏」外观开关（默认关闭），同步 Apple Music 歌曲收藏状态。
- 新增多源无损下载解析、1 MiB 分片断点续传与 4 并发下载队列。
- 新增侧边栏「本地音乐」下载动态箭头图标与右侧整体下载进度圆环。
- 新增「设置 > 关于」更新日志历史浏览（按版本倒序展示 v0.4.1 之后记录）。
- 新增本地音频元数据编辑器（支持标题、艺人、专辑、专辑艺人、年份、音轨号与封面，可选保存后重匹配封面与歌词）。
- 新增「Apple 播客」官方公开音源（热门榜单、节目与单集搜索、RSS 剧集解析、本机订阅及单集播放与下载）。
- 新增任务栏缩略图与 Alt+Tab 专辑封面预览，并在「外观 > 材质与窗口」提供开关（贡献者：@EmoXW）。
- 新增按平台独立配置的「下载音质」设置，选项与各平台当前音质档位一致。
- 新增自定义音源分平台音质目录读取与「刷新目录」按钮，支持识别母带、全景声、沉浸环绕等扩展音质。
- 支持自定义音源统一音质与按平台独立覆盖，并提供「自定义请求」输入框以原样透传任意音质代码。
- 新增液态玻璃透明度、模糊强度与散光开关，设置页提供可滚动 Apple Park 多图实时预览。
- 新增液态玻璃菜单形变弹簧动画与前景透镜折射效果，统一浮窗打开与收起动效。
- 等多项改进。

### Bug 修复
- 修复本地曲库搜索结果标题误显示热门结果的问题（贡献者：@ShiomiMio）。
- 修复本地音乐扫描、排序、离线盘保留与标签原子写入问题（贡献者：@ShiomiMio）。
- 修复 B 站播放链路、编码回退、弹幕释放、SponsorBlock 与弱网恢复问题（贡献者：@ShiomiMio）。
- 修复自定义音源插件热更新、脚本定时器、音质解析与并发保存问题（贡献者：@ShiomiMio）。
- 修复可视化引擎着色器缓存、帧率节奏与设备跟随采集问题（贡献者：@ShiomiMio）。
- 修复歌词多编码解析、多语言对齐、匹配精度、偏移持久化与 D3D11 背景连续性问题（贡献者：@ShiomiMio）。
- 修复播放队列插播洗牌、睡眠定时、Opus 无间隙、过期链接续播与重采样问题（贡献者：@ShiomiMio）。
- 修复多平台账号登录轮询、网易云私信与一起听同步、QQ/酷狗分页及令牌脱敏问题（贡献者：@ShiomiMio）。
- 修复网易云首页听歌排行、推荐新音乐及桌面首页卡片点击无法播放问题。
- 修复打开设置过渡动画期间字体清晰度跳变问题。
- 修复歌词页浅色封面下背景过曝闪烁问题。
- 修复 Apple Music 主页动态封面悬停偶发闪烁问题。
- 修复 B 站扫码登录二维码过小难以识别、凭证解析与轮询报错静默问题。
- 修复酷狗概念版 VIP 曲目仍限 1 分钟试听的问题，并区分「概念版 VIP」与「超级 VIP」标识。
- 修复歌词页切歌或封面加载期间偶发封面变黑及背景闪烁问题。
- 修复歌词页切换至着色器背景后无法切回「封面流光」的问题。
- 修复歌词页悬浮菜单点击切换背景或显示选项后意外关闭的问题。
- 修复歌词页着色器背景未接入实时音频频谱的问题。
- 修复 144 Hz 显示器下垂直同步未阻塞导致帧率超出刷新率的问题。
- 修复「本地与 NAS」后端将本地及 WebDAV 目录卡并入侧栏、资料库与搜索结果播放列表的问题。
- 修复网易云音乐音频流（如 m801 等 CDN 节点）偶发连接失败的问题，补充 TLS 1.2 兼容重试、HTTP 回退与链接重解析。
- 修复内嵌设置窗口打开时顶部错误提示与主窗口提示重叠显示的问题。
- 修复歌词页关闭「显示发音」后桌面悬浮歌词仍显示发音的问题。
- 修复 QQ 音乐音译误入翻译字段及桌面歌词残留中文音译的问题。
- 修复多声部桌面歌词重叠时抽搐跳动的问题，支持同时高亮 2–3 句。
- 修复艺人加载占位封面为方形及点击跳转延迟偏长的问题。
- 修复歌词动效时序偏移、发光闪烁与残影对齐问题。
- 修复酷狗音乐专辑与艺人获取及点击跳转失效的问题，并补充热门歌手与专辑兜底列表。
- 修复杜比全景声与直通输出在部分设备上的强制检测拦截与兼容性问题。
- 修复非 Apple Music 原生后端在 WASAPI 独占输出下的兼容与重采样问题。
- 修复 WASAPI 独占模式在部分设备上无声与曲目结尾杂音问题（贡献者：@ShiomiMio）。
- 修复杜比空间音频堆损坏崩溃与 USB DAC 独占爆音问题，优化 OpenJOC 实时解码性能。
- 支持杜比双耳渲染在 WASAPI 独占模式下播放与曲中热切换，统一底栏与设置页直通状态提示。
- 修复歌词页扫光受播放进度抖动影响的问题，改善标题与艺人双行同步跑马灯及进度条拖拽反馈。

### 其他改动
- 调整歌词背景取色与过渡节奏以贴近 Apple Music macOS 风格（贡献者：@ShiomiMio）。
- 调整上一首切歌回溯阈值为 3 秒（贡献者：@ShiomiMio）。
- 调整 Apple Music 播放控制栏与「更多」浮窗交互：移除播放栏收藏按钮，将收藏折叠至「添加到」子菜单，统一「前往」子菜单并将「定时关闭」时间选项折叠至二级菜单。
- 调整设置页内联登录二维码尺寸并优化暗色模块渲染。
- 适当提亮标准（高精度）歌词背景亮度，介于原高精度与轻量模式之间并保留亮色封面防过曝保护。
- 调整歌词页三点菜单：合并「添加到资料库」至「添加到…」、将「歌词偏移」移入「歌词」子菜单并支持展开查看与切换具体歌词来源。
- 调整歌词页显示菜单为轮换背景样式，并提供「轻量背景」快捷开关。
- 将歌词页播放菜单项调整为「前往」二级浮窗：首项为专辑，下方为艺人（超过 10 位自动折叠并可滚动），底部为「前往播放列表」，并保留「添加到…」。
- 移除歌词页「夏日波纹」背景与示例动态舞台条目。
- 调整「Blossom 动效」文案为「新版歌词」，并将歌词动效与发光渲染恢复至首次合入 LyricsBlossom 时的状态。
- 优化 Apple Music 网页版杜比 3D 视角为听者后上方视角，完善头部与耳机方向显示。
- 固定歌词页三点菜单浮窗宽度，避免长专辑名拉伸菜单。
- 将侧栏「已下载」合并至「本地音乐」的「已下载」分页，集中展示下载队列与文件列表。
- 将网易云与 Apple Music 曲目行快捷按钮调整为喜欢 / 收藏，下载入口保留在更多菜单中。
- 调整 dev 预发布构建自动提取 README 开发版更新要点，更新后弹窗仅展示当前版本。

## v0.5.0 更新要点

自 v0.4.1 起共包含 181 条非合并提交，涵盖以下主要变更；完整记录见 [GitHub Releases](https://github.com/N20xDuli/AM-Light/releases)。

### 新增内容
- 新增网易云新版推荐、精选与播客页布局，含特征卡、播放量角标与分类标签。
- 新增网易云侧栏「创建的歌单 / 收藏的歌单」分组及新建歌单入口。
- 新增网易云私信、评论、`@我` 与通知浮窗，支持回复及快捷加入一起听。
- 新增 B 站视频模式、Range 流播放、多编码硬解/软解、弹幕及网页版快捷键（贡献者：@ShiomiMio）。
- 新增 B 站竖屏/1:1/4:3 比例适配、下滑缩放画中画、广告跳过（SponsorBlock）与弹幕屏蔽词同步。
- 新增无损 WASAPI 独占输出，并在非 AM 平台播放栏三点菜单提供开关（贡献者：@ShiomiMio）。
- 新增毛玻璃表面材质、Windows 高对比度主题与侧栏/浮窗连续圆角适配（贡献者：@ShiomiMio）。
- 新增设置结构重做、内嵌弹窗与独立窗口切换、外观动画速度滑块与默认主题包（贡献者：@ShiomiMio）。
- 新增本地音乐表格视图、批量操作、CUE 分轨、本地歌单与 A–Z 索引条（贡献者：@ShiomiMio）。
- 新增播放队列封面与拖拽排序、跨重启队列恢复及播放栏输出设备菜单（贡献者：@ShiomiMio）。
- 新增日语歌词假名注音显示（贡献者：@ShiomiMio）。
- 新增网易云与 QQ 音乐更高音质档位（如超清母带）。
- 新增更新通道切换（稳定版 / 抢鲜体验）及 dev 构建时间戳标注。
- 新增「关于」页面实时支持者与贡献者列表及更新内容入口。
- 新增 Apple Music 土耳其区（TR）识别与手动切换支持。
- 新增底部播放栏时间显示开关（默认关闭）与可折叠音量浮窗。
- 新增歌词抗锯齿性能档位开关、自定义背景与侧栏个人信息显示开关。
- 新增键盘焦点导航、快捷键、横向滚轮、触控拖动与窗口分屏适配（贡献者：@ShiomiMio）。
- 新增图标按钮工具提示、系统风格右键菜单与任务栏缩略图控制按钮（贡献者：@ShiomiMio）。
- 新增搜索着陆页、混合最佳结果与统一居中空状态（贡献者：@ShiomiMio）。
- 新增新版安装程序窗口，支持进度条、深浅色与五种界面语言（贡献者：@ShiomiMio）。
- 新增自定义 JS 音源后端支持（兼容洛雪音源与 MusicFree 插件）。
- 等多项改进。

### Bug 修复
- 修复网易云「一起听」同步循环、进度回跳及异常断连问题。
- 修复歌词页退出与窗口缩放后字体清晰度回退及图片表情消失问题（贡献者：@ShiomiMio）。
- 修复歌词翻译错位、关闭发音残留、结尾制作人超两行被分割问题（贡献者：@ShiomiMio）。
- 修复 B 站先有声后出画、音画不同步、低不透明度弹幕灰影及滚动掉帧问题。
- 修复 B 站长 GOP 跳转、竖屏清晰度、静音标、弹幕密度及浅色关注按钮可读性（贡献者：@ShiomiMio）。
- 修复多显示器高 DPI 下设置模糊错位及鼠标穿透播放栏误触悬停问题（贡献者：@ShiomiMio）。
- 修复网易云无会员播放与下载误报无版权问题，并补全听歌上报与云盘信息（贡献者：@ShiomiMio）。
- 修复 QQ 音乐并发分页与失败重试、酷狗完整歌单加载与错误提示（贡献者：@ShiomiMio）。
- 修复 Spotify 授权冷却与反复初始化问题（贡献者：@JayJiang511）。
- 修复 Spotify 令牌并发续期、完整歌单与切歌跳过异常（贡献者：@ShiomiMio）。
- 修复 Apple Music 重复歌单曲目、本地化命名、限流刷新及网页版防连跳恢复（贡献者：@ShiomiMio）。
- 修复自定义音源从指定歌曲起播、跨平台复制阻断操作及侧栏双击打开设置问题（贡献者：@ShiomiMio）。
- 修复本地音乐扫描、多碟排序、FLAC 解码、同名专辑区分及索引保存异常（贡献者：@ShiomiMio）。
- 修复音频多声道下混、暂停释放独占设备、淡入淡出与无间隙切歌问题（贡献者：@ShiomiMio）。
- 修复断网与输出设备短暂丢失恢复、暂停仍计入时长及退出时 COM 崩溃（贡献者：@ShiomiMio）。
- 修复设置原子保存、更新断点续传、日志脱敏与系统代理热切换问题（贡献者：@ShiomiMio）。
- 修复安装程序小屏排版、免管理员覆盖升级与卸载清理问题（贡献者：@ShiomiMio）。
- 等多项改进。

### 其他改动
- 同步上游 AMExclusive 至 1.93（Nocturne）并重新构建钩子库。
- 调整「一起听」、更新日志与跨平台复制弹窗为纯色简洁样式（移除液态玻璃）。
- 调整液态玻璃色散默认值为 0，统一浮窗展开节奏与全局弹簧运动表（贡献者：@ShiomiMio）。
- 调整浅色模式按钮去除阴影，统一 1px 边框、图标粗细与五语翻译（贡献者：@ShiomiMio）。
- 调整中文粗体字重与日文/繁中字形基线，统一顶栏跟随内容与抽屉侧栏体验（贡献者：@ShiomiMio）。
- 调整歌词页封面飞入过渡、全窗取色淡入与桌面歌词逐字上浮/锁定解锁（贡献者：@ShiomiMio）。
- 调整 Apple Music 新发现页布局并支持 2026 年度精选与节日分类。
- 优化静止态局部重绘、后台/锁屏停绘、VSync 节流、预下载预解码及重采样性能（贡献者：@ShiomiMio）。
- 移除桌面歌词菜单中与独立入口重复的冗余状态文字。
- 等多项改进。

## 贡献者

感谢以下贡献者在 v0.4.1–v0.5.0 期间的提交与改进：
- [@ShiomiMio](https://github.com/ShiomiMio)（PR #12、#15、#17–#25）
- [@JayJiang511](https://github.com/JayJiang511)（PR #14）

## 播放后端

在 **设置** 的 **音源与账号** 中切换以下 10 个播放后端。主页、搜索与曲库视图随当前后端自动切换，并支持跨平台歌单匹配与复制。

| 播放后端 | 播放链路 | 主要能力 |
| :--- | :--- | :--- |
| **Apple Music 原生** | Microsoft Store 版 `AMPLibraryAgent` | Hi-Res 无损与 ALAC、内置 WASAPI 独占输出（绕过 SRC）、DRM 一键修复、个人资料库同步 |
| **Apple Music 网页版（不推荐）** | Edge 静默后台引擎 + MusicKit JS | 音质上限 AAC 256 kbps 且依赖本机 Edge 进程，优先使用 Apple Music 原生后端 |
| **网易云音乐** | MediaFoundation + WASAPI | 扫码与 Cookie 登录、新版推荐/精选/播客、歌单分组、私信、一起听、YRC 逐字歌词、评论 |
| **QQ 音乐** | MediaFoundation + WASAPI | QQ 与微信扫码登录、Cookie 登录、每日 30 首、排行榜、最近播放、高音质档位、歌曲评论 |
| **酷狗音乐** | MediaFoundation + WASAPI | 扫码与 Cookie 登录、每日推荐、VIP 流回退、KRC 逐字歌词、歌曲评论 |
| **本地与 NAS** | MediaFoundation + WASAPI | 本机目录、SMB、WebDAV、Subsonic 与 Navidrome，内置 OGG Vorbis、Opus 与 FLAC 解码 |
| **B 站音频** | MediaFoundation + WASAPI | DASH 音频与视频播放、弹幕与屏蔽词、广告跳过、收藏夹、订阅合集、观看历史与定时关闭 |
| **Spotify** | Rust Pathfinder/spclient + Widevine | 主页推荐、最近播放、歌单与专辑详情、实时歌词与播控 |
| **自定义音源** | QuickJS 沙箱 + WASAPI | 导入兼容 JS 音源脚本，支持原生播放与歌曲下载 |
| **外置 SMTC** | Windows SMTC | 接管外部播放器状态，复用歌词与可视化界面 |

> [!NOTE]
> 「多源上传至 Apple Music 资料库 / 虚拟歌单」与插件系统处于实验阶段，可能存在限流或状态不同步。

## 核心能力

- **Direct2D 与 DirectComposition 界面**：支持液态玻璃、毛玻璃与 Solid 三种表面材质、深浅色与自定义 4 角色主题配色、0 到 28 px 窗口圆角、自定义图片与视频背景，以及宽窄窗口自适应布局。
- **逐字歌词与桌面歌词**：支持 TTML、YRC、KRC 与 LRC 解析、按语言配置字体、亚像素逐字上浮与强调光效，以及可拖动穿透锁定的桌面悬浮歌词。
- **WASAPI 实时可视化**：内置音质分析（0 到 48 kHz 声谱瀑布与声场散点）、律动圆环、反应堆芯、XP 复古、流光丝绸与 AudioLink 模式，支持按页面配置帧率上限。
- **插件扩展**：提供 DPAPI 凭据存储、安全模式与独立插件中心。详见 [插件开发文档](docs/plugin-dev-guide/index.html)。
- **多语言界面**：内置简体中文、繁體中文、English、日本語与 한국어，支持跟随系统并免重启切换。

## 快速上手

### 1. 准备 Apple Music 原生后端（可选）

如果使用默认的 **Apple Music 原生** 后端，请按以下步骤初始化授权。使用其他后端时可跳过此步骤。

1. 从 Microsoft Store 安装官方 **Apple Music**。
2. 打开官方应用并登录拥有有效订阅的 Apple ID。
3. 在官方应用中播放任意一首歌曲并确认正常出声，以完成 FairPlay 设备授权。
4. 关闭或最小化官方应用，启动 **AM Light**。

如果官方应用出现点歌秒切或卡在 `0:00` 且无声音，打开 **设置** 的 **性能与缓存**，在 **诊断与修复** 中执行一键 DRM 修复，或参考独立工具 [apple-music-windows-drm-fix](https://github.com/N20xDuli/apple-music-windows-drm-fix)。

### 2. 下载与安装

1. 从 [GitHub Releases](https://github.com/N20xDuli/AM-Light/releases) 下载 `AM-Light-Setup-v0.5.0-x64.exe` 并运行。
2. 如需抢先体验开发版，可从 [dev 预发布页](https://github.com/N20xDuli/AM-Light/releases/tag/dev) 下载 `AM-Light-Setup-dev-x64.exe`，或在设置中切换至「抢鲜体验」更新通道。
3. 如需静默安装，运行以下命令：

```powershell
.\AM-Light-Setup-v0.5.0-x64.exe --silent --dir="C:\Path\To\AM-Light"
```

卸载时可通过 Windows **已安装的应用** 或安装目录下的 `Uninstall-AM-Light.exe` 移除程序。

### 3. 同步账号（可选）

打开 **设置** 的 **音源与账号**，按当前后端选择扫码登录或粘贴 Cookie 或 Token。所有账号凭据、Token 与缓存均仅保存在本机用户目录。

## 环境要求

- **操作系统**：Windows 10 或 Windows 11（64 位 x64）
- **图形接口**：支持 Direct3D 11 与 Direct2D 硬件加速（无硬件加速时自动回退 WARP）
- **可选依赖**：使用 Apple Music 原生后端时需安装 Microsoft Store 版 Apple Music

## 从源码构建

需要 Rust 工具链（`x86_64-pc-windows-gnu` 或 MSVC）。使用 GNU 工具链时请安装 MinGW-w64 并确保 `windres` 位于 `PATH` 中。

```powershell
# 运行单元测试（单线程避免共享播放时钟竞争）
cargo test --lib -- --test-threads=1

# 构建主程序（Release）
cargo build --release --bin AM-Light

# 打包 Windows 安装程序
$env:AM_LIGHT_BIN_PATH = "target\release\AM-Light.exe"
cargo build --release --manifest-path installer\Cargo.toml
```

## 交流与反馈

- **QQ 交流群**：`1124966703`
- **问题反馈**：[GitHub Issues](https://github.com/N20xDuli/AM-Light/issues)

## 支持与赞赏

如果觉得不错，可以通过 [爱发电](https://afdian.com/a/amlight) 或下方收款码支持我（请记得备注）。

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/donate/wechat.jpg" alt="微信支付收款码" width="240" />
      <br />
      <sub><b>微信支付</b>（请记得备注）</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/donate/alipay.jpg" alt="支付宝收款码" width="240" />
      <br />
      <sub><b>支付宝</b>（请记得备注）</sub>
    </td>
  </tr>
</table>

## 致谢与许可

- 歌词解析、时间轴校准、逐字动效曲线与双通道模糊流光界面参考了 **LyricsBlossom** 的实现与技术资料。
- Apple Music 原生 WASAPI 独占输出集成自 [AntiOblivionis/AMExclusive](https://github.com/AntiOblivionis/AMExclusive)（依赖 [MinHook](https://github.com/TsudaKageyu/minhook) 与 [rigtorp/SPSCQueue](https://github.com/rigtorp/SPSCQueue)）。
- Apple Music Windows DRM 诊断与修复集成自 [N20xDuli/apple-music-windows-drm-fix](https://github.com/N20xDuli/apple-music-windows-drm-fix)。
- 网易云音乐接口设计参考了 [CirrusMusic](https://github.com/Guang233/CirrusMusic) 与 [NeteaseCloudMusicApiEnhanced/api-enhanced](https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced)。
- B 站音频接口与 CDN 优选参考了 [BBPlayer](https://github.com/bbplayer-app/bbplayer)。
- 内置拉丁与数字字体采用 **Inter**（[SIL Open Font License 1.1](assets/fonts/OFL.txt)）。
- 完整第三方开源许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。本项目基于 [MIT License](LICENSE) 开源。
