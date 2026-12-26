use super::*;

// ============================================================================
// Playlist Pagination Engine (5,000 Tracks, Deduped & Loop-Guarded)
// ============================================================================

#[derive(Clone, Debug, Default)]
pub struct QqPlaylistPage {
    pub tracks: Vec<AgentTrackInput>,
    pub total_song_num: Option<usize>,
    pub raw_count: usize,
}

pub(super) fn extract_positive_usize(v: &Value) -> Option<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| {
            v.as_i64()
                .filter(|&n| n > 0)
                .and_then(|n| usize::try_from(n).ok())
        })
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<usize>().ok()))
        .filter(|&n| n > 0)
}

/// Parses one `uniform_get_Dissinfo` / `CgiGetDiss` JSON response page
/// (never stamping the playlist cover onto individual tracks).
pub fn parse_qq_playlist_page(json: &Value) -> QqPlaylistPage {
    let data = json.pointer("/pl/data").unwrap_or(json);
    let total_song_num = data
        .get("total_song_num")
        .and_then(extract_positive_usize)
        .or_else(|| {
            data.pointer("/dirinfo/songnum")
                .and_then(extract_positive_usize)
        })
        .or_else(|| data.get("songnum").and_then(extract_positive_usize));
    let songlist = data.get("songlist").and_then(Value::as_array);
    let raw_count = songlist.map(|a| a.len()).unwrap_or(0);
    let tracks = songlist
        .map(|arr| {
            arr.iter()
                .filter_map(|v| parse_qq_song_modern(v, None))
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

pub(super) fn qq_page_fingerprint(tracks: &[AgentTrackInput]) -> Option<(usize, String, String)> {
    let first = tracks.first()?;
    let last = tracks.last()?;
    Some((tracks.len(), first.id.clone(), last.id.clone()))
}

const QQ_PAGE_READ_AHEAD: usize = 4;

/// Reads track pages ahead in small concurrent batches while the caller still consumes them in
/// order, so its termination rules do not change. Without a known total it reads one at a time.
struct QqPageReadAhead<F> {
    fetcher: F,
    /// Raw length of the last page, i.e. the offset step the server actually uses.
    step: usize,
    ready: HashMap<usize, Result<QqPlaylistPage, String>>,
}

impl<F, Fut> QqPageReadAhead<F>
where
    F: Fn(usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    /// The page at `offset`; `end` is the exclusive bound of offsets worth reading ahead.
    async fn page_at(
        &mut self,
        offset: usize,
        end: Option<usize>,
    ) -> Result<QqPlaylistPage, String> {
        if let Some(page) = self.ready.remove(&offset) {
            return self.or_again(offset, page).await;
        }
        let mut offsets = vec![offset];
        if let Some(end) = end {
            offsets.extend(
                (1..QQ_PAGE_READ_AHEAD)
                    .map(|i| offset.saturating_add(i * self.step))
                    .take_while(|&o| o < end),
            );
        }
        let pages =
            crate::http_client::join_ordered(offsets.iter().map(|&o| (self.fetcher)(o))).await;
        self.ready = offsets.into_iter().zip(pages).collect();
        let page = self.ready.remove(&offset).unwrap_or_else(|| Ok(QqPlaylistPage::default()));
        self.or_again(offset, page).await
    }

    /// A page that failed is asked for once more: without it the list ends there.
    async fn or_again(
        &self,
        offset: usize,
        page: Result<QqPlaylistPage, String>,
    ) -> Result<QqPlaylistPage, String> {
        if page.is_ok() {
            return page;
        }
        let page = (self.fetcher)(offset).await;
        if let Err(e) = &page {
            crate::logger::warn("qq", &format!("第 {} 首之后的歌曲未能载入：{e}", offset));
        }
        page
    }
}

/// Decoupled QQ Music playlist pagination engine over `song_begin` offsets up to `max_tracks`
/// (5,000 in production), deduplicating by track ID and guarding against empty/repeated pages.
pub async fn paginate_qq_playlist_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    page_size: usize,
    max_tracks: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize, usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 {
        return Vec::new();
    }
    let step_size = page_size.max(1);
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let initial_cap = total_hint
        .unwrap_or(first_page.tracks.len())
        .min(max_tracks);
    let mut out = Vec::with_capacity(initial_cap);
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(initial_cap);
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }

    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut song_begin = first_raw_len;
    if total_hint.is_some_and(|t| song_begin >= t) {
        return out;
    }
    if total_hint.is_none() && first_raw_len < step_size {
        return out;
    }

    let max_extra_pages = max_tracks.saturating_add(16);
    let mut pages_fetched = 0usize;
    let mut pages = QqPageReadAhead {
        fetcher: |begin| fetcher(begin, step_size),
        step: first_raw_len,
        ready: HashMap::new(),
    };

    while out.len() < max_tracks && pages_fetched < max_extra_pages {
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        pages_fetched += 1;
        let end = total_hint.map(|t| t.min(max_tracks));
        let page = match pages.page_at(song_begin, end).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 || page.tracks.is_empty() {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        let mut added = 0usize;
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
                added += 1;
            }
        }
        if added == 0 {
            break;
        }
        song_begin = song_begin.saturating_add(raw_len);
        pages.step = raw_len;
        if total_hint.is_some_and(|t| song_begin >= t) {
            break;
        }
        if total_hint.is_none() && raw_len < step_size {
            break;
        }
    }

    out
}

pub(super) fn parse_qq_toplist_page(resp: &Value) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/top/data/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/top/data/songInfoList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| a.iter().filter_map(|v| parse_qq_song_modern(v, None)).collect())
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

pub(super) fn parse_qq_album_page(resp: &Value, fallback_art: Option<&str>) -> QqPlaylistPage {
    let total_song_num = resp
        .pointer("/songs/data/totalNum")
        .and_then(extract_positive_usize);
    let arr = resp
        .pointer("/songs/data/songList")
        .and_then(Value::as_array);
    let raw_count = arr.map(|a| a.len()).unwrap_or(0);
    let tracks = arr
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let s = v.get("songInfo").unwrap_or(v);
                    parse_qq_song_modern(s, fallback_art)
                })
                .collect()
        })
        .unwrap_or_default();
    QqPlaylistPage {
        tracks,
        total_song_num,
        raw_count,
    }
}

/// Offset-based paginator for QQ toplist & album endpoints: always advances `offset += raw_len`
/// (never `added`), and stops only on `raw_len == 0`, `offset >= total`, repeated page
/// fingerprint, `out.len() >= max_tracks`, or `max_pages` reached (never on `added < page_size`).
pub(super) async fn paginate_qq_offset_pages_with_fetcher<F, Fut>(
    first_page: QqPlaylistPage,
    max_tracks: usize,
    max_pages: usize,
    fetcher: F,
) -> Vec<AgentTrackInput>
where
    F: Fn(usize) -> Fut,
    Fut: std::future::Future<Output = Result<QqPlaylistPage, String>>,
{
    if max_tracks == 0 || max_pages == 0 {
        return Vec::new();
    }
    let mut total_hint = first_page.total_song_num.filter(|&n| n > 0);
    let mut out: Vec<AgentTrackInput> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_page_fps: HashSet<(usize, String, String)> = HashSet::new();

    if let Some(fp) = qq_page_fingerprint(&first_page.tracks) {
        seen_page_fps.insert(fp);
    }
    let first_raw_len = first_page.raw_count.max(first_page.tracks.len());
    for tr in first_page.tracks {
        if out.len() >= max_tracks {
            break;
        }
        if seen_ids.insert(tr.id.clone()) {
            out.push(tr);
        }
    }
    if first_raw_len == 0 || out.len() >= max_tracks {
        return out;
    }

    let mut offset = first_raw_len;
    if total_hint.is_some_and(|t| offset >= t) {
        return out;
    }

    let mut pages_fetched = 1usize;
    let mut pages = QqPageReadAhead {
        fetcher,
        step: first_raw_len,
        ready: HashMap::new(),
    };
    while out.len() < max_tracks && pages_fetched < max_pages {
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
        pages_fetched += 1;
        let end = total_hint.map(|t| {
            t.min(max_tracks)
                .min(offset.saturating_add((max_pages - pages_fetched + 1).saturating_mul(pages.step)))
        });
        let page = match pages.page_at(offset, end).await {
            Ok(p) => p,
            Err(_) => break,
        };
        if total_hint.is_none() {
            if let Some(t) = page.total_song_num.filter(|&n| n > 0) {
                total_hint = Some(t);
            }
        }
        let raw_len = page.raw_count.max(page.tracks.len());
        if raw_len == 0 {
            break;
        }
        if let Some(fp) = qq_page_fingerprint(&page.tracks) {
            if !seen_page_fps.insert(fp) {
                break;
            }
        }
        for tr in page.tracks {
            if out.len() >= max_tracks {
                break;
            }
            if seen_ids.insert(tr.id.clone()) {
                out.push(tr);
            }
        }
        offset = offset.saturating_add(raw_len);
        pages.step = raw_len;
        if total_hint.is_some_and(|t| offset >= t) {
            break;
        }
    }

    out
}

// ============================================================================
// Single Song Detail, Artist Discography Categorization & Container Details
// ============================================================================

/// Fetches full metadata for a single QQ Music song (`music.pf_song_detail_svr.get_song_detail_yqq`).
pub async fn fetch_song_detail(
    raw_song_mid: &str,
    cookie: Option<&str>,
) -> Result<QQSongMeta, String> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return Err("无效的 QQ 音乐歌曲 ID".to_string());
    }
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({"song_id": mid.parse::<u64>().unwrap_or(0)})
    } else {
        json!({"song_mid": mid})
    };
    let payload = json!({
        "detail": {
            "module": "music.pf_song_detail_svr",
            "method": "get_song_detail_yqq",
            "param": param
        }
    });
    let web_comm = json!({"ct": 24, "cv": 0});
    let json = qq_musicu_with_comm(payload, cookie, Some(web_comm)).await?;
    let ti = json
        .pointer("/detail/data/track_info")
        .ok_or_else(|| "QQ 音乐歌曲详情响应为空".to_string())?;
    let track = parse_qq_song_modern(ti, None)
        .ok_or_else(|| "解析 QQ 音乐歌曲详情失败".to_string())?;

    let song_id = ti.get("id").and_then(json_u64).unwrap_or(0);
    let song_type = ti.get("type").and_then(Value::as_i64).unwrap_or(0);
    let media_mid = ti
        .pointer("/file/media_mid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| track.catalog_id.clone())
        .unwrap_or_else(|| strip_qq_id(&track.id));
    let album_mid = ti
        .pointer("/album/mid")
        .or_else(|| ti.pointer("/album/pmid"))
        .and_then(Value::as_str)
        .map(|s| s.split('_').next().unwrap_or(s).trim().to_string())
        .unwrap_or_default();
    let singer_mids = ti
        .get("singer")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| s.get("mid").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let is_vip = ti
        .pointer("/pay/pay_play")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        == 1;
    let has_master = ti
        .pointer("/file/size_new")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().take(2).any(|x| json_u64(x).unwrap_or(0) > 0));
    let has_hires =
        ti.pointer("/file/size_hires").and_then(json_u64).unwrap_or(0) > 0 || has_master;
    let has_flac = ti.pointer("/file/size_flac").and_then(json_u64).unwrap_or(0) > 0;
    let has_320 = ti
        .pointer("/file/size_320mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;
    let has_128 = ti
        .pointer("/file/size_128mp3")
        .and_then(json_u64)
        .unwrap_or(0)
        > 0;

    let info = json.pointer("/detail/data/info").unwrap_or(&Value::Null);
    let extract_info_text = |key: &str| -> String {
        info.pointer(&format!("/{key}/content/0/value"))
            .and_then(Value::as_str)
            .map(strip_html_em_tags)
            .unwrap_or_default()
    };

    Ok(QQSongMeta {
        track,
        song_id,
        song_type,
        media_mid,
        album_mid,
        singer_mids,
        is_vip,
        has_hires,
        has_flac,
        has_320,
        has_128,
        publish_date: extract_info_text("pub_time"),
        genre: extract_info_text("genre"),
        company: extract_info_text("company"),
    })
}

/// Categorizes QQ artist albums into discography sections (`full-albums`, `singles-eps`,
/// `live-albums`, `compilations`) matching AM-Light's tabbed artist detail view.
pub fn categorize_qq_artist_releases(
    albums: &[(QQCard, String)],
) -> Vec<PlatformReleaseSection> {
    let mut full_albums = Vec::new();
    let mut singles_eps = Vec::new();
    let mut live_albums = Vec::new();
    let mut compilations = Vec::new();

    for (card, raw_type) in albums {
        let tl = raw_type.trim().to_ascii_lowercase();
        let tags = edition_tag_mask(&card.title);
        let pcard = card.clone().into_platform_card();

        if tl.contains("live")
            || raw_type.contains("现场")
            || raw_type.contains("演唱会")
            || (tags & (EDITION_TAG_LIVE | EDITION_TAG_CONCERT)) != 0
        {
            live_albums.push(pcard);
        } else if tl.contains("single")
            || tl.contains("ep")
            || raw_type.contains("单曲")
            || (tags & (EDITION_TAG_EP | EDITION_TAG_SINGLE)) != 0
        {
            singles_eps.push(pcard);
        } else if tl.contains("compilation")
            || tl.contains("ost")
            || tl.contains("soundtrack")
            || raw_type.contains("精选")
            || raw_type.contains("合辑")
            || raw_type.contains("原声")
            || (tags & (EDITION_TAG_OST | EDITION_TAG_SOUNDTRACK)) != 0
        {
            compilations.push(pcard);
        } else {
            full_albums.push(pcard);
        }
    }

    let mut sections = Vec::new();
    if !full_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "full-albums".to_string(),
            title: "录音室专辑".to_string(),
            items: full_albums,
        });
    }
    if !singles_eps.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "singles-eps".to_string(),
            title: "单曲与 EP".to_string(),
            items: singles_eps,
        });
    }
    if !live_albums.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "live-albums".to_string(),
            title: "现场专辑".to_string(),
            items: live_albums,
        });
    }
    if !compilations.is_empty() {
        sections.push(PlatformReleaseSection {
            key: "compilations".to_string(),
            title: "原声与合辑".to_string(),
            items: compilations,
        });
    }
    sections
}

pub(super) fn parse_artist_album_entries(arr: &[Value], fallback_sub: &str) -> Vec<(QQCard, String)> {
    let mut out = Vec::new();
    for a in arr {
        let amid = a
            .get("albumMid")
            .or_else(|| a.get("album_mid"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if amid.is_empty() {
            continue;
        }
        let aname = strip_html_em_tags(
            a.get("albumName")
                .or_else(|| a.get("album_name"))
                .and_then(Value::as_str)
                .unwrap_or("未知专辑"),
        );
        let pdate = a
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_sub);
        let alb_type = a
            .get("albumType")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let sub = if !alb_type.is_empty() && pdate != fallback_sub {
            format!("{pdate} · {alb_type}")
        } else {
            pdate.to_string()
        };
        let pmid = a.get("pmid").and_then(Value::as_str);
        let art = qq_album_cover(amid).or_else(|| pmid.and_then(qq_album_cover));
        out.push((
            QQCard {
                id: amid.to_string(),
                kind: "qq-album".to_string(),
                title: aname,
                subtitle: sub,
                description: String::new(),
                artwork_url: art,
                badge: (!alb_type.is_empty()).then(|| alb_type.clone()),
                ..Default::default()
            },
            alb_type,
        ));
    }
    out
}

pub(super) async fn fetch_toplist_detail(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Supports `"26"` or `"26@2026_12"` for historical period lookup
    let (raw_top_id, period_opt) = match id.split_once('@') {
        Some((tid_s, per)) => (tid_s.trim(), Some(per.trim()).filter(|s| !s.is_empty())),
        None => (id.trim(), None),
    };
    let top_id = raw_top_id.parse::<i64>().unwrap_or(26);
    let page_size = 100usize;
    let build_param = |offset: usize| {
        let mut p = json!({
            "topId": top_id,
            "offset": offset,
            "num": page_size
        });
        if let Some(per) = period_opt {
            p["period"] = Value::String(per.to_string());
        }
        json!({
            "top": {
                "module": "musicToplist.ToplistInfoServer",
                "method": "GetDetail",
                "param": p
            }
        })
    };

    let json = qq_musicu(build_param(0), cookie).await?;
    let meta = json.pointer("/top/data/data").unwrap_or(&Value::Null);
    let title = strip_html_em_tags(
        meta.get("title").and_then(Value::as_str).unwrap_or(title_hint),
    );
    let period = meta.get("period").and_then(Value::as_str).unwrap_or("");
    let update_tips = meta
        .get("updateTips")
        .or_else(|| meta.get("titleDetail"))
        .and_then(Value::as_str)
        .unwrap_or("QQ 音乐巅峰榜");
    let total_num = meta
        .get("totalNum")
        .and_then(extract_positive_usize)
        .unwrap_or(0);
    let listen_num = meta.get("listenNum").and_then(json_u64).filter(|&n| n > 0);
    let description = strip_html_em_tags(
        meta.get("intro").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = meta
        .get("frontPicUrl")
        .or_else(|| meta.get("headPicUrl"))
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());

    let first_page = parse_qq_toplist_page(&json);
    let tracks = paginate_qq_offset_pages_with_fetcher(
        first_page,
        QQ_TOPLIST_MAX_TRACKS,
        16,
        |offset| {
            let payload = build_param(offset);
            async move {
                let next_j = qq_musicu(payload, cookie).await?;
                Ok(parse_qq_toplist_page(&next_j))
            }
        },
    )
    .await;

    let mut sub_parts = vec![update_tips.to_string()];
    if !period.is_empty() && !update_tips.contains(period) {
        sub_parts.push(period.to_string());
    }
    if let Some(cnt) = listen_num {
        sub_parts.push(format!("{}次播放", format_compact_count(cnt)));
    }
    sub_parts.push(format!("{} 首", tracks.len()));

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-toplist".to_string(),
        title,
        subtitle: sub_parts.join(" · "),
        description,
        artwork_url,
        total_track_count: Some(total_num.max(tracks.len())),
        tracks,
        ..Default::default()
    })
}

pub(super) async fn fetch_playlist_detail_by_id(
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    // Paginate `uniform_get_Dissinfo` up to 5,000 tracks with automatic fallback to
    // `music.srfDissInfo.DissInfo.CgiGetDiss` if empty.
    let disstid = id.parse::<u64>().unwrap_or(0);
    let payload = json!({
        "pl": {
            "module": "music.srfDissInfo.aiDissInfo",
            "method": "uniform_get_Dissinfo",
            "param": {
                "disstid": disstid,
                "userinfo": 1,
                "tag": 1,
                "song_begin": 0,
                "song_num": QQ_PLAYLIST_PAGE_SIZE
            }
        }
    });
    let mut json = qq_musicu(payload, cookie).await?;
    let mut use_cgi_get_diss = false;
    let mut first_page = parse_qq_playlist_page(&json);

    if first_page.tracks.is_empty() && disstid > 0 {
        let fb_payload = json!({
            "pl": {
                "module": "music.srfDissInfo.DissInfo",
                "method": "CgiGetDiss",
                "param": {
                    "disstid": disstid,
                    "dirid": 0,
                    "tag": true,
                    "song_begin": 0,
                    "song_num": QQ_PLAYLIST_PAGE_SIZE,
                    "userinfo": true,
                    "orderlist": true
                }
            }
        });
        if let Ok(fb_json) = qq_musicu(fb_payload, cookie).await {
            let fb_page = parse_qq_playlist_page(&fb_json);
            if !fb_page.tracks.is_empty() {
                json = fb_json;
                first_page = fb_page;
                use_cgi_get_diss = true;
            }
        }
    }

    let dir = json.pointer("/pl/data/dirinfo").unwrap_or(&Value::Null);
    let title = decode_html_entities(
        dir.get("title")
            .and_then(Value::as_str)
            .unwrap_or(title_hint),
    );
    let creator = dir
        .pointer("/creator/nick")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("QQ 音乐歌单")
        .to_string();
    let description = strip_html_em_tags(
        dir.get("desc").and_then(Value::as_str).unwrap_or_default(),
    );
    let artwork_url = dir
        .get("picurl")
        .and_then(Value::as_str)
        .map(upgrade_https)
        .filter(|s| !s.is_empty());
    let visit_num = dir.get("visitnum").and_then(json_u64).filter(|&n| n > 0);
    let extra_tags: Vec<String> = dir
        .get("tag")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let total_hint = first_page.total_song_num;
    let cookie_owned = cookie.map(str::to_string);
    let tracks = paginate_qq_playlist_pages_with_fetcher(
        first_page,
        QQ_PLAYLIST_PAGE_SIZE,
        QQ_PLAYLIST_MAX_TRACKS,
        move |song_begin, song_num| {
            let ck = cookie_owned.clone();
            async move {
                let page_payload = if use_cgi_get_diss {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.DissInfo",
                            "method": "CgiGetDiss",
                            "param": {
                                "disstid": disstid,
                                "dirid": 0,
                                "tag": false,
                                "song_begin": song_begin,
                                "song_num": song_num,
                                "userinfo": false,
                                "orderlist": true
                            }
                        }
                    })
                } else {
                    json!({
                        "pl": {
                            "module": "music.srfDissInfo.aiDissInfo",
                            "method": "uniform_get_Dissinfo",
                            "param": {
                                "disstid": disstid,
                                "userinfo": 0,
                                "tag": 0,
                                "song_begin": song_begin,
                                "song_num": song_num
                            }
                        }
                    })
                };
                let page_json = match qq_musicu(page_payload.clone(), ck.as_deref()).await {
                    Ok(v) => v,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        qq_musicu(page_payload, ck.as_deref()).await?
                    }
                };
                Ok(parse_qq_playlist_page(&page_json))
            }
        },
    )
    .await;

    let sub = match visit_num {
        Some(v) => format!(
            "{creator} · {} 首歌曲 · {}次播放",
            tracks.len(),
            format_compact_count(v)
        ),
        None => format!("{creator} · {} 首歌曲", tracks.len()),
    };

    Ok(QQDetail {
        id: id.to_string(),
        kind: "qq-playlist".to_string(),
        title,
        subtitle: sub,
        description,
        artwork_url,
        total_track_count: total_hint.or(Some(tracks.len())),
        tracks,
        creator_name: Some(creator),
        extra_tags,
        ..Default::default()
    })
}

pub async fn fetch_container_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<QQDetail, String> {
    if kind == "qq-daily" {
        return fetch_daily_30(cookie).await;
    }

    if kind == "qq-liked" {
        return match cookie.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ck) => fetch_liked_songs(ck).await,
            None => Err("查看「我喜欢」需要登录 QQ 音乐账号（请在设置粘贴 Cookie）".to_string()),
        };
    }

    if kind == "qq-radar" {
        let tracks = fetch_guess_radar_tracks(cookie, 3).await?;
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "99".to_string(),
            kind: "qq-radar".to_string(),
            title: if title_hint.is_empty() {
                "猜你喜欢 · 无限电台".to_string()
            } else {
                title_hint.to_string()
            },
            subtitle: format!("QQ 音乐个性雷达 · {cnt} 首推荐"),
            description: "根据你的听歌偏好持续为你发现相似曲目".to_string(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-recent" {
        let hist = fetch_recent_plays(cookie, 100).await?;
        let tracks: Vec<AgentTrackInput> = hist
            .recent_tracks
            .into_iter()
            .map(|e| e.track)
            .collect();
        let art = tracks.first().and_then(|t| t.artwork_url.clone());
        let cnt = tracks.len();
        return Ok(QQDetail {
            id: "recent".to_string(),
            kind: "qq-recent".to_string(),
            title: "最近播放 (QQ音乐)".to_string(),
            subtitle: format!("QQ 音乐云端播放历史 · {cnt} 首"),
            description: hist.note.unwrap_or_default(),
            artwork_url: art,
            tracks,
            total_track_count: Some(cnt),
            ..Default::default()
        });
    }

    if kind == "qq-toplist" {
        return fetch_toplist_detail(id, title_hint, cookie).await;
    }

    if kind == "qq-album" {
        let alb_page_size = 100usize;
        let payload = json!({
            "info": {
                "module": "music.musichallAlbum.AlbumInfoServer",
                "method": "GetAlbumDetail",
                "param": {"albumMid": id}
            },
            "songs": {
                "module": "music.musichallAlbum.AlbumSongList",
                "method": "GetAlbumSongList",
                "param": {"albumMid": id, "begin": 0, "num": alb_page_size}
            }
        });
        let json = qq_musicu(payload, cookie).await?;
        let basic = json.pointer("/info/data/basicInfo").unwrap_or(&Value::Null);
        let title = strip_html_em_tags(
            basic
                .get("albumName")
                .and_then(Value::as_str)
                .unwrap_or(title_hint),
        );
        let singers_arr = json
            .pointer("/info/data/singer/singerList")
            .and_then(Value::as_array);
        let singer = singers_arr
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("name").and_then(Value::as_str))
                    .map(strip_html_em_tags)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "QQ 音乐专辑".to_string());
        let first_singer_mid = singers_arr
            .and_then(|arr| arr.first())
            .and_then(|s| s.get("mid").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let pub_date = basic
            .get("publishDate")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let company = json
            .pointer("/info/data/company/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut sub_parts = vec![singer.clone()];
        if let Some(d) = pub_date {
            sub_parts.push(d.to_string());
        }
        if let Some(c) = company {
            sub_parts.push(c.to_string());
        }

        let mut extra_tags = Vec::new();
        for key in ["albumType", "language", "genre"] {
            if let Some(val) = basic
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !extra_tags.iter().any(|t| t == val) {
                    extra_tags.push(val.to_string());
                }
            }
        }

        let description = decode_html_entities(
            basic
                .get("desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let artwork_url = basic
            .get("pmid")
            .and_then(Value::as_str)
            .and_then(qq_album_cover)
            .or_else(|| qq_album_cover(id));

        let total_num = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(0);

        let first_page = parse_qq_album_page(&json, artwork_url.as_deref());
        let alb_art = artwork_url.clone();
        let tracks = paginate_qq_offset_pages_with_fetcher(
            first_page,
            QQ_ALBUM_MAX_TRACKS,
            24,
            |begin| {
                let page_payload = json!({
                    "songs": {
                        "module": "music.musichallAlbum.AlbumSongList",
                        "method": "GetAlbumSongList",
                        "param": {"albumMid": id, "begin": begin, "num": alb_page_size}
                    }
                });
                let art_ref = alb_art.clone();
                async move {
                    let next_j = qq_musicu(page_payload, cookie).await?;
                    Ok(parse_qq_album_page(&next_j, art_ref.as_deref()))
                }
            },
        )
        .await;

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title,
            subtitle: sub_parts.join(" · "),
            description,
            artwork_url,
            total_track_count: Some(total_num.max(tracks.len())),
            tracks,
            creator_name: Some(singer),
            creator_id: first_singer_mid,
            extra_tags,
            ..Default::default()
        });
    }

    if kind == "qq-artist" {
        // Single 1-RTT batch for header, bio, hot songs, latest songs, discography, and similar artists!
        let payload = json!({
            "header": {
                "module": "music.UnifiedHomepage.UnifiedHomepageSrv",
                "method": "GetHomepageHeader",
                "param": {"SingerMid": id}
            },
            "desc": {
                "module": "music.musichallSinger.SingerInfoInter",
                "method": "GetSingerDetail",
                "param": {
                    "singer_mids": [id],
                    "group_singer": 1,
                    "wiki_singer": 1,
                    "ex_singer": 1,
                    "pic": 1
                }
            },
            "songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 50, "order": 1}
            },
            "new_songs": {
                "module": "musichall.song_list_server",
                "method": "GetSingerSongList",
                "param": {"singerMid": id, "begin": 0, "num": 20, "order": 2}
            },
            "albums": {
                "module": "music.musichallAlbum.AlbumListServer",
                "method": "GetAlbumList",
                "param": {"singerMid": id, "begin": 0, "num": 60, "order": 0}
            },
            "similar": {
                "module": "music.SimilarSingerSvr",
                "method": "GetSimilarSingerList",
                "param": {"singerMid": id, "number": 12}
            }
        });
        let json = qq_musicu(payload, cookie).await?;

        let hdr_base = json
            .pointer("/header/data/Info/BaseInfo")
            .unwrap_or(&Value::Null);
        let desc_node = json
            .pointer("/desc/data/singer_list/0")
            .unwrap_or(&Value::Null);
        let real_name = hdr_base
            .get("Name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                desc_node
                    .pointer("/basic_info/name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or(title_hint)
            .to_string();

        let artwork_url = qq_artist_avatar(
            id,
            hdr_base
                .get("Avatar")
                .and_then(Value::as_str)
                .or_else(|| hdr_base.get("BackgroundImage").and_then(Value::as_str)),
        );

        let description = decode_html_entities(
            desc_node
                .pointer("/ex_info/desc")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );

        let mut tracks: Vec<AgentTrackInput> = Vec::new();
        let mut seen_tracks: HashSet<String> = HashSet::new();
        if let Some(arr) = json
            .pointer("/songs/data/songList")
            .and_then(Value::as_array)
        {
            for v in arr {
                let s = v.get("songInfo").unwrap_or(v);
                if let Some(tr) = parse_qq_song_modern(s, None) {
                    if seen_tracks.insert(tr.id.clone()) {
                        tracks.push(tr);
                    }
                }
            }
        }
        // Append deduped newest tracks if hot list was short
        if tracks.len() < 30 {
            if let Some(arr) = json
                .pointer("/new_songs/data/songList")
                .and_then(Value::as_array)
            {
                for v in arr {
                    let s = v.get("songInfo").unwrap_or(v);
                    if let Some(tr) = parse_qq_song_modern(s, None) {
                        if seen_tracks.insert(tr.id.clone()) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }

        let mut album_entries = json
            .pointer("/albums/data/albumList")
            .and_then(Value::as_array)
            .map(|arr| parse_artist_album_entries(arr, &real_name))
            .unwrap_or_default();

        let total_albums = json
            .pointer("/albums/data/total")
            .and_then(extract_positive_usize)
            .unwrap_or(album_entries.len());

        // Fetch page 2 for prolific artists (up to 120 albums)
        if total_albums > album_entries.len() && album_entries.len() < QQ_ARTIST_MAX_ALBUMS {
            let page2_payload = json!({
                "albums": {
                    "module": "music.musichallAlbum.AlbumListServer",
                    "method": "GetAlbumList",
                    "param": {
                        "singerMid": id,
                        "begin": album_entries.len(),
                        "num": (QQ_ARTIST_MAX_ALBUMS - album_entries.len()).min(60),
                        "order": 0
                    }
                }
            });
            if let Ok(p2) = qq_musicu(page2_payload, cookie).await {
                if let Some(arr) = p2
                    .pointer("/albums/data/albumList")
                    .and_then(Value::as_array)
                {
                    let mut seen_alb: HashSet<String> =
                        album_entries.iter().map(|(c, _)| c.id.clone()).collect();
                    for entry in parse_artist_album_entries(arr, &real_name) {
                        if seen_alb.insert(entry.0.id.clone()) {
                            album_entries.push(entry);
                        }
                    }
                }
            }
        }

        let release_sections = categorize_qq_artist_releases(&album_entries);
        let related_albums: Vec<QQCard> = album_entries.into_iter().map(|(c, _)| c).collect();

        let mut similar_artists = Vec::new();
        if let Some(arr) = json
            .pointer("/similar/data/singerlist")
            .and_then(Value::as_array)
        {
            for item in arr.iter().take(12) {
                let Some(smid) = item
                    .get("singerMid")
                    .or_else(|| item.get("singer_mid"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let sname = strip_html_em_tags(
                    item.get("singerName")
                        .or_else(|| item.get("singer_name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                if sname.is_empty() {
                    continue;
                }
                let art = qq_artist_avatar(
                    smid,
                    item.get("singerPic")
                        .or_else(|| item.get("singer_pic"))
                        .and_then(Value::as_str),
                );
                similar_artists.push(QQCard {
                    id: smid.to_string(),
                    kind: "qq-artist".to_string(),
                    title: sname,
                    subtitle: "相似艺人".to_string(),
                    description: String::new(),
                    artwork_url: art,
                    badge: Some("相似".to_string()),
                    ..Default::default()
                });
            }
        }

        let total_songs = json
            .pointer("/songs/data/totalNum")
            .and_then(extract_positive_usize)
            .unwrap_or(tracks.len());

        return Ok(QQDetail {
            id: id.to_string(),
            kind: kind.to_string(),
            title: real_name,
            subtitle: format!(
                "QQ 音乐 · {} 首作品 · {} 张专辑",
                total_songs,
                total_albums.max(related_albums.len())
            ),
            description,
            artwork_url,
            total_track_count: Some(total_songs),
            tracks,
            related_albums,
            release_sections,
            similar_artists,
            ..Default::default()
        });
    }

    // Default: qq-playlist (`disstid`)
    fetch_playlist_detail_by_id(id, title_hint, cookie).await
}

/// Fetches unified `PlatformDetail` directly for `arch-ui`.
pub async fn fetch_platform_detail(
    kind: &str,
    id: &str,
    title_hint: &str,
    cookie: Option<&str>,
) -> Result<PlatformDetail, String> {
    fetch_container_detail(kind, id, title_hint, cookie)
        .await
        .map(QQDetail::into_platform_detail)
}

pub async fn resolve_artist_by_name(name: &str, cookie: Option<&str>) -> Option<(String, String)> {
    let clean = name.trim();
    if clean.is_empty() {
        return None;
    }
    let mut queries = vec![clean.to_string()];
    let parsed = crate::backends::split_artist_names(clean, None);
    if let Some(first) = parsed.first() {
        if !first.eq_ignore_ascii_case(clean) {
            queries.push(first.clone());
        }
    }
    for term in queries {
        let payload = json!({
            "search": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicDesktop",
                "param": {
                    "query": term,
                    "page_num": 1,
                    "num_per_page": 10,
                    "search_type": 1
                }
            }
        });
        let Ok(json) = qq_musicu(payload, cookie).await else {
            continue;
        };
        let Some(arr) = json
            .pointer("/search/data/body/singer/list")
            .and_then(Value::as_array)
        else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        let want_ed = crate::backends::normalize_edition_preserving_text(&term);
        let want = crate::backends::normalize_match_text(&term);
        fn singer_name_of(v: &Value) -> Option<String> {
            v.get("singerName")
                .or_else(|| v.get("singer_name"))
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .filter(|s| !s.is_empty())
        }
        let best = arr
            .iter()
            .find(|v| {
                singer_name_of(v).is_some_and(|nm| {
                    !want_ed.is_empty()
                        && crate::backends::normalize_edition_preserving_text(&nm) == want_ed
                })
            })
            .or_else(|| {
                arr.iter().find(|v| {
                    singer_name_of(v).is_some_and(|nm| {
                        !want.is_empty() && crate::backends::normalize_match_text(&nm) == want
                    })
                })
            })
            .or_else(|| arr.first());
        let Some(best) = best else {
            continue;
        };
        let Some(mid) = best
            .get("singerMID")
            .or_else(|| best.get("singerMid"))
            .or_else(|| best.get("singer_mid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let nm = singer_name_of(best).unwrap_or_else(|| term.clone());
        return Some((mid, nm));
    }
    None
}

pub async fn resolve_album_by_name(
    album_name: &str,
    artist_name: &str,
    cookie: Option<&str>,
) -> Option<(String, String)> {
    let alb = album_name.trim();
    if alb.is_empty() {
        return None;
    }
    let q = if artist_name.trim().is_empty() {
        alb.to_string()
    } else {
        format!("{alb} {}", artist_name.trim())
    };
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": 6,
                "search_type": 2
            }
        }
    });
    let json = qq_musicu(payload, cookie).await.ok()?;
    let arr = json
        .pointer("/search/data/body/album/list")
        .and_then(Value::as_array)?;
    let want = crate::backends::normalize_match_text(alb);
    let best = arr
        .iter()
        .find(|v| {
            v.get("albumName")
                .and_then(Value::as_str)
                .map(strip_html_em_tags)
                .is_some_and(|nm| crate::backends::normalize_match_text(&nm) == want)
        })
        .or_else(|| arr.first())?;
    let mid = best
        .get("albumMID")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    if mid.is_empty() {
        return None;
    }
    let nm = best
        .get("albumName")
        .and_then(Value::as_str)
        .map(strip_html_em_tags)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| alb.to_string());
    Some((mid, nm))
}

/// Searches QQ Music songs and returns up to `limit` parsed `AgentTrackInput` candidates.
/// Distinguishes network/API failure (`Err`) from a clean empty result (`Ok(vec![])`) so callers
/// can avoid negative-caching transient failures and perform multi-candidate cover/lyrics scoring.
pub async fn search_song_candidates_for_match(
    query: &str,
    limit: usize,
    cookie: Option<&str>,
) -> Result<Vec<AgentTrackInput>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let num = limit.clamp(1, 20);
    let payload = json!({
        "search": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": {
                "query": q,
                "page_num": 1,
                "num_per_page": num,
                "search_type": 0
            }
        }
    });
    let json = qq_musicu(payload, cookie).await?;
    let Some(arr) = json
        .pointer("/search/data/body/song/list")
        .and_then(Value::as_array)
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for node in arr {
        if let Some(tr) = parse_qq_song_modern(node, None) {
            out.push(tr);
        }
    }
    Ok(out)
}

pub async fn search_best_song_match(
    title: &str,
    artist: &str,
    duration_sec: f64,
    cookie: Option<&str>,
) -> Option<AgentTrackInput> {
    let clean_t = title.trim();
    if clean_t.is_empty() {
        return None;
    }
    let primary_artist = artist
        .split(&['/', ',', '&', '、', '，'][..])
        .next()
        .unwrap_or(artist)
        .trim();
    let q = if primary_artist.is_empty() {
        clean_t.to_string()
    } else {
        format!("{clean_t} {primary_artist}")
    };
    let candidates = search_song_candidates_for_match(&q, 8, cookie).await.ok()?;
    let mut best: Option<(f32, AgentTrackInput)> = None;
    for tr in candidates {
        let sc = crate::backends::match_track_score(
            clean_t,
            artist,
            duration_sec,
            &tr.name,
            &tr.artist_name,
            tr.duration_sec,
        );
        if sc >= 0.54 && best.as_ref().is_none_or(|(bs, _)| sc > *bs) {
            best = Some((sc, tr));
        }
    }
    best.map(|(_, tr)| tr)
}

