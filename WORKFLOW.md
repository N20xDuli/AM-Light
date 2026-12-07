# AM Light 工程开发、审计、验收与发布工作流

本文档沉淀自 AM Light 近期（`v0.2.11` → `v0.2.12` → `v0.2.13`）多轮大型迭代、全栈性能审计、深度代码复审与正式发布的实战流程，作为后续功能研发、性能优化与版本发版的标准执行手册。

---

## 一、协作模式选型总览

不同复杂度的任务对应不同的执行范式，避免「小改动过度编排」或「大重构单线程盲改」：

| 任务类型 | 推荐协作模式 | 典型实战场景 | 核心产出 |
| :--- | :--- | :--- | :--- |
| **定向功能开发 / 精准缺陷修复** | 单主控直接落地 + 定向回归单测 + 截图核验 | 歌词上浮距离三档调节、极简模式正方形窗口、经典首页封面尺寸回归 | 源码变更 + 离线单测 + 离屏 PNG 验收 + Release 打包 |
| **跨维度只读深度审计** | `/run-workflow`（Python 编排多域并行只读审计 + 汇总裁决） | `v0.2.12` 性能全栈审查（CPU/GPU/内存/带宽/磁盘大小文件与活动时间/复杂度/网络） | 统一口径量化报告 + 双冠军瓶颈裁决 + P0/P1/P2 整改清单 |
| **多模块并行大型迭代** | `/swarm`（按模块域分工 + 隔离工作区 + 汇总合流 + 独立 QA） | 歌单无限同步与封面修护、6 路并发歌单迁移、自动静默更新器、自适应性能策略 | 分域并行实现 + 合并后跨模块审查 + 硬门禁验收 |
| **复杂/争议方案前置对齐** | 先输出只读根因审查与定稿方案，确认后再派发执行 | TTML 方案 A 原生强调模型、自适应性能策略规则 A/B 边界、QA 漏检复盘修复 | 书面定稿规范（明确红线、防坑点与验收硬指标） |

---

## 二、端到端六阶段标准工作流

```mermaid
flowchart LR
    A["1. 需求拆解与根因定稿"] --> B["2. 多维审计 / 方案评审"]
    B --> C["3. 分域实现与代码合流"]
    C --> D["4. 二次深度复审（接线与状态机）"]
    D --> E["5. 四道不可绕过硬门禁验收"]
    E --> F["6. 脱敏打包、实机冒烟与发布"]
```

### 阶段 1：需求拆解与实码根因定稿（先查证、再动手）

1. **实码取证先行**：
   - 任何 Bug 或性能问题必须定位到具体源码路径、函数与状态字段（例如 `src/app_ui.rs`、`src/d2d_renderer.rs`、`src/lyrics.rs`、`src/motion_art.rs`）。
   - 先梳理**「已验证生效的既有基线」**（如 DXVA 零拷贝、虚拟化列表、单列瀑布图上传），避免重复投入或误报。
2. **先定不变量与兼容性红线**：
   - **配置向后兼容**：新增 `AppSettings` 字段必须带 `#[serde(default)]`，且新默认值不得破坏既有用户习惯（例如歌词上浮距离默认设为原最大档 `Large`；旧版 `settings_v2.json` 缺字段时无损反序列化）。
   - **视觉与布局红线**：不破坏首页经典卡片尺寸比例（`HomeTopPicks`、`HeroFlowcase`、`SquareShelf`、`RadioStationRow`）；新增设置项时同步核算分组卡片高度防止底部裁剪。
   - **多语言与元数据保护**：UI 新增文案同步补齐 `src/i18n.rs` 五国语言（简中 / 繁中 / EN / 日本語 / 한국어），严禁翻译曲名、艺人名、专辑名与歌词原文。
   - **生产环境零污染**：任何测试代码（`wake_hwnd == 0` 或测试进程）绝不允许写入 `%APPDATA%\AMLight\settings_v2.json` 或 `%APPDATA%\AMLight\logs\crash_latest.log`。

---

### 阶段 2：全栈性能审计工作流（适用于大型性能优化轮次）

参考 `v0.2.12` 性能审计范式，按固定维度矩阵完成「先量化、再整改」：

1. **统一计量基线**：
   - 明确分辨率与 DPI 基线（如 `1440p@150%` 与 `1080p@125%` 对照）、二进制容量单位（`1 MB = 1,048,576 B`）、NVMe / SATA 磁盘模型。
   - 所有报告路径统一使用相对源码路径 `src/...` 与 `%APPDATA%` / `%LOCALAPPDATA%`，杜绝本机绝对用户名路径。
2. **三场景 × 双状态全维度矩阵**：
   - **三场景**：① 主页（高密度动态封面） / ② 非主页（歌单、搜索、资料库、设置） / ③ 歌词与可视化页。
   - **双状态**：① 平均稳态 / ② 极端态（高频滚屏、快速切歌、大歌单弹窗、热冷缓存切换）。
   - **全指标域**：RAM/VRAM 占用、CPU/GPU/PCIe 内存读写带宽、**磁盘小文件（`< 256 KB`）随机 IOPS vs 大文件（`>= 256 KB`）顺序读写**、**磁盘活动时间（Disk Active Time %）**、磁盘空间占用与无界增长风险、CPU 单核/整机与 GPU 3D/Video Decode 占用、热路径算法复杂度（Big-O）、网络带宽与请求率、帧时 P99/唤醒频次/阻塞点。
3. **双冠军裁决与分级整改**：
   - **裁决一（综合最大性能开销）**：决定系统级收益上限的耦合瓶颈（如主页多路动态封面 + 锁争用 + 无取消预取 + 磁盘 stat 风暴）。
   - **裁决二（相对理论最优最差单项）**：纯效率倒挂最严重的单点浪费（如每帧全量扫描不可变列表做 SipHash，用 `u64` 版本号即可降至 `O(1)`）。
   - 按 **P0（止血/零成本高收益）→ P1（核心架构降本）→ P2（长尾加固）** 拆解交给研发团队落地。

---

### 阶段 3：分域实现与多智能体合流规范

1. **按文件边界切分职责**：
   - 独立模块（如 `src/perf_policy.rs`、`src/updater.rs`、`src/qq_api.rs`、`installer/src/main.rs`）与核心渲染/状态模块（`src/lyrics.rs`、`src/lyrics_view.rs`、`src/d2d_renderer.rs`）并行推进。
   - `src/app_ui.rs`、`src/lib.rs`、`src/main.rs` 等高频合流热点文件由单一职责人统一集成接线，避免并发编辑导致语义割裂或合并冲突。
   - 涉及多智能体同时编译/改代码时使用隔离工作区（`workspace: "share"`），只读审计与验收角色复用只读上下文。
2. **明确防坑契约**（历次迭代沉淀的高危陷阱）：
   - **TTML 强调识别**：必须在原始 `LyricSyllable`（`<span` 级）统计同词紧邻无空白多音节硬切分，严禁误用按单字母拆分后的 `LyricCharUnit::sub_spans.len() >= 2`。
   - **节能节拍与掉帧检测解耦**：严禁将包含 VSync / `SetWaitableTimer` 睡眠时间的 `dt_sec * 1000.0` 直接喂给掉帧检测器，避免 `4 / 8 / 24 / 30 Hz` 主动节能节拍被误判掉帧。
   - **活跃渲染期内存整理克制**：重量级 `SetProcessWorkingSetSize` / `IDXGIDevice3::Trim()` 仅允许在最小化、路由切页或长静置（`>= 30s`）时执行，禁止在活跃播放/滚动期间定时触发。
   - **Direct2D 离屏目标铁律**：所有离屏 `dc.SetTarget(...)` 切换前后必须成对调用 `suspend_dirty_clip()` / `resume_dirty_clip()`，杜绝 `D2DERR_PUSH_POP_UNBALANCED (0x88990016)`。
   - **PowerShell 5.1 语法约束**：本机 Windows PowerShell 5.1 不支持 `&&` 链式符与 C# 6 字符串插值 `$"..."`，命令链统一使用 `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`，内联 `Add-Type` C# 使用 `string.Format`。

---

### 阶段 4：合并后深度代码复审（防「纸面全绿」）

在多模块合流或大型改造完成后，**不可直接跳过代码复审仅凭单测绿灯放行**，必须重点审计以下 4 个高频漏检面：

1. **真实主循环接线**：检查新策略/状态机是否真的接入了 `AppUi::step_and_render_ex` 与 `src/lib.rs` 窗口消息循环，而非只通过测试辅助方法驱动。
2. **图形状态机交互**：核查 `begin_draw_dirty` / `PushAxisAlignedClip` / 离屏 `SetTarget` / `EndDraw` 错误恢复与脏区历史重置是否闭环。
3. **开关解耦与语义完整性**：核查每个新增用户开关在「开 / 关 / 组合态」（例如 `lyrics_auto_emphasis` × `lyrics_latin_long_word_float` × `lyrics_latin_by_word`）下是否真正独立无误伤。
4. **单测诚实度检查**：确认测试未绕过主渲染路径、未硬编码本机路径、未污染真实用户目录。

---

### 阶段 5：四道不可绕过的真实验收硬门禁

每次重要功能完成或发版前，必须全部通过以下 4 道硬门禁：

1. **硬门禁 1 — 真实主循环与策略接线长跑验证**
   - 直接驱动真实 `AppUi::step_and_render_ex` 在多种帧率节拍（`8 Hz` / `24 Hz` / `60 Hz` / `144 Hz`）与典型硬件负载下连续跑 `>= 120–200` 帧，断言无误降级、无状态震荡。
2. **硬门禁 2 — Direct2D 零绘制错误断言**
   - 覆盖极光重绘、未唱行模糊、强调发光、控件交互、极简模式与设置页等真实渲染路径，断言 `renderer.total_d2d_end_draw_errors() == 0`。
3. **硬门禁 3 — 全量 Release 回归测试（0 失败、0 警告）**
   - 单线程执行主程序全量 Release 测试（避免共享时钟测试竞争）并执行安装器单元测试：
     ```powershell
     cargo test --release --bin AM-Light -- --test-threads=1
     cargo test --release --manifest-path installer\Cargo.toml
     ```
   - 新增功能必须沉淀永久离线回归测试（覆盖 serde 向后兼容、状态机边界、物理比例与热路径约束）。
4. **硬门禁 4 — 真实离屏 PNG 目视逐图核验 + 零环境污染**
   - 通过 `D2DRenderer::pending_capture_path`（`save_backbuffer_to_png`）导出关键页面真实渲染帧（如歌词页、设置页新控件、极简模式主视图与歌单列表视图），**人工/视觉逐图检查**确认无黑闪、无裁剪缺失、无文字重叠、对比度清晰。
   - 测试日志强制走 `%TEMP%` 沙盒；测试前后校验 `%APPDATA%\AMLight\settings_v2.json` SHA-256 完全一致（`SETTINGS_INTACT=True`）且 `%APPDATA%\AMLight\logs\crash_latest.log` 无测试残留（`CRASH_LOG_EXISTS=False`）。

---

### 阶段 6：脱敏构建、实机冒烟与 GitHub 发布流水线

#### 6.1 版本同步清单（仅在准备对外发版时执行）
- [ ] `Cargo.toml` → `version = "0.2.X"`
- [ ] `installer/Cargo.toml` → `version = "0.2.X"`（`installer/src/main.rs` 自动读取 `env!("CARGO_PKG_VERSION")`）
- [ ] `src/updater.rs` → 更新 `embedded_changelog_summary` 内嵌更新概要
- [ ] `README.md` 与 `README_EN.md` → 更新最新版本特性说明及安装包文件名示例 `AM-Light-Setup-v0.2.X-x64.exe`

#### 6.2 脱敏编译、隐私扫描与产物归档
编译与测试统一注入 `RUSTFLAGS` 路径重映射，防止本机用户名与工作区绝对路径编入二进制：

```powershell
$ErrorActionPreference = 'Stop'
$repo = (Get-Location).Path
$userHome = $env:USERPROFILE
$cargoHome = Join-Path $userHome '.cargo'
$env:RUSTFLAGS = "--remap-path-prefix=$repo=. --remap-path-prefix=$cargoHome=cargo --remap-path-prefix=$userHome=."

# 1. 全量 Release 测试
cargo test --release --bin AM-Light -- --test-threads=1
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --release --manifest-path installer\Cargo.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 2. 构建并部署主程序
cargo build --release --bin AM-Light
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Get-Process -Name 'AM-Light' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Copy-Item -Force 'target\release\AM-Light.exe' 'AM-Light.exe'

# 3. 构建并归档安装器
$env:AM_LIGHT_BIN_PATH = (Resolve-Path 'target\release\AM-Light.exe').Path
cargo build --release --manifest-path installer\Cargo.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
New-Item -ItemType Directory -Force 'dist' | Out-Null
$ver = (Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
$setupOut = "dist\AM-Light-Setup-v$ver-x64.exe"
Copy-Item -Force 'installer\target\release\AM-Light-Setup.exe' $setupOut

# 4. 二进制隐私扫描（个人用户名与 C:\Users\ 路径必须为 0 命中）
foreach ($bin in @('AM-Light.exe', $setupOut)) {
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $bin).Path)
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
    $u16   = [System.Text.Encoding]::Unicode.GetString($bytes)
    $leaks = 0
    foreach ($needle in @($env:USERNAME, 'C:\Users\')) {
        $leaks += ([regex]::Matches($ascii, [regex]::Escape($needle))).Count
        $leaks += ([regex]::Matches($u16,   [regex]::Escape($needle))).Count
    }
    Write-Output "$bin PRIVACY_LEAKS=$leaks"
    if ($leaks -ne 0) { exit 3 }
}

# 5. 计算发布校验和（SHA-256 供 GitHub Release Notes 与自动更新器校验）
Get-FileHash -Algorithm SHA256 'AM-Light.exe', $setupOut
```

#### 6.3 实机启动与优雅退出冒烟测试
- 启动部署后的 `AM-Light.exe --no-auto-update`，等待 3 秒确认进程存活（`ALIVE_AT_3S=True`）。
- 精确按窗口类名 `AMLightNativeWindowClass`（避免误发给 Windows `UAC_InputIndicatorOverlayWnd` 等 IME 顶层辅助窗口）投递 `WM_CLOSE (0x0010)`。
- 校验：
  - 进程优雅退出 `EXIT_CODE=0`；
  - `%APPDATA%\AMLight\logs\amlight.log` 记录 `Window ready` → `WM_DESTROY received, shutting down` → `AM Light clean shutdown complete`；
  - `%APPDATA%\AMLight\logs\crash_latest.log` 不存在。

#### 6.4 Git 提交、打标与 GitHub Release 发布
1. **精确暂存**：显式 `git add` 变更的源码、配置、锁文件与文档，**严禁使用盲目 `git add -A`** 误提交未追踪的本地临时素材（如视频工程、草稿截图等）。
2. **提交与推送**：提交清晰说明变更要点，创建带注释标签 `git tag -a v0.2.X -m "AM Light v0.2.X"`，推送 `git push origin main v0.2.X`。
3. **发布 GitHub Release**：
   - 使用 `gh release create v0.2.X "dist\AM-Light-Setup-v0.2.X-x64.exe" --title "AM Light v0.2.X" --notes-file <notes.md>`。
   - Release Notes 中**必须附带 `AM-Light-Setup-v0.2.X-x64.exe` 的精确小写 SHA-256**，与 `src/updater.rs` 的自动更新完整性校验协议保持 100% 一致。
   - 发布后执行 `gh release view v0.2.X --json tagName,name,url,assets` 核对资产大小与 GitHub 计算的 `digest` 是否一致。

---

## 三、近期迭代流程实战回顾（v0.2.11 → v0.2.13）

| 阶段 / 版本 | 采用流程 | 核心攻关内容 | 沉淀出的关键规范 |
| :--- | :--- | :--- | :--- |
| **`v0.2.11`** | 定向重构 + HiDPI 视觉核验 | iPadOS 26 光学液态玻璃、内置 Inter 字体、纯黑扁平设置页、SWR 缓存 | 离屏真实截屏逐图验收机制 |
| **`v0.2.12`** | `/swarm` 修复 + `/run-workflow` 全栈性能审计 + P0–P2 整改 | Apple Music (>100) / 网易云 (>200) 完整歌单同步、封面精准隔离、SMTC 发布器、7.5× 条带玻璃显存削减、O(1) 版本号指纹与全链路低耗重构 | 7 域×3 场景×双态性能审计模板；「综合最大开销」与「理论最优倒挂」双冠军裁决法 |
| **`v0.2.13` 前半段** | `/swarm` 并行落地 + 独立深度代码复审 + 四道硬门禁返工验收 | 6 路并发可中止歌单迁移、QQ 5,000 首分页、自动静默更新器、Plan A TTML 强调与英文轻量微飘、自适应性能策略、D2D 离屏 `SetTarget` 脏区保护、日志 `%TEMP%` 沙盒隔离 | 绝不轻信旁路测试；强制建立 4 道硬门禁（真实主循环长跑 + D2D 零错 + 矩阵单测 + 真实 PNG 留证与零盘面污染） |
| **`v0.2.13` 收官与发布** | 单主控精准开发 + 3 图离屏目视验收 + 脱敏发布流水线 | 歌词上浮距离三档调节（`0.40× / 0.70× / 1.00×`）、极简模式 `264×264` DIP 正方形窗口与分组列表下钻、77+2 Release 全绿、`WM_CLOSE` 实机冒烟与 GitHub Release `v0.2.13` 正式上线 | 按 `AMLightNativeWindowClass` 精准发送 `WM_CLOSE` 做实机退出验真；Release Notes 同步校验 SHA-256 |
