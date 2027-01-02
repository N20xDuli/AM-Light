<div align="center">

<img src="icons/128x128.png" alt="AM Light Logo" width="88" height="88" />

# AM Light

Native Windows multi-backend desktop music player built with Rust, Direct2D, and DirectComposition.

<p>
  <a href="https://github.com/N20xDuli/AM-Light/releases">
    <img src="https://img.shields.io/github/v/release/N20xDuli/AM-Light?style=flat-square&color=FA233B&label=Release" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Engine-Rust%20%2B%20Direct2D%20%2F%20DComp-18181B?style=flat-square" alt="Rust Direct2D" />
  <img src="https://img.shields.io/badge/i18n-%E7%AE%80%E4%BD%93%20%7C%20%E7%B9%81%E9%AB%94%20%7C%20EN%20%7C%20%E6%97%A5%E6%9C%AC%E8%AA%9E%20%7C%20%ED%95%9C%EA%B5%AD%EC%96%B4-6366F1?style=flat-square" alt="5 UI Languages" />
  <img src="https://img.shields.io/badge/QQ%20Group-1124966703-12B7F5?style=flat-square" alt="QQ Group 1124966703" />
  <a href="https://afdian.com/a/amlight">
    <img src="https://img.shields.io/badge/Afdian-amlight-946CE6?style=flat-square" alt="Support on Afdian" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-22C55E?style=flat-square" alt="MIT License" />
  </a>
</p>

<p>
  <a href="README.md">简体中文</a> · <strong>English</strong>
</p>

<img src="docs/screenshots/home.png" alt="AM Light Home Preview" width="94%" />

</div>

> [!WARNING]
> **Stability and disclaimer notice**
> - This project is experimental and may have UI, compatibility, or playback sync defects.
> - One developer maintains this project. Updates may stop, and the repository may be archived or removed without notice.
> - Use this software for learning and research at your own risk. The author and contributors assume no liability for system issues, account risks, or data loss.

## Visual preview

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/lyrics.png" alt="Word-synced lyrics and aurora background" width="100%" />
      <br />
      <sub><b>Word-synced lyrics.</b> Artwork aurora mesh, GPU blur, and Immersive Mode.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/visualizer.png" alt="WASAPI audio inspector and visualizer" width="100%" />
      <br />
      <sub><b>WASAPI audio visualizer.</b> 0 to 48 kHz spectrogram waterfall, FFT curve, and soundstage.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/home.png" alt="Native Direct2D home window" width="100%" />
      <br />
      <sub><b>Native Direct2D home view.</b> Viewport-gated motion art, floating MiniPlayer, and spring sidebar.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/settings-en.png" alt="Multi-backend and multi-language settings" width="100%" />
      <br />
      <sub><b>Multi-backend settings.</b> 11 playback backends, 5 UI languages, and update channel switch.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" colspan="2">
      <img src="docs/screenshots/netease.png" alt="Redesigned NetEase Cloud Home UI" width="76%" />
      <br />
      <sub><b>Redesigned NetEase Cloud UI.</b> Feature cards, featured charts, split playlists, and inbox popover.</sub>
    </td>
  </tr>
</table>

## What's new in dev

Cumulative development changes after `v0.5.0` (current target `v0.5.1-dev`); pre-release installers are published on the [dev pre-release page](https://github.com/N20xDuli/AM-Light/releases/tag/dev).

### New Features
- Add experimental "Queue Next" action for playlists and albums.
- Add "Remove from Playlist" for online playlists (NetEase, owned QQ Music playlists, Bilibili Favorites/Watch Later, and Spotify Liked).
- Add "Remove from Library" for Apple Music, NetEase, QQ Music saved playlists, and Spotify (with confirmation for containers).
- Add KuGou Concept Edition app QR login option.
- Add click-to-enlarge modal for login QR codes with live status updates and `Esc` dismissal.
- Automatically embed title, artist, album, cover art, and synced lyrics into downloaded audio (FLAC, MP3, M4A, OGG, Opus, WAV), with optional sidecar `.lrc` export.
- Add "Write Audio Tags" to the local music context menu to fetch and embed missing cover art and lyrics for existing local files.
- Update the Artwork Aurora lyrics backdrop to a four-stage dynamic pipeline while keeping Lightweight and Pixel Matrix (AudioLink) backdrops, with live tuning controls and a base text glow option.
- Add a rounded frosted system tray context menu with cover art, track info, favorite toggle, playback controls, and desktop lyrics/lock/mini-window switches.
- Expand global hotkeys to 13 actions with per-shortcut enable/disable toggles, an interactive visual keyboard editor, modifier layer switching, and one-click key assignment.
- Add an Update Channel switcher (Stable / Early Access) under Settings → About synced with General.
- Add Silk Sheen and Latent Pixels AudioLink shader backdrops for Lyrics with smooth crossfade transitions.
- Add Audio Reactivity (AudioLink) toggle in Lyrics settings and the Display menu.
- Add streaming WAV/RF64 decoder supporting 600 MB+ and 4 GB+ audio files.
- Add opt-in standalone Performance Monitor Window (draggable, pinnable) under Advanced Settings tracking AM-Light process frame spikes, CPU/GPU, RAM/VRAM, and Disk/Net charts.
- Add LyricsBlossom spring lift, emphasis wave, echo, and lit-only glow motion options for Lyrics.
- Merge pure-Rust Apple Music Web engine, Dolby Atmos binaural / 7.1.4 speaker / HDMI passthrough output, and interactive 2D/3D Dolby soundstage visualizer.
- Add download buttons for Apple Music Native and Web tracks (track row quick button and menus) powered by Apple Music Web sign-in or an active custom source.
- Add in-app NetEase Cloud Music like/unlike heart buttons (player bar, Lyrics page, and track menus) synced with the account's liked list.
- Add a "Disable Lyrics Blur" option in Lyrics settings and the Display menu to remove inactive-line blur and lower GPU usage.
- Add Dolby Atmos channel gain presets (Balanced, Vocal Focus, Surround, Overhead, Cinema) with one-click Reset View and Reset Mix buttons.
- Add a "Use Legacy Lyrics Motion" toggle (default off); New Lyrics is now enabled by default after updating.
- Add Dolby Atmos "Headphone Spatial" mode with automatic fallback to binaural rendering.
- Add "Use Star Instead of Heart" appearance toggle (default off) and Apple Music favorite sync.
- Add multi-source lossless download resolution, 1 MiB ranged resume, and 4 concurrent downloads.
- Add animated downward arrows and an overall progress ring on the sidebar Local Music row while downloading.
- Add scrollable version history after v0.4.1 in Settings → About → Changelog.
- Add in-app local audio metadata editor (title, artist, album, album artist, year, track number, and cover art, with optional rematch after saving).
- Add official Apple Podcasts source (top charts, show and episode search, RSS feeds, local subscriptions, streaming, and episode downloads).
- Add album art preview for the Windows taskbar thumbnail and Alt+Tab switcher with a toggle under Settings → Appearance → Material & Window (contributor: @EmoXW).
- Add per-platform Download Quality settings matching each platform's own audio quality tiers.
- Add per-platform quality catalog discovery and a Refresh Catalog button for custom audio sources (supporting master, Atmos, and spatial tiers).
- Support both global and per-platform custom source quality overrides plus a Custom Request field passing raw quality codes verbatim.
- Add Liquid Glass opacity, blur, and scatter controls with a scrollable multi-photo Apple Park live preview in Settings.
- Add unified Blossom Liquid Glass menu morphing springs and foreground lensing across player and context menus.
- And many more improvements.

### Bug Fixes
- Fix local library search showing a Top Results heading (contributor: @ShiomiMio).
- Fix local library scanning, sorting, offline drive retention, and atomic tag writes (contributor: @ShiomiMio).
- Fix Bilibili playback, codec fallback, danmaku cleanup, SponsorBlock bounds, and network recovery (contributor: @ShiomiMio).
- Fix custom audio source plugins, script timers, quality resolution, and atomic persistence (contributor: @ShiomiMio).
- Fix visualizer shader caching, frame pacing, and device-following capture (contributor: @ShiomiMio).
- Fix lyrics encoding parsing, RTL layout, matching accuracy, offset persistence, and D3D11 backdrop continuity (contributor: @ShiomiMio).
- Fix playback queue shuffle order, sleep timer, Opus gapless transitions, expired stream resume, and resampling (contributor: @ShiomiMio).
- Fix multi-platform login polling, NetEase inbox and Listen Together sync, QQ/KuGou pagination, and token redaction (contributor: @ShiomiMio).
- Fix NetEase Home ranking, recommended new songs, and desktop home cards not starting playback.
- Fix font sharpness shifting during the Settings open transition.
- Fix lyrics background overexposure flash on bright/white covers.
- Fix intermittent hover flicker on Apple Music Home motion covers.
- Fix Bilibili QR login code size, credential parsing, and silent polling errors.
- Fix KuGou Concept VIP tracks capping at 1-minute previews and distinguish Concept VIP from Super VIP badges.
- Fix intermittent black cover and backdrop flashes during lyrics track switches or slow artwork loads.
- Fix switching away from Artwork Aurora failing to switch back cleanly.
- Fix floating Lyrics menu closing unexpectedly when toggling backdrop or display options.
- Fix Lyrics shader backdrops not receiving live audio spectrum levels.
- Fix 144 Hz monitors running above refresh rate when composition `Present` returns without blocking.
- Fix Local / NAS backend merging local and WebDAV folder cards into sidebar, library, and search playlists.
- Fix intermittent NetEase Cloud audio stream fetch failures (e.g. m801 CDN nodes) by adding TLS 1.2/HTTP 1.1 fresh-socket retry, HTTP fallback, and stream URL re-resolution.
- Fix duplicate error banner overlapping behind the main toast when embedded Settings is open.
- Fix Desktop Lyrics still showing pronunciation text after turning off Show Pronunciation in Lyrics settings.
- Fix QQ Music romanization entering the translation field and remove leftover Chinese homophone transliteration from Desktop Lyrics.
- Fix overlapping multi-vocal Desktop Lyrics twitching and support 2–3 simultaneously highlighted lines.
- Fix square artist loading placeholders and speed up artist page navigation and first-page loading.
- Fix lyrics motion timing, glow flicker, and echo alignment.
- Fix KuGou Music album and artist fetching and click-through navigation, with popular fallbacks for empty library views.
- Remove forced device Dolby checks blocking Atmos speaker and passthrough output on capable devices.
- Fix WASAPI exclusive output compatibility and resampling across non-AM-Native backends.
- Fix WASAPI exclusive mode silence on some devices and end-of-track noise (contributor: @ShiomiMio).
- Fix Dolby Spatial Audio heap corruption crash and USB DAC exclusive popping, and optimize OpenJOC real-time decoding.
- Support Dolby Binaural playback and mid-track switching over WASAPI exclusive with unified status summaries.
- Fix LyricsBlossom sweep jitter, improve synced title/artist marquee scrolling, and keep the scrubber expanded while dragging.

### Other Changes
- Align lyrics backdrop colors and timing with Apple Music for macOS (contributor: @ShiomiMio).
- Change Previous-track restart threshold from 4s to 3s (contributor: @ShiomiMio).
- Reorganize Apple Music player bar and More popover menus: remove the favorite button from the player bar, fold Favorite into the "Add to" submenu alongside Library and playlists, unify "Go to" into a cascading submenu, and fold Sleep Timer presets into a submenu.
- Enlarge inline Settings login QR codes and refine dark module rendering.
- Slightly brighten the standard (high-precision) lyrics backdrop between the previous dark output and Legacy mode while keeping bright-cover anti-flash protection.
- Reorganize Lyrics `•••` menu: fold "Add to Library" into "Add to…", move "Lyrics Offset" into the "Lyrics" submenu, and expand matched/selectable lyrics sources inline.
- Update the Lyrics Display menu to cycle backdrop styles and expose a direct "Lightweight" toggle.
- Replace the top-level album shortcut in the Now Playing menu with a "Go to" cascading submenu (album first, collapsible scrollable artist list when over 10 artists, and "Go to Playlist" at the bottom) while keeping "Add to…".
- Remove Summer Pool lyrics backdrop and sample showcase stage entries.
- Rename "Blossom Motion" to "New Lyrics" and restore New Lyrics motion, sweep, and glow rendering to the initial LyricsBlossom merge baseline.
- Reposition the Apple Music Web Dolby 3D camera behind and above the listener with upgraded head and headphone visuals.
- Use a fixed width for the Lyrics `•••` popover so long album names do not stretch the menu.
- Merge sidebar "Downloaded" into Local Music as a dedicated "Downloaded" tab showing queue and files.
- Replace quick-download buttons on NetEase and Apple Music track rows with Like/Favorite (keeping Download in More menus).
- Extract dev pre-release notes from README automatically and keep the post-update popup single-version.

## What's new in v0.5.0

181 non-merge commits since v0.4.1; full history is available on [GitHub Releases](https://github.com/N20xDuli/AM-Light/releases).

### New Features
- Add redesigned NetEase Home, Featured, and Podcast views with badges and category tabs.
- Add split NetEase sidebar sections for Created and Subscribed playlists with quick creation.
- Add NetEase Messages, Comments, Mentions, and Notices popover with replies and Listen Together join.
- Add Bilibili video mode, Range streaming, multi-codec HW/SW decode, danmaku, and web shortcuts (contributor: @ShiomiMio).
- Add Bilibili portrait/1:1/4:3 layouts, scroll-driven PiP, SponsorBlock skipping, and danmaku blocklists.
- Add bit-perfect WASAPI exclusive output with toggles in non-AM player menus (contributor: @ShiomiMio).
- Add Frosted Glass surface material, Windows high-contrast themes, and continuous corner styling (contributor: @ShiomiMio).
- Add rebuilt Settings structure, embedded/standalone window toggle, animation speed slider, and default theme pack (contributor: @ShiomiMio).
- Add Local Music table view, batch actions, CUE sheets, local playlists, and A–Z index strip (contributor: @ShiomiMio).
- Add queue cover art and drag reordering, cross-restart queue restore, and player-bar output device menu (contributor: @ShiomiMio).
- Add Japanese furigana readings above kanji in lyrics (contributor: @ShiomiMio).
- Add higher quality audio tiers for NetEase Cloud and QQ Music.
- Add Stable and Early Access update channels with dev build timestamps.
- Add live supporters and contributors page plus What's New button under About.
- Add Apple Music Turkey (`TR`) storefront detection and manual selector.
- Add optional player-bar time labels (off by default) and collapsible volume popover.
- Add lyrics anti-aliasing tier switch, custom backgrounds, and sidebar profile toggle.
- Add keyboard focus navigation, shortcuts, horizontal wheel, touch panning, and Snap Layouts (contributor: @ShiomiMio).
- Add icon tooltips, native-style context menus, and taskbar thumbnail controls (contributor: @ShiomiMio).
- Add search landing page, mixed top results, and centered empty states (contributor: @ShiomiMio).
- Add redesigned Windows installer with progress bar, dark mode, and five languages (contributor: @ShiomiMio).
- Add Custom JS audio source backend support for LX Music and MusicFree scripts.
- And many more improvements.

### Bug Fixes
- Fix NetEase Listen Together sync loops, seek rollbacks, and premature disconnects.
- Fix lyrics text sharpness regression on resize and hidden picture emoji on active lines (contributor: @ShiomiMio).
- Fix misaligned lyrics translations, disabled pronunciation leaks, and clipped credits (contributor: @ShiomiMio).
- Fix Bilibili audio-before-video, A/V drift, low-opacity danmaku shadows, and scroll stutters.
- Fix Bilibili long-GOP seeking, portrait quality, mute badge, danmaku density, and follow button contrast (contributor: @ShiomiMio).
- Fix HiDPI settings blur offset and underlying card hover bleed behind the player bar (contributor: @ShiomiMio).
- Fix NetEase VIP error reporting, play-count scrobbling, library paging, and cloud-disk metadata (contributor: @ShiomiMio).
- Fix QQ Music parallel paging/retries and KuGou full playlist loading and errors (contributor: @ShiomiMio).
- Fix Spotify authorization cooldown and redundant EME init (contributor: @JayJiang511).
- Fix Spotify token renewal races, full playlists, and skip handling (contributor: @ShiomiMio).
- Fix Apple Music duplicate playlist tracks, localized names, token storms, and Web AM recovery (contributor: @ShiomiMio).
- Fix custom source starting track selection, transfer blocking navigation, and sidebar double-click (contributor: @ShiomiMio).
- Fix local library scanning, multi-disc sorting, FLAC decode, same-named albums, and index saves (contributor: @ShiomiMio).
- Fix multichannel downmix, exclusive device release on pause, fade transitions, and gapless playback (contributor: @ShiomiMio).
- Fix network/device recovery, paused listening time tracking, and COM shutdown crashes (contributor: @ShiomiMio).
- Fix atomic settings saves, resumable update downloads, log redaction, and proxy hot-switching (contributor: @ShiomiMio).
- Fix installer small-screen layout, non-admin upgrades, and uninstall cleanup (contributor: @ShiomiMio).
- And many more improvements.

### Other Changes
- Sync upstream AMExclusive to 1.93 (Nocturne) and rebuild the hook DLL.
- Switch Listen Together, What's New, and Transfer dialogs to clean solid styling (no glass).
- Set default Liquid Glass dispersion to 0 and unify popover timing and shared spring motion (contributor: @ShiomiMio).
- Remove light-mode button shadows and standardize 1px borders, icons, and five-language copy (contributor: @ShiomiMio).
- Fix bold CJK faces and JP/TC baselines; align content-aware top bar and overlay sidebar (contributor: @ShiomiMio).
- Refine lyrics cover launch, full-window color fade, and desktop lyrics motion/lock controls (contributor: @ShiomiMio).
- Update Apple Music Discover layout with 2026 Year-End and holiday filters.
- Optimize idle partial repaints, background pause, VSync pacing, prefetch, and FIR resampling (contributor: @ShiomiMio).
- Remove redundant status text from desktop lyrics menu entries.
- And many more improvements.

## Contributors

Thanks to our contributors across v0.4.1–v0.5.0:
- [@ShiomiMio](https://github.com/ShiomiMio) (PR #12, #15, #17–#25)
- [@JayJiang511](https://github.com/JayJiang511) (PR #14)

## Playback backends

Switch between 10 playback backends in **Settings** under **Sources & Accounts**. Home, search, and library views adapt to the active backend, and playlist transfer matches tracks across platforms.

| Backend | Playback pipeline | Key capabilities |
| :--- | :--- | :--- |
| **Apple Music Native** | Microsoft Store `AMPLibraryAgent` | Hi-Res Lossless and ALAC, built-in WASAPI Exclusive output (SRC bypass), one-click DRM repair, library sync |
| **Apple Music Web (not recommended)** | Silent Edge engine and MusicKit JS | Capped at AAC 256 kbps and requires local Edge. Use Apple Music Native instead. |
| **NetEase Cloud** | MediaFoundation + WASAPI | QR and cookie login, Home/Featured/Podcast views, split playlists, inbox, Listen Together, YRC lyrics, comments |
| **QQ Music** | MediaFoundation + WASAPI | QQ and WeChat QR login, cookie login, Daily 30, charts, recent plays, higher quality tiers, comments |
| **KuGou Music** | MediaFoundation + WASAPI | QR and cookie login, daily recommendations, VIP stream fallback, KRC word lyrics, comments |
| **Local & NAS** | MediaFoundation + WASAPI | Local folders, SMB shares, WebDAV, Subsonic, and Navidrome with built-in OGG Vorbis, Opus, and FLAC decoding |
| **Bilibili Audio** | MediaFoundation + WASAPI | DASH audio and video playback, danmaku filters, SponsorBlock, Favorites, Collections, watch history, sleep timer |
| **Spotify** | Rust Pathfinder, spclient, and Widevine | Home recommendations, recent plays, playlist and album views, synced lyrics, playback control |
| **Custom Source** | QuickJS sandbox + WASAPI | Imported JS source scripts with native playback and track downloads |
| **External SMTC** | Windows SMTC | Reads external player sessions for lyrics and visualizer views |

> [!NOTE]
> Multi-source Apple Music library upload, virtual playlists, and the plugin system are experimental and may hit rate limits or sync errors.

## Core capabilities

- **Direct2D and DirectComposition UI.** Supports Liquid Glass, Frosted Glass, and Solid styles, Dark, Light, and 4-role custom themes, 0 to 28 px window corner radius, custom image and video backgrounds, and responsive wide and narrow layouts.
- **Word-synced and desktop lyrics.** Parses TTML, YRC, KRC, and LRC lyrics with per-language custom fonts, subpixel word float, emphasis glow, and draggable click-through desktop lyrics.
- **WASAPI real-time visualizer.** Includes Audio Quality (0 to 48 kHz spectrogram waterfall and soundstage), Rhythm Ring, Reactor Core, Retro XP, Aurora Ribbon, and AudioLink modes with per-page FPS limits.
- **Plugin extensions.** Provides a DPAPI credential vault, Safe Mode, and Plugin Center UI. See the [Standalone HTML plugin guide](docs/plugin-dev-guide/index.html).
- **Five UI languages.** Includes Simplified Chinese, Traditional Chinese, English, Japanese, and Korean with system-locale detection and live switching without restart.

## Quick start

### 1. Prepare Apple Music Native (optional)

Follow these steps if you use the default **Apple Music Native** backend. Skip them if you use another backend.

1. Install the official **Apple Music** app from the Microsoft Store.
2. Open the official app and sign in with an Apple ID that has an active subscription.
3. Play any song once in the official app and confirm audio output to initialize FairPlay device credentials.
4. Close or minimize the official app and launch **AM Light**.

If official Apple Music skips tracks or stalls at `0:00` with no sound, open **Settings**, go to **Performance & Cache**, and run the built-in one-click DRM repair. You can also use [apple-music-windows-drm-fix](https://github.com/N20xDuli/apple-music-windows-drm-fix).

### 2. Download and install

1. Download `AM-Light-Setup-v0.5.0-x64.exe` from [GitHub Releases](https://github.com/N20xDuli/AM-Light/releases) and run it.
2. For early access builds, download `AM-Light-Setup-dev-x64.exe` from the [dev pre-release page](https://github.com/N20xDuli/AM-Light/releases/tag/dev) or switch to the Early Access update channel in Settings.
3. For a silent install, run:

```powershell
.\AM-Light-Setup-v0.5.0-x64.exe --silent --dir="C:\Path\To\AM-Light"
```

To uninstall, use Windows **Installed Apps** or run `Uninstall-AM-Light.exe` in the install folder.

### 3. Sync accounts (optional)

Open **Settings**, go to **Sources & Accounts**, and sign in with a QR code or paste your cookie or token. All credentials, tokens, and caches stay on your local machine.

## Requirements

- **Operating system.** Windows 10 or Windows 11 (x64).
- **Graphics.** Direct3D 11 and Direct2D GPU. Falls back to WARP when hardware acceleration is unavailable.
- **Optional.** Microsoft Store **Apple Music** app, required only for the Apple Music Native backend.

## Build from source

Install a Rust toolchain (`x86_64-pc-windows-gnu` or MSVC). On GNU toolchains, install MinGW-w64 and put `windres` in `PATH`.

```powershell
# Run library unit tests (single-threaded for shared playback clock tests)
cargo test --lib -- --test-threads=1

# Build the main executable (Release)
cargo build --release --bin AM-Light

# Build the Windows installer
$env:AM_LIGHT_BIN_PATH = "target\release\AM-Light.exe"
cargo build --release --manifest-path installer\Cargo.toml
```

## Community and feedback

- **QQ Group.** `1124966703`
- **Issues.** [GitHub Issues](https://github.com/N20xDuli/AM-Light/issues)

## Support

If you find AM Light useful, you can support development via [Afdian](https://afdian.com/a/amlight) or the QR codes below (please include a note).

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/donate/wechat.jpg" alt="WeChat Pay QR code" width="240" />
      <br />
      <sub><b>WeChat Pay</b> (please include a note)</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/donate/alipay.jpg" alt="Alipay QR code" width="240" />
      <br />
      <sub><b>Alipay</b> (please include a note)</sub>
    </td>
  </tr>
</table>

## Credits and license

- Lyrics parsing, timeline calibration, word motion curves, and the dual-pass aurora lyrics presentation reference **LyricsBlossom** and its author's technical notes.
- Built-in WASAPI Exclusive output for Apple Music Native integrates [AntiOblivionis/AMExclusive](https://github.com/AntiOblivionis/AMExclusive), which uses [MinHook](https://github.com/TsudaKageyu/minhook) and [rigtorp/SPSCQueue](https://github.com/rigtorp/SPSCQueue).
- Apple Music Windows DRM diagnostics and repair integrate [N20xDuli/apple-music-windows-drm-fix](https://github.com/N20xDuli/apple-music-windows-drm-fix).
- NetEase Cloud recommendation and history endpoints reference [CirrusMusic](https://github.com/Guang233/CirrusMusic) and [NeteaseCloudMusicApiEnhanced/api-enhanced](https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced).
- Bilibili audio recommendations, watch history, and CDN selection reference [BBPlayer](https://github.com/bbplayer-app/bbplayer).
- Bundled Latin and numeral UI text uses **Inter** under the [SIL Open Font License 1.1](assets/fonts/OFL.txt).
- See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party licenses. Released under the [MIT License](LICENSE).
