//! Asynchronous per-platform disk & memory cache statistics and safe selective cleanup.
//!
//! Strictly resolves paths through [`crate::paths`] (honoring `ScopedTestDataDir` and
//! `AM_LIGHT_TEST_SANDBOX=1`) and NEVER deletes login credentials, cookies, settings, or
//! user downloads.

use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlatformCacheEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub status_detail: String,
    pub bytes: u64,
    pub file_count: usize,
    pub clearable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CacheOverviewSnapshot {
    pub entries: Vec<PlatformCacheEntry>,
    pub total_bytes: u64,
    pub total_files: usize,
    pub mem_page_items: usize,
    pub scanning: bool,
    pub scanned_at: Option<Instant>,
}

/// Counts of cached playlist/detail records per platform captured cheaply on the UI thread
/// before dispatching the blocking disk scan.
#[derive(Clone, Copy, Debug, Default)]
pub struct CacheMemCounts {
    pub detail_mem_items: usize,
    pub am_playlists: usize,
    pub netease_playlists: usize,
    pub qq_playlists: usize,
    pub kugou_playlists: usize,
    pub bili_playlists: usize,
    pub spotify_playlists: usize,
    pub local_songs: usize,
}

/// Formats byte counts cleanly for Settings rows (`0 B`, `12.4 KB`, `48.2 MB`, `1.12 GB`).
pub fn format_cache_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes == 0 {
        "0 B".to_string()
    } else if (bytes as f64) < KB {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else if (bytes as f64) < GB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.2} GB", bytes as f64 / GB)
    }
}

/// Recursively sums `(total_bytes, file_count)` under `path` (bounded depth to prevent symlink loops).
pub fn scan_path_bytes_and_files(path: &Path) -> (u64, usize) {
    fn walk(p: &Path, depth: u8, bytes: &mut u64, files: &mut usize) {
        if depth > 8 {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(p) else {
            return;
        };
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_file() {
            *bytes = bytes.saturating_add(meta.len());
            *files = files.saturating_add(1);
            return;
        }
        if meta.is_dir() {
            let Ok(rd) = std::fs::read_dir(p) else {
                return;
            };
            for ent in rd.flatten() {
                walk(&ent.path(), depth + 1, bytes, files);
            }
        }
    }
    let mut b = 0u64;
    let mut f = 0usize;
    walk(path, 0, &mut b, &mut f);
    (b, f)
}

fn scan_opt_path(opt: Option<PathBuf>) -> (u64, usize) {
    opt.map(|p| scan_path_bytes_and_files(&p)).unwrap_or((0, 0))
}

fn bili_video_cache_dir() -> Option<PathBuf> {
    if crate::paths::is_test_sandbox() {
        return crate::paths::local_root_strict().map(|r| r.join("am-light-bili-video"));
    }
    Some(std::env::temp_dir().join("am-light-bili-video"))
}

fn local_art_cache_dir() -> Option<PathBuf> {
    crate::paths::legacy_hyphen_local_root().map(|r| r.join("local_art_cache"))
}

fn spotify_media_cache_dir() -> PathBuf {
    crate::paths::spotify_data_dir_readonly().join("spotify_media_cache")
}

fn spotify_edge_profile_cache_dir() -> PathBuf {
    crate::paths::spotify_data_dir_readonly()
        .join("spotify_edge_profile")
        .join("Default")
        .join("Cache")
}

fn web_am_edge_cache_dir() -> PathBuf {
    crate::paths::web_am_profile_dir()
        .join("Default")
        .join("Cache")
}

fn playlists_disk_cache_path() -> Option<PathBuf> {
    crate::paths::roaming_root().map(|r| r.join("playlists_cache_v1.json"))
}

/// Scans all platform disk caches synchronously (call on `tokio::task::spawn_blocking`).
pub fn scan_all_platform_caches_blocking(mem: CacheMemCounts) -> CacheOverviewSnapshot {
    // 1. Apple Music (Motion Artwork MP4 + Web AM Edge HTTP cache + playlist cache count)
    let (am_motion_b, am_motion_f) = scan_opt_path(crate::paths::motion_art_cache_dir());
    let (am_web_b, am_web_f) = scan_path_bytes_and_files(&web_am_edge_cache_dir());
    let am_bytes = am_motion_b.saturating_add(am_web_b);
    let am_files = am_motion_f.saturating_add(am_web_f);
    let am_detail = if am_motion_b > 0 || am_web_b > 0 {
        format!(
            "动态封面 {} · 网页缓存 {} · 歌单 {} 项",
            format_cache_bytes(am_motion_b),
            format_cache_bytes(am_web_b),
            mem.am_playlists
        )
    } else if mem.am_playlists > 0 {
        format!("歌单缓存 {} 项 · 暂无媒体文件", mem.am_playlists)
    } else {
        "空闲 · 暂无磁盘缓存".to_string()
    };

    // 2. Spotify (Encrypted segment LRU cache + Edge HTTP cache)
    let (sp_seg_b, sp_seg_f) = scan_path_bytes_and_files(&spotify_media_cache_dir());
    let (sp_edge_b, sp_edge_f) = scan_path_bytes_and_files(&spotify_edge_profile_cache_dir());
    let sp_bytes = sp_seg_b.saturating_add(sp_edge_b);
    let sp_files = sp_seg_f.saturating_add(sp_edge_f);
    let sp_detail = if sp_seg_b > 0 || sp_edge_b > 0 {
        format!(
            "音频分段 {} ({} 文件) · 网页 {}",
            format_cache_bytes(sp_seg_b),
            sp_seg_f,
            format_cache_bytes(sp_edge_b)
        )
    } else if mem.spotify_playlists > 0 {
        format!("歌单缓存 {} 项 · 暂无音频分段", mem.spotify_playlists)
    } else {
        "空闲 · 暂无磁盘缓存".to_string()
    };

    // 3. Shared native streaming audio cache (NetEase / QQ / KuGou / Bilibili Audio / CustomSource)
    let (stream_b, stream_f) = scan_path_bytes_and_files(&crate::paths::stream_cache_dir());
    let stream_detail = format!(
        "{} 个音频缓存 · 歌单: 网易云 {} / QQ {} / 酷狗 {} / B站 {}",
        stream_f,
        mem.netease_playlists,
        mem.qq_playlists,
        mem.kugou_playlists,
        mem.bili_playlists
    );

    // 4. Bilibili DASH Video temp cache
    let (bili_b, bili_f) = scan_opt_path(bili_video_cache_dir());
    let bili_detail = if bili_f > 0 {
        format!("DASH 视频缓存 {} 个文件 (上限 2 文件)", bili_f)
    } else {
        "空闲 · 暂无视频临时缓存".to_string()
    };

    // 5. Artwork disk cache (All platforms HTTP + Local embedded covers)
    let (http_art_b, http_art_f) = scan_opt_path(crate::paths::art_cache_dir());
    let (loc_art_b, loc_art_f) = scan_opt_path(local_art_cache_dir());
    let art_bytes = http_art_b.saturating_add(loc_art_b);
    let art_files = http_art_f.saturating_add(loc_art_f);
    let art_detail = format!(
        "在线封面 {} ({} 张) · 本地封面 {} ({} 张)",
        format_cache_bytes(http_art_b),
        http_art_f,
        format_cache_bytes(loc_art_b),
        loc_art_f
    );

    // 6. Local music & lyrics cache
    let (lyr_b, lyr_f) = scan_opt_path(crate::paths::lyrics_online_cache_dir());
    let (lcov_b, lcov_f) = scan_opt_path(crate::paths::local_cover_cache_path());
    let (lidx_b, lidx_f) = scan_opt_path(crate::paths::local_library_index_path());
    let (pld_b, pld_f) = scan_opt_path(playlists_disk_cache_path());
    let local_bytes = lyr_b
        .saturating_add(lcov_b)
        .saturating_add(lidx_b)
        .saturating_add(pld_b);
    let local_files = lyr_f + lcov_f + lidx_f + pld_f;
    let local_detail = format!(
        "歌词 {} ({} 首) · 索引/歌单 {} · 本地 {} 曲",
        format_cache_bytes(lyr_b),
        lyr_f,
        format_cache_bytes(lcov_b + lidx_b + pld_b),
        mem.local_songs
    );

    // 7. GPU shader cache & in-memory page cache
    let (sh_b, sh_f) = scan_opt_path(crate::paths::shader_cache_dir());
    let sh_detail = format!(
        "DXBC 着色器 {} 个 · 页面内存缓存 {} 项",
        sh_f, mem.detail_mem_items
    );

    let entries = vec![
        PlatformCacheEntry {
            id: "apple_music",
            label: "Apple Music",
            status_detail: am_detail,
            bytes: am_bytes,
            file_count: am_files,
            clearable: am_motion_f > 0,
        },
        PlatformCacheEntry {
            id: "spotify",
            label: "Spotify",
            status_detail: sp_detail,
            bytes: sp_bytes,
            file_count: sp_files,
            clearable: sp_seg_f > 0,
        },
        PlatformCacheEntry {
            id: "stream_platforms",
            label: "网易云 / QQ / 酷狗 / 流媒体",
            status_detail: stream_detail,
            bytes: stream_b,
            file_count: stream_f,
            clearable: stream_f > 0,
        },
        PlatformCacheEntry {
            id: "bilibili",
            label: "哔哩哔哩视频",
            status_detail: bili_detail,
            bytes: bili_b,
            file_count: bili_f,
            clearable: bili_f > 0,
        },
        PlatformCacheEntry {
            id: "artwork",
            label: "封面图片（全平台）",
            status_detail: art_detail,
            bytes: art_bytes,
            file_count: art_files,
            clearable: http_art_f > 0,
        },
        PlatformCacheEntry {
            id: "local_lyrics",
            label: "本地音乐与歌词",
            status_detail: local_detail,
            bytes: local_bytes,
            file_count: local_files,
            clearable: lyr_f > 0,
        },
        PlatformCacheEntry {
            id: "shaders_mem",
            label: "着色器与页面缓存",
            status_detail: sh_detail,
            bytes: sh_b,
            file_count: sh_f,
            clearable: sh_f > 0 || mem.detail_mem_items > 0,
        },
    ];

    let total_bytes = entries.iter().fold(0u64, |acc, e| acc.saturating_add(e.bytes));
    let total_files = entries.iter().fold(0usize, |acc, e| acc.saturating_add(e.file_count));

    CacheOverviewSnapshot {
        entries,
        total_bytes,
        total_files,
        mem_page_items: mem.detail_mem_items,
        scanning: false,
        scanned_at: Some(Instant::now()),
    }
}

fn remove_files_in_dir(dir: &Path) -> u64 {
    let mut freed = 0u64;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if let Ok(meta) = std::fs::symlink_metadata(&p) {
            if meta.is_file() && std::fs::remove_file(&p).is_ok() {
                freed = freed.saturating_add(meta.len());
            }
        }
    }
    freed
}

/// Safely removes disposable cache files for the requested platform category (or `"all"`).
/// Returns approximate freed bytes without touching credentials, cookies, or downloads.
pub fn clear_platform_cache_blocking(category_id: &str) -> u64 {
    let mut freed = 0u64;
    let all = category_id == "all";
    if all || category_id == "apple_music" {
        if let Some(dir) = crate::paths::motion_art_cache_dir() {
            freed = freed.saturating_add(remove_files_in_dir(&dir));
        }
    }
    if all || category_id == "spotify" {
        let dir = spotify_media_cache_dir();
        freed = freed.saturating_add(remove_files_in_dir(&dir));
        #[cfg(target_os = "windows")]
        let _ = crate::spotify_player::clear_media_cache();
    }
    if all || category_id == "stream_platforms" {
        freed = freed.saturating_add(remove_files_in_dir(&crate::paths::stream_cache_dir()));
    }
    if all || category_id == "bilibili" {
        if let Some(dir) = bili_video_cache_dir() {
            freed = freed.saturating_add(remove_files_in_dir(&dir));
        }
    }
    if all || category_id == "artwork" {
        if let Some(dir) = crate::paths::art_cache_dir() {
            freed = freed.saturating_add(remove_files_in_dir(&dir));
        }
    }
    if all || category_id == "local_lyrics" {
        if let Some(dir) = crate::paths::lyrics_online_cache_dir() {
            freed = freed.saturating_add(remove_files_in_dir(&dir));
        }
    }
    if all || category_id == "shaders_mem" {
        if let Some(dir) = crate::paths::shader_cache_dir() {
            freed = freed.saturating_add(remove_files_in_dir(&dir));
        }
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_cache_bytes_formats_clean_units() {
        assert_eq!(format_cache_bytes(0), "0 B");
        assert_eq!(format_cache_bytes(512), "512 B");
        assert_eq!(format_cache_bytes(1536), "1.5 KB");
        assert_eq!(format_cache_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_cache_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn scan_and_clear_platform_caches_in_isolated_sandbox() {
        let tmp = std::env::temp_dir().join(format!(
            "amlight_cache_stats_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _guard = crate::paths::ScopedTestDataDir::new(tmp.clone());

        let stream_dir = crate::paths::stream_cache_dir();
        std::fs::create_dir_all(&stream_dir).unwrap();
        std::fs::write(stream_dir.join("track_a.flac"), vec![7u8; 4096]).unwrap();

        let sp_dir = spotify_media_cache_dir();
        std::fs::create_dir_all(&sp_dir).unwrap();
        std::fs::write(sp_dir.join("seg1.seg"), vec![3u8; 2048]).unwrap();

        let art_dir = crate::paths::art_cache_dir().unwrap();
        std::fs::create_dir_all(&art_dir).unwrap();
        std::fs::write(art_dir.join("c1.img"), vec![1u8; 1024]).unwrap();

        let snap = scan_all_platform_caches_blocking(CacheMemCounts {
            detail_mem_items: 5,
            netease_playlists: 3,
            ..Default::default()
        });
        assert_eq!(snap.entries.len(), 7);
        assert!(snap.total_bytes >= 4096 + 2048 + 1024);
        assert_eq!(
            snap.entries.iter().find(|e| e.id == "stream_platforms").unwrap().bytes,
            4096
        );
        assert_eq!(
            snap.entries.iter().find(|e| e.id == "spotify").unwrap().bytes,
            2048
        );
        assert_eq!(
            snap.entries.iter().find(|e| e.id == "artwork").unwrap().bytes,
            1024
        );

        let freed = clear_platform_cache_blocking("stream_platforms");
        assert_eq!(freed, 4096);
        let snap2 = scan_all_platform_caches_blocking(CacheMemCounts::default());
        assert_eq!(
            snap2.entries.iter().find(|e| e.id == "stream_platforms").unwrap().bytes,
            0
        );
        // Spotify cache remains untouched by selective clear.
        assert_eq!(
            snap2.entries.iter().find(|e| e.id == "spotify").unwrap().bytes,
            2048
        );

        let _ = clear_platform_cache_blocking("all");
        let snap3 = scan_all_platform_caches_blocking(CacheMemCounts::default());
        assert_eq!(snap3.total_bytes, 0);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
