//! Official public Apple Podcasts source backend (Issue #26 Part B).
//!
//! Uses only Apple's public unauthenticated endpoints:
//! - Top charts: `https://rss.applemarketingtools.com/api/v2/{sf}/podcasts/top/{limit}/podcasts.json`
//! - Search: `https://itunes.apple.com/search?media=podcast&entity={podcast|podcastEpisode}&country={sf}&term=...`
//! - Lookup + RSS 2.0 feed: `https://itunes.apple.com/lookup?id={collection_id}&entity=podcast`
//!
//! Subscriptions are persisted atomically in `<app_data_dir>/apple_podcasts_subs.json`.

use crate::am_agent::AgentTrackInput;
use crate::backends::ResolvedAudioStream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const HTTP_TIMEOUT: Duration = Duration::from_secs(12);
const SUBS_FILENAME: &str = "apple_podcasts_subs.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastShow {
    pub collection_id: String,
    pub title: String,
    pub artist: String,
    pub artwork_url: Option<String>,
    pub feed_url: Option<String>,
    pub genre: String,
    pub episode_count: u32,
    pub storefront: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PodcastEpisode {
    pub id: String,
    pub collection_id: String,
    pub show_title: String,
    pub artist: String,
    pub title: String,
    pub summary: String,
    pub enclosure_url: String,
    pub mime_type: String,
    pub duration_sec: f64,
    pub pub_date: String,
    pub artwork_url: Option<String>,
}

impl PodcastEpisode {
    pub fn to_agent_track(&self) -> AgentTrackInput {
        AgentTrackInput {
            id: self.id.clone(),
            catalog_id: Some(self.enclosure_url.clone()),
            kind: Some("podcast-episode".to_string()),
            name: self.title.clone(),
            artist_name: if !self.artist.trim().is_empty() {
                self.artist.clone()
            } else {
                self.show_title.clone()
            },
            album_name: self.show_title.clone(),
            duration_sec: self.duration_sec.max(0.0),
            artwork_url: self.artwork_url.clone(),
            ..Default::default()
        }
    }
}

fn fnv1a_64_hex(input: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in input.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn normalize_storefront(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        trimmed
    } else {
        "us".to_string()
    }
}

/// Validates that an enclosure/feed URL uses `http://` or `https://` and has a non-empty host.
pub fn validate_enclosure_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("播客音频链接为空".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("播客音频链接包含非法字符".to_string());
    }
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        return Err("仅支持 http/https 播客音频链接".to_string());
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
    if host.is_empty() || !host.contains('.') {
        return Err("播客音频链接主机名无效".to_string());
    }
    Ok(trimmed.to_string())
}

/// Infers a download/playback audio extension from MIME type and URL path.
pub fn infer_audio_ext(url: &str, mime_type: &str) -> String {
    let m = mime_type.trim().to_ascii_lowercase();
    if m.contains("mp4") || m.contains("m4a") || m.contains("x-m4a") {
        return "m4a".to_string();
    }
    if m.contains("mpeg") || m.contains("mp3") {
        return "mp3".to_string();
    }
    if m.contains("aac") {
        return "aac".to_string();
    }
    if m.contains("opus") {
        return "opus".to_string();
    }
    if m.contains("ogg") || m.contains("vorbis") {
        return "ogg".to_string();
    }
    if m.contains("wav") {
        return "wav".to_string();
    }
    let path_only = url.split(['?', '#']).next().unwrap_or(url);
    if let Some((_, ext)) = path_only.rsplit_once('.') {
        let lower = ext.to_ascii_lowercase();
        match lower.as_str() {
            "mp3" | "m4a" | "aac" | "ogg" | "opus" | "wav" | "flac" => return lower,
            "mp4" => return "m4a".to_string(),
            _ => {}
        }
    }
    "mp3".to_string()
}

/// Resolves a direct validated RSS enclosure URL into a playable/downloadable stream.
pub fn resolve_episode_stream(
    enclosure_url: &str,
    mime_type: &str,
) -> Result<ResolvedAudioStream, String> {
    let url = validate_enclosure_url(enclosure_url)?;
    let file_ext = infer_audio_ext(&url, mime_type);
    Ok(ResolvedAudioStream {
        url,
        file_ext,
        quality_label: "Apple Podcasts".to_string(),
        ..Default::default()
    })
}

/// Parses `<itunes:duration>` values (`HH:MM:SS`, `MM:SS`, or raw seconds).
pub fn parse_itunes_duration(raw: &str) -> f64 {
    let s = raw.trim();
    if s.is_empty() {
        return 0.0;
    }
    if !s.contains(':') {
        return s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        2 => {
            let m = parts[0].trim().parse::<f64>().unwrap_or(0.0);
            let sec = parts[1].trim().parse::<f64>().unwrap_or(0.0);
            (m * 60.0 + sec).max(0.0)
        }
        3 => {
            let h = parts[0].trim().parse::<f64>().unwrap_or(0.0);
            let m = parts[1].trim().parse::<f64>().unwrap_or(0.0);
            let sec = parts[2].trim().parse::<f64>().unwrap_or(0.0);
            (h * 3600.0 + m * 60.0 + sec).max(0.0)
        }
        _ => 0.0,
    }
}

fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').and_then(|semi| {
            let entity = &rest[1..semi];
            let ch = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let num = entity.strip_prefix('#')?;
                    let code = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.parse::<u32>().ok()?,
                    };
                    char::from_u32(code).filter(|&c| c != '\0')?
                }
            };
            Some((ch, semi + 1))
        });
        let (ch, len) = decoded.unwrap_or(('&', 1));
        out.push(ch);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

fn strip_cdata(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after) = trimmed.strip_prefix("<![CDATA[") {
        if let Some(end) = after.rfind("]]>") {
            return after[..end].trim().to_string();
        }
    }
    unescape_xml_entities(trimmed).trim().to_string()
}

fn strip_simple_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_tag_text(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut search = block;
    while let Some(pos) = search.find(&open) {
        let after_name = &search[pos + open.len()..];
        let next_ch = after_name.chars().next();
        if !matches!(next_ch, Some('>' | ' ' | '\t' | '\r' | '\n')) {
            search = &search[pos + open.len()..];
            continue;
        }
        let gt = after_name.find('>')?;
        if gt > 0 && after_name.as_bytes()[gt - 1] == b'/' {
            search = &after_name[gt + 1..];
            continue;
        }
        let body_start = &after_name[gt + 1..];
        let end = body_start.find(&close)?;
        let text = strip_cdata(&body_start[..end]);
        if !text.is_empty() {
            return Some(text);
        }
        return None;
    }
    None
}

fn extract_attr(tag_head: &str, attr_name: &str) -> Option<String> {
    let lower = tag_head.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let needle_l = needle.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(rel) = lower[offset..].find(&needle_l) {
        let idx = offset + rel;
        if idx > 0 {
            let prev = lower.as_bytes()[idx - 1];
            if !matches!(prev, b' ' | b'\t' | b'\r' | b'\n') {
                offset = idx + needle_l.len();
                continue;
            }
        }
        let after = &tag_head[idx + needle_l.len()..];
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let val_start = &after[1..];
        let end = val_start.find(quote)?;
        let decoded = unescape_xml_entities(&val_start[..end]).trim().to_string();
        return (!decoded.is_empty()).then_some(decoded);
    }
    None
}

fn extract_tag_attr(block: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut search = block;
    while let Some(pos) = search.find(&open) {
        let after_name = &search[pos + open.len()..];
        let next_ch = after_name.chars().next();
        if !matches!(next_ch, Some('>' | ' ' | '\t' | '\r' | '\n' | '/')) {
            search = &search[pos + open.len()..];
            continue;
        }
        let gt = after_name.find('>')?;
        let head = &after_name[..gt];
        if let Some(val) = extract_attr(head, attr) {
            return Some(val);
        }
        search = &after_name[gt + 1..];
    }
    None
}

/// Pure-Rust RSS 2.0 XML parser for Apple Podcasts feeds.
pub fn parse_rss_feed(xml: &str, fallback_show: &PodcastShow) -> (PodcastShow, Vec<PodcastEpisode>) {
    let mut show = fallback_show.clone();
    let header_end = xml.find("<item").unwrap_or(xml.len());
    let channel_head = &xml[..header_end];

    if let Some(t) = extract_tag_text(channel_head, "title") {
        if show.title.trim().is_empty() {
            show.title = t;
        }
    }
    if let Some(a) = extract_tag_text(channel_head, "itunes:author") {
        if show.artist.trim().is_empty() {
            show.artist = a;
        }
    }
    if show.artwork_url.is_none() {
        show.artwork_url = extract_tag_attr(channel_head, "itunes:image", "href")
            .or_else(|| {
                extract_tag_text(channel_head, "image")
                    .and_then(|img_block| extract_tag_text(&img_block, "url"))
            });
    }

    let mut episodes = Vec::new();
    let mut rest = xml;
    while let Some(item_pos) = rest.find("<item") {
        let after_item = &rest[item_pos + 5..];
        if !matches!(
            after_item.chars().next(),
            Some('>' | ' ' | '\t' | '\r' | '\n')
        ) {
            rest = after_item;
            continue;
        }
        let Some(gt) = after_item.find('>') else {
            break;
        };
        let body_start = &after_item[gt + 1..];
        let Some(end_pos) = body_start.find("</item>") else {
            break;
        };
        let item_xml = &body_start[..end_pos];
        rest = &body_start[end_pos + 7..];

        let Some(raw_enc) = extract_tag_attr(item_xml, "enclosure", "url") else {
            continue;
        };
        let Ok(enclosure_url) = validate_enclosure_url(&raw_enc) else {
            continue;
        };
        let mime_type = extract_tag_attr(item_xml, "enclosure", "type").unwrap_or_default();
        let title = extract_tag_text(item_xml, "title")
            .unwrap_or_else(|| "未命名单集".to_string());
        let guid = extract_tag_text(item_xml, "guid").unwrap_or_else(|| enclosure_url.clone());
        let duration_sec = extract_tag_text(item_xml, "itunes:duration")
            .map(|d| parse_itunes_duration(&d))
            .unwrap_or(0.0);
        let pub_date = extract_tag_text(item_xml, "pubDate").unwrap_or_default();
        let artist = extract_tag_text(item_xml, "itunes:author")
            .unwrap_or_else(|| show.artist.clone());
        let summary_raw = extract_tag_text(item_xml, "itunes:summary")
            .or_else(|| extract_tag_text(item_xml, "description"))
            .unwrap_or_default();
        let summary = strip_simple_html_tags(&summary_raw);
        let artwork_url = extract_tag_attr(item_xml, "itunes:image", "href")
            .or_else(|| show.artwork_url.clone());
        let ep_hash = fnv1a_64_hex(&guid);
        let cid = if show.collection_id.is_empty() {
            "feed".to_string()
        } else {
            show.collection_id.clone()
        };
        episodes.push(PodcastEpisode {
            id: format!("pod:{cid}:{ep_hash}"),
            collection_id: cid,
            show_title: show.title.clone(),
            artist,
            title,
            summary,
            enclosure_url,
            mime_type,
            duration_sec,
            pub_date,
            artwork_url,
        });
    }

    if show.episode_count == 0 {
        show.episode_count = episodes.len() as u32;
    }
    (show, episodes)
}

fn upscale_podcast_art(raw: Option<&str>) -> Option<String> {
    let u = raw?.trim();
    if u.is_empty() {
        return None;
    }
    if u.contains("mzstatic.com") {
        Some(crate::local_media::upscale_itunes_artwork_url(u))
    } else {
        Some(u.to_string())
    }
}

/// Fetches top podcasts from Apple Marketing Tools official public feed.
pub async fn fetch_top_podcasts(storefront: &str, limit: usize) -> Result<Vec<PodcastShow>, String> {
    let sf = normalize_storefront(storefront);
    let capped = limit.clamp(1, 100);
    let try_url = |region: &str| {
        format!("https://rss.applemarketingtools.com/api/v2/{region}/podcasts/top/{capped}/podcasts.json")
    };
    let client = crate::http_client::browser_api();
    let mut resp = tokio::time::timeout(HTTP_TIMEOUT, client.get(try_url(&sf)).send())
        .await
        .map_err(|_| "获取 Apple 播客榜单超时".to_string())?
        .map_err(|e| format!("获取 Apple 播客榜单失败: {e}"))?;
    let mut used_sf = sf.clone();
    if resp.status().as_u16() == 404 && sf != "us" {
        resp = tokio::time::timeout(HTTP_TIMEOUT, client.get(try_url("us")).send())
            .await
            .map_err(|_| "获取 Apple 播客榜单超时".to_string())?
            .map_err(|e| format!("获取 Apple 播客榜单失败: {e}"))?;
        used_sf = "us".to_string();
    }
    if !resp.status().is_success() {
        return Err(format!("Apple 播客榜单返回 HTTP {}", resp.status()));
    }
    let json: Value = tokio::time::timeout(HTTP_TIMEOUT, resp.json())
        .await
        .map_err(|_| "解析 Apple 播客榜单超时".to_string())?
        .map_err(|e| format!("解析 Apple 播客榜单失败: {e}"))?;
    let results = json
        .pointer("/feed/results")
        .and_then(Value::as_array)
        .ok_or_else(|| "Apple 播客榜单响应格式异常".to_string())?;
    let mut out = Vec::with_capacity(results.len());
    for item in results {
        let Some(id) = item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let title = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let artist = item
            .get("artistName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let genre = item
            .pointer("/genres/0/name")
            .and_then(Value::as_str)
            .unwrap_or("播客")
            .to_string();
        let artwork_url = upscale_podcast_art(item.get("artworkUrl100").and_then(Value::as_str));
        out.push(PodcastShow {
            collection_id: id.to_string(),
            title,
            artist,
            artwork_url,
            feed_url: None,
            genre,
            episode_count: 0,
            storefront: used_sf.clone(),
        });
    }
    Ok(out)
}

fn parse_itunes_show(item: &Value, storefront: &str) -> Option<PodcastShow> {
    let cid = item
        .get("collectionId")
        .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))?;
    let title = item
        .get("collectionName")
        .or_else(|| item.get("trackName"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let artist = item
        .get("artistName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let art = item
        .get("artworkUrl600")
        .or_else(|| item.get("artworkUrl100"))
        .and_then(Value::as_str);
    let feed_url = item
        .get("feedUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let genre = item
        .get("primaryGenreName")
        .and_then(Value::as_str)
        .unwrap_or("播客")
        .to_string();
    let episode_count = item.get("trackCount").and_then(Value::as_u64).unwrap_or(0) as u32;
    Some(PodcastShow {
        collection_id: cid,
        title,
        artist,
        artwork_url: upscale_podcast_art(art),
        feed_url,
        genre,
        episode_count,
        storefront: storefront.to_string(),
    })
}

fn parse_itunes_episode(item: &Value) -> Option<PodcastEpisode> {
    let enc_raw = item.get("episodeUrl").and_then(Value::as_str)?;
    let enclosure_url = validate_enclosure_url(enc_raw).ok()?;
    let cid = item
        .get("collectionId")
        .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
        .unwrap_or_else(|| "search".to_string());
    let track_id = item
        .get("trackId")
        .and_then(|v| v.as_u64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
        .unwrap_or_else(|| fnv1a_64_hex(&enclosure_url));
    let title = item
        .get("trackName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    let show_title = item
        .get("collectionName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let artist = item
        .get("artistName")
        .and_then(Value::as_str)
        .unwrap_or(&show_title)
        .trim()
        .to_string();
    let duration_sec = item
        .get("trackTimeMillis")
        .and_then(Value::as_f64)
        .map(|ms| (ms / 1000.0).max(0.0))
        .unwrap_or(0.0);
    let mime_type = item
        .get("episodeFileExtension")
        .and_then(Value::as_str)
        .map(|ext| format!("audio/{ext}"))
        .unwrap_or_default();
    let art = item
        .get("artworkUrl600")
        .or_else(|| item.get("artworkUrl160"))
        .and_then(Value::as_str);
    let pub_date = item
        .get("releaseDate")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let summary = item
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(PodcastEpisode {
        id: format!("pod:{cid}:{track_id}"),
        collection_id: cid,
        show_title,
        artist,
        title,
        summary,
        enclosure_url,
        mime_type,
        duration_sec,
        pub_date,
        artwork_url: upscale_podcast_art(art),
    })
}

/// Searches Apple Podcasts shows and episodes via the public iTunes Search API.
pub async fn search_podcasts(
    storefront: &str,
    term: &str,
    limit: usize,
) -> Result<(Vec<PodcastShow>, Vec<PodcastEpisode>), String> {
    let q = term.trim();
    if q.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let sf = normalize_storefront(storefront);
    let capped = limit.clamp(1, 50);
    let client = crate::http_client::browser_api();

    let shows_fut = async {
        let resp = tokio::time::timeout(
            HTTP_TIMEOUT,
            client
                .get("https://itunes.apple.com/search")
                .query(&[
                    ("media", "podcast"),
                    ("entity", "podcast"),
                    ("country", sf.as_str()),
                    ("limit", &capped.to_string()),
                    ("term", q),
                ])
                .send(),
        )
        .await
        .map_err(|_| "搜索 Apple 播客节目超时".to_string())?
        .map_err(|e| format!("搜索 Apple 播客节目失败: {e}"))?;
        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("解析 Apple 播客搜索结果失败: {e}"))?;
        let shows = json
            .get("results")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| parse_itunes_show(v, &sf))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok::<_, String>(shows)
    };

    let eps_fut = async {
        let resp = tokio::time::timeout(
            HTTP_TIMEOUT,
            client
                .get("https://itunes.apple.com/search")
                .query(&[
                    ("media", "podcast"),
                    ("entity", "podcastEpisode"),
                    ("country", sf.as_str()),
                    ("limit", &capped.to_string()),
                    ("term", q),
                ])
                .send(),
        )
        .await
        .map_err(|_| "搜索 Apple 播客单集超时".to_string())?
        .map_err(|e| format!("搜索 Apple 播客单集失败: {e}"))?;
        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("解析 Apple 播客单集搜索结果失败: {e}"))?;
        let eps = json
            .get("results")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(parse_itunes_episode).collect::<Vec<_>>())
            .unwrap_or_default();
        Ok::<_, String>(eps)
    };

    let (shows_res, eps_res) = tokio::join!(shows_fut, eps_fut);
    let shows = shows_res?;
    let eps = eps_res.unwrap_or_default();
    Ok((shows, eps))
}

/// Fetches podcast show metadata via iTunes Lookup API and parses all episodes from its RSS 2.0 feed.
pub async fn fetch_podcast_detail(
    collection_id: &str,
    storefront: &str,
) -> Result<(PodcastShow, Vec<PodcastEpisode>), String> {
    let cid = collection_id.trim().trim_start_matches("pod:");
    if cid.is_empty() {
        return Err("播客 ID 无效".to_string());
    }
    let sf = normalize_storefront(storefront);
    let client = crate::http_client::browser_api();
    let resp = tokio::time::timeout(
        HTTP_TIMEOUT,
        client
            .get("https://itunes.apple.com/lookup")
            .query(&[("id", cid), ("entity", "podcast"), ("country", sf.as_str())])
            .send(),
    )
    .await
    .map_err(|_| "获取播客详情超时".to_string())?
    .map_err(|e| format!("获取播客详情失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("iTunes Lookup 返回 HTTP {}", resp.status()));
    }
    let json: Value = tokio::time::timeout(HTTP_TIMEOUT, resp.json())
        .await
        .map_err(|_| "解析播客详情超时".to_string())?
        .map_err(|e| format!("解析播客详情失败: {e}"))?;
    let first = json
        .pointer("/results/0")
        .ok_or_else(|| "未找到该播客节目".to_string())?;
    let show = parse_itunes_show(first, &sf)
        .ok_or_else(|| "播客信息格式无效".to_string())?;
    let feed_url = show
        .feed_url
        .clone()
        .ok_or_else(|| "该播客未提供 RSS 订阅源".to_string())?;
    let valid_feed = validate_enclosure_url(&feed_url)?;

    let rss_resp = tokio::time::timeout(HTTP_TIMEOUT, client.get(&valid_feed).send())
        .await
        .map_err(|_| "拉取播客 RSS 订阅源超时".to_string())?
        .map_err(|e| format!("拉取播客 RSS 订阅源失败: {e}"))?;
    if !rss_resp.status().is_success() {
        return Err(format!("播客 RSS 返回 HTTP {}", rss_resp.status()));
    }
    let xml = tokio::time::timeout(HTTP_TIMEOUT, rss_resp.text())
        .await
        .map_err(|_| "读取播客 RSS 内容超时".to_string())?
        .map_err(|e| format!("读取播客 RSS 内容失败: {e}"))?;
    Ok(parse_rss_feed(&xml, &show))
}

fn subscriptions_path() -> PathBuf {
    crate::paths::am_import_root_dir().join(SUBS_FILENAME)
}

pub fn load_podcast_subscriptions_at(path: &Path) -> Vec<PodcastShow> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<PodcastShow>>(&raw).unwrap_or_default()
}

pub fn save_podcast_subscriptions_at(path: &Path, subs: &[PodcastShow]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建订阅目录失败: {e}"))?;
    }
    let json = serde_json::to_string_pretty(subs).map_err(|e| format!("序列化订阅列表失败: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入播客订阅失败: {e}"))?;
    let _ = fs::OpenOptions::new().write(true).open(&tmp).and_then(|f| f.sync_all());
    fs::rename(&tmp, path).map_err(|e| format!("替换播客订阅文件失败: {e}"))?;
    Ok(())
}

static SUBS_CACHE: once_cell::sync::Lazy<std::sync::RwLock<Option<(PathBuf, Vec<PodcastShow>)>>> =
    once_cell::sync::Lazy::new(|| std::sync::RwLock::new(None));

pub fn load_podcast_subscriptions() -> Vec<PodcastShow> {
    let path = subscriptions_path();
    if let Ok(guard) = SUBS_CACHE.read() {
        if let Some((cached_path, ref subs)) = &*guard {
            if *cached_path == path {
                return subs.clone();
            }
        }
    }
    let loaded = load_podcast_subscriptions_at(&path);
    if let Ok(mut guard) = SUBS_CACHE.write() {
        *guard = Some((path, loaded.clone()));
    }
    loaded
}

pub fn save_podcast_subscriptions(subs: &[PodcastShow]) -> Result<(), String> {
    let path = subscriptions_path();
    save_podcast_subscriptions_at(&path, subs)?;
    if let Ok(mut guard) = SUBS_CACHE.write() {
        *guard = Some((path, subs.to_vec()));
    }
    Ok(())
}

pub fn is_podcast_subscribed(collection_id: &str) -> bool {
    let cid = collection_id.trim().trim_start_matches("pod:");
    load_podcast_subscriptions()
        .iter()
        .any(|s| s.collection_id == cid)
}

/// Toggles a show subscription atomically; returns `(is_now_subscribed, updated_list)`.
pub fn toggle_podcast_subscription(show: PodcastShow) -> Result<(bool, Vec<PodcastShow>), String> {
    let mut subs = load_podcast_subscriptions();
    let is_now_subscribed = if let Some(pos) = subs
        .iter()
        .position(|s| s.collection_id == show.collection_id)
    {
        subs.remove(pos);
        false
    } else {
        subs.insert(0, show);
        true
    };
    save_podcast_subscriptions(&subs)?;
    Ok((is_now_subscribed, subs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd">
  <channel>
    <title><![CDATA[Tech & Sound]]></title>
    <itunes:author>AM Studio</itunes:author>
    <itunes:image href="https://example.com/show.jpg"/>
    <item>
      <title><![CDATA[Ep. 1: Hello &amp; World]]></title>
      <guid>ep-guid-001</guid>
      <pubDate>Mon, 30 Dec 2026 08:00:00 GMT</pubDate>
      <itunes:duration>01:02:03</itunes:duration>
      <itunes:image href="https://example.com/ep1.png"/>
      <description><![CDATA[<p>Show <b>notes</b> here.</p>]]></description>
      <enclosure url="https://cdn.example.com/audio/ep1.m4a?sig=1&amp;v=2" length="123456" type="audio/x-m4a"/>
    </item>
    <item>
      <title>Ep. 2: Raw Seconds</title>
      <guid>ep-guid-002</guid>
      <itunes:duration>425</itunes:duration>
      <enclosure url="https://cdn.example.com/audio/ep2.mp3" type="audio/mpeg"/>
    </item>
    <item>
      <title>Invalid javascript enclosure</title>
      <enclosure url="javascript:alert(1)" type="audio/mpeg"/>
    </item>
  </channel>
</rss>"#;

    #[test]
    fn rss_parser_handles_cdata_entities_durations_images_and_validates_urls() {
        let fallback = PodcastShow {
            collection_id: "12345".to_string(),
            storefront: "us".to_string(),
            ..Default::default()
        };
        let (show, eps) = parse_rss_feed(SAMPLE_RSS, &fallback);
        assert_eq!(show.title, "Tech & Sound");
        assert_eq!(show.artist, "AM Studio");
        assert_eq!(show.artwork_url.as_deref(), Some("https://example.com/show.jpg"));
        assert_eq!(eps.len(), 2, "invalid javascript: enclosure must be skipped");

        assert_eq!(eps[0].title, "Ep. 1: Hello &amp; World");
        assert_eq!(
            eps[0].enclosure_url,
            "https://cdn.example.com/audio/ep1.m4a?sig=1&v=2"
        );
        assert!((eps[0].duration_sec - 3723.0).abs() < 1e-6);
        assert_eq!(eps[0].artwork_url.as_deref(), Some("https://example.com/ep1.png"));
        assert_eq!(eps[0].summary, "Show notes here.");

        assert!((eps[1].duration_sec - 425.0).abs() < 1e-6);
        assert_eq!(eps[1].artwork_url.as_deref(), Some("https://example.com/show.jpg"));

        let tr = eps[0].to_agent_track();
        assert!(tr.id.starts_with("pod:12345:"));
        assert_eq!(tr.kind.as_deref(), Some("podcast-episode"));
        assert_eq!(
            tr.catalog_id.as_deref(),
            Some("https://cdn.example.com/audio/ep1.m4a?sig=1&v=2")
        );
        let stream = resolve_episode_stream(&eps[0].enclosure_url, &eps[0].mime_type).unwrap();
        assert_eq!(stream.file_ext, "m4a");
    }

    #[test]
    fn url_validation_and_duration_parsing() {
        assert!(validate_enclosure_url("https://cdn.example.com/a.mp3").is_ok());
        assert!(validate_enclosure_url("http://cdn.example.com/a.m4a").is_ok());
        assert!(validate_enclosure_url("file:///c:/a.mp3").is_err());
        assert!(validate_enclosure_url("ftp://example.com/a.mp3").is_err());
        assert!(validate_enclosure_url("https://notahost/a.mp3").is_err());

        assert!((parse_itunes_duration("05:30") - 330.0).abs() < 1e-6);
        assert!((parse_itunes_duration("01:10:05") - 4205.0).abs() < 1e-6);
        assert!((parse_itunes_duration("90") - 90.0).abs() < 1e-6);
        assert_eq!(parse_itunes_duration("bad"), 0.0);
    }

    fn toggle_in_list(subs: &mut Vec<PodcastShow>, show: PodcastShow) -> bool {
        if let Some(pos) = subs
            .iter()
            .position(|s| s.collection_id == show.collection_id)
        {
            subs.remove(pos);
            false
        } else {
            subs.insert(0, show);
            true
        }
    }

    #[test]
    fn subscriptions_persist_atomically_and_toggle() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "amlight_podcast_subs_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let path = dir.join(SUBS_FILENAME);
        let show = PodcastShow {
            collection_id: "998877".to_string(),
            title: "Demo Cast".to_string(),
            artist: "Host".to_string(),
            ..Default::default()
        };
        let mut subs = load_podcast_subscriptions_at(&path);
        assert!(subs.is_empty());

        assert!(toggle_in_list(&mut subs, show.clone()));
        save_podcast_subscriptions_at(&path, &subs).unwrap();
        let reloaded = load_podcast_subscriptions_at(&path);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].collection_id, "998877");

        let mut subs2 = reloaded;
        assert!(!toggle_in_list(&mut subs2, show));
        save_podcast_subscriptions_at(&path, &subs2).unwrap();
        assert!(load_podcast_subscriptions_at(&path).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
