use super::*;

// ============================================================================
// Public Async API
// ============================================================================

/// What a scan reads again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalScan {
    /// Nothing that an earlier scan of the same sources has already read.
    IfNeeded,
    /// Folders only: files on this computer changed, which says nothing about the servers.
    Folders,
    Everything,
}

#[derive(Clone)]
pub(super) struct RemoteAnswer {
    pub(super) url: String,
    pub(super) user: String,
    pub(super) recursive: bool,
    /// The server could not be reached since.
    pub(super) stale: bool,
    pub(super) content: RemoteContent,
}

#[derive(Clone)]
pub(super) enum RemoteContent {
    WebDav(Vec<TrackRecord>),
    Subsonic(SubsonicSourceData),
}

fn last_remote_answers() -> std::sync::MutexGuard<'static, HashMap<String, RemoteAnswer>> {
    LAST_REMOTE_ANSWERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a server did not answer when it was last asked.
pub fn has_unreached_server() -> bool {
    UNREACHED_SERVER.load(Ordering::Relaxed)
}

/// The content of a WebDAV or Subsonic source. While the server cannot be reached it is what it
/// was before, with the reason beside it.
async fn remote_content(
    src: &LocalNasSource,
    scan: LocalScan,
) -> (Option<RemoteContent>, Option<String>) {
    let kept = last_remote_answers()
        .get(&src.id)
        .filter(|a| {
            a.url == src.path_or_url && a.user == src.username && a.recursive == src.recursive
        })
        .cloned();
    if scan == LocalScan::Folders {
        if let Some(answer) = kept.as_ref().filter(|a| !a.stale) {
            return (Some(answer.content.clone()), None);
        }
    }
    let res = match src.kind {
        LocalSourceKind::Subsonic => {
            fetch_subsonic_source_home(src).await.map(RemoteContent::Subsonic)
        }
        _ => scan_webdav_source(src).await.map(RemoteContent::WebDav),
    };
    match res {
        Ok(content) => {
            let answer = RemoteAnswer {
                url: src.path_or_url.clone(),
                user: src.username.clone(),
                recursive: src.recursive,
                stale: false,
                content: content.clone(),
            };
            last_remote_answers().insert(src.id.clone(), answer);
            (Some(content), None)
        }
        Err(e) => {
            if let Some(answer) = last_remote_answers().get_mut(&src.id) {
                answer.stale = true;
            }
            (kept.map(|a| a.content), Some(format!("{}: {e}", source_display_name(src))))
        }
    }
}

pub(super) async fn ensure_snapshot(
    sources: &[LocalNasSource],
    scan: LocalScan,
) -> Result<Arc<CachedSnapshot>, String> {
    let force_rescan = scan != LocalScan::IfNeeded;
    let fp = sources_fingerprint(sources);
    if !force_rescan {
        if let Ok(guard) = LAST_SNAPSHOT.read() {
            if let Some(ref snap) = *guard {
                if snap.sources_fingerprint == fp {
                    return Ok(Arc::clone(snap));
                }
            }
        }
    }

    // Async singleflight guard: serialize cold-start scans so 4 concurrent Home/Sidebar/Search
    // callers never run 4 duplicate full-disk scans simultaneously.
    let _scan_guard = SNAPSHOT_SCAN_LOCK.lock().await;
    if !force_rescan {
        if let Ok(guard) = LAST_SNAPSHOT.read() {
            if let Some(ref snap) = *guard {
                if snap.sources_fingerprint == fp {
                    return Ok(Arc::clone(snap));
                }
            }
        }
    }

    let enabled: Vec<LocalNasSource> = sources.iter().filter(|s| s.enabled).cloned().collect();
    if enabled.is_empty() {
        let _ = tokio::task::spawn_blocking(|| {
            let _ = scan_local_and_smb_sources_blocking(Vec::new());
        })
        .await;
        prune_stale_runtime_caches(&[], &[], &HashSet::new());
        let snap = Arc::new(build_snapshot(
            sources,
            fp,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ));
        if let Ok(mut guard) = LAST_SNAPSHOT.write() {
            *guard = Some(Arc::clone(&snap));
        }
        return Ok(snap);
    }

    let local_sources: Vec<LocalNasSource> = enabled
        .iter()
        .filter(|s| matches!(s.kind, LocalSourceKind::LocalFolder | LocalSourceKind::SmbShare))
        .cloned()
        .collect();
    let remote_sources: Vec<LocalNasSource> = enabled
        .iter()
        .filter(|s| matches!(s.kind, LocalSourceKind::WebDav | LocalSourceKind::Subsonic))
        .cloned()
        .collect();
    last_remote_answers().retain(|id, _| remote_sources.iter().any(|s| s.id == *id));

    let local_task = tokio::task::spawn_blocking(move || {
        scan_local_and_smb_sources_blocking(local_sources)
    });

    let remote_fut = crate::http_client::join_ordered(remote_sources.iter().map(|src| async move {
        (src.id.clone(), remote_content(src, scan).await)
    }));
    let (local_join, remote) = tokio::join!(local_task, remote_fut);

    let (mut all_recs, local_playlists, mut warnings, m3u_extra_recs) =
        local_join.map_err(|e| format!("本地扫描任务异常: {e}"))?;
    UNREACHED_SERVER.store(remote.iter().any(|(_, (_, w))| w.is_some()), Ordering::Relaxed);
    let mut subsonic_data = Vec::new();
    for (id, (content, warning)) in remote {
        match content {
            Some(RemoteContent::WebDav(mut recs)) => all_recs.append(&mut recs),
            Some(RemoteContent::Subsonic(data)) => subsonic_data.push((id, data)),
            None => {}
        }
        warnings.extend(warning);
    }

    let active_source_ids: HashSet<String> = enabled.iter().map(|s| s.id.clone()).collect();
    prune_stale_runtime_caches(&all_recs, &m3u_extra_recs, &active_source_ids);

    let snap = Arc::new(build_snapshot(
        sources,
        fp,
        all_recs,
        local_playlists,
        subsonic_data,
        warnings,
    ));
    if let Ok(mut guard) = LAST_SNAPSHOT.write() {
        *guard = Some(Arc::clone(&snap));
    }
    Ok(snap)
}

pub async fn scan_and_fetch_home(
    sources: &[LocalNasSource],
    force_rescan: bool,
) -> Result<LocalHomeBundle, String> {
    let scan = if force_rescan { LocalScan::Everything } else { LocalScan::IfNeeded };
    scan_home(sources, scan).await
}

pub async fn scan_home(
    sources: &[LocalNasSource],
    scan: LocalScan,
) -> Result<LocalHomeBundle, String> {
    let snap = ensure_snapshot(sources, scan).await?;
    let mut bundle = snap.bundle.clone();
    bundle.playlists.splice(0..0, user_playlist_cards());
    Ok(bundle)
}

pub(super) fn shuffle_tracks_in_place(tracks: &mut [AgentTrackInput]) {
    if tracks.len() <= 1 {
        return;
    }
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        ^ SALT_COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    if state == 0 {
        state = 0xDEAD_BEEF_CAFE_BABE;
    }
    for i in (1..tracks.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let j = (state as usize) % (i + 1);
        tracks.swap(i, j);
    }
}

pub async fn fetch_radio_tracks(
    sources: &[LocalNasSource],
) -> Result<Vec<AgentTrackInput>, String> {
    let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
    let mut tracks: Vec<AgentTrackInput> = snap.records.iter().map(|r| r.track.clone()).collect();
    let mut seen: HashSet<String> = tracks.iter().map(|t| t.id.clone()).collect();

    for src in sources
        .iter()
        .filter(|s| s.enabled && s.kind == LocalSourceKind::Subsonic)
    {
        if let Ok(val) = subsonic_get_json(src, "getRandomSongs.view", &[("size", "40")]).await {
            if let Some(arr) = val
                .pointer("/subsonic-response/randomSongs/song")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        if seen.insert(tr.id.clone()) {
                            tracks.push(tr);
                        }
                    }
                }
            }
        }
    }

    if tracks.is_empty() {
        for tr in &snap.subsonic_songs {
            if seen.insert(tr.id.clone()) {
                tracks.push(tr.clone());
            }
        }
    }

    if tracks.is_empty() {
        return Err("没有歌曲，请先在设置中添加音乐文件夹".to_string());
    }

    shuffle_tracks_in_place(&mut tracks);
    tracks.truncate(60);
    Ok(tracks)
}

pub async fn search_library(
    sources: &[LocalNasSource],
    query: &str,
) -> Result<LocalSearchResult, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(LocalSearchResult::default());
    }
    let ql = q.to_lowercase();
    let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;

    let mut out = LocalSearchResult::default();
    let mut seen_songs: HashSet<String> = HashSet::new();
    let mut seen_albums: HashSet<String> = HashSet::new();
    let mut seen_artists: HashSet<String> = HashSet::new();
    let mut seen_playlists: HashSet<String> = HashSet::new();

    for rec in &snap.records {
        let t = &rec.track;
        if t.name.to_lowercase().contains(&ql)
            || t.artist_name.to_lowercase().contains(&ql)
            || t.album_name.to_lowercase().contains(&ql)
            || rec.folder_name.to_lowercase().contains(&ql)
        {
            if seen_songs.insert(t.id.clone()) {
                out.songs.push(t.clone());
            }
        }
    }

    for card in &snap.bundle.albums {
        if card.title.to_lowercase().contains(&ql) || card.subtitle.to_lowercase().contains(&ql) {
            if seen_albums.insert(card.id.clone()) {
                out.albums.push(card.clone());
            }
        }
    }

    for card in &snap.bundle.artists {
        if card.title.to_lowercase().contains(&ql) {
            if seen_artists.insert(card.id.clone()) {
                out.artists.push(card.clone());
            }
        }
    }

    for card in user_playlist_cards().iter().chain(snap.bundle.playlists.iter()) {
        if card.title.to_lowercase().contains(&ql) || card.description.to_lowercase().contains(&ql) {
            if seen_playlists.insert(card.id.clone()) {
                out.playlists.push(card.clone());
            }
        }
    }

    // Query live Subsonic search3.view on enabled Subsonic sources
    for src in sources
        .iter()
        .filter(|s| s.enabled && s.kind == LocalSourceKind::Subsonic)
    {
        if let Ok(val) = subsonic_get_json(
            src,
            "search3.view",
            &[
                ("query", q),
                ("songCount", "30"),
                ("albumCount", "15"),
                ("artistCount", "10"),
            ],
        )
        .await
        {
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/song")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        if seen_songs.insert(tr.id.clone()) {
                            out.songs.push(tr);
                        }
                    }
                }
            }
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/album")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(c) = parse_subsonic_album_card(src, item) {
                        if seen_albums.insert(c.id.clone()) {
                            out.albums.push(c);
                        }
                    }
                }
            }
            if let Some(arr) = val
                .pointer("/subsonic-response/searchResult3/artist")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(c) = parse_subsonic_artist_card(src, item) {
                        if seen_artists.insert(c.id.clone()) {
                            out.artists.push(c);
                        }
                    }
                }
            }
        }
    }

    let user_library = user_library();
    out.songs.retain(|t| !user_library.excluded.contains(&t.id));
    out.songs.truncate(120);
    out.albums.truncate(40);
    out.artists.truncate(30);
    out.playlists.truncate(30);
    Ok(out)
}

pub async fn fetch_detail(
    sources: &[LocalNasSource],
    kind: &str,
    id: &str,
) -> Result<LocalDetail, String> {
    let k = kind.trim();
    match k {
        "local-song" => {
            if let Ok(guard) = TRACK_RECORDS_BY_ID.read() {
                if let Some(rec) = guard.get(id) {
                    return Ok(LocalDetail {
                        id: id.to_string(),
                        kind: "local-song".to_string(),
                        title: rec.track.name.clone(),
                        subtitle: rec.track.artist_name.clone(),
                        description: rec.track.album_name.clone(),
                        artwork_url: rec.track.artwork_url.clone(),
                        tracks: vec![rec.track.clone()],
                        related_albums: Vec::new(),
                    });
                }
            }
            let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
            if let Some(rec) = snap.records.iter().find(|r| r.track.id == id) {
                return Ok(LocalDetail {
                    id: id.to_string(),
                    kind: "local-song".to_string(),
                    title: rec.track.name.clone(),
                    subtitle: rec.track.artist_name.clone(),
                    description: rec.track.album_name.clone(),
                    artwork_url: rec.track.artwork_url.clone(),
                    tracks: vec![rec.track.clone()],
                    related_albums: Vec::new(),
                });
            }
            Err("未找到该本地曲目".to_string())
        }
        "local-album" => {
            let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
            let (card, indices) = snap
                .album_tracks
                .get(id)
                .ok_or_else(|| "未找到该本地专辑".to_string())?;
            let tracks: Vec<AgentTrackInput> = indices
                .iter()
                .filter_map(|&i| snap.records.get(i).map(|r| r.track.clone()))
                .collect();
            let artist_hint = tracks
                .first()
                .map(|t| t.artist_name.to_lowercase())
                .unwrap_or_default();
            let related: Vec<LocalCard> = snap
                .bundle
                .albums
                .iter()
                .filter(|c| {
                    c.id != id
                        && !artist_hint.is_empty()
                        && c.subtitle.to_lowercase().contains(&artist_hint)
                })
                .take(8)
                .cloned()
                .collect();
            Ok(LocalDetail {
                id: card.id.clone(),
                kind: card.kind.clone(),
                title: card.title.clone(),
                subtitle: card.subtitle.clone(),
                description: card.description.clone(),
                artwork_url: card.artwork_url.clone(),
                tracks,
                related_albums: related,
            })
        }
        "local-artist" => {
            let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
            let (card, indices, related_albums) = snap
                .artist_tracks
                .get(id)
                .ok_or_else(|| "未找到该本地艺人".to_string())?;
            let tracks: Vec<AgentTrackInput> = indices
                .iter()
                .filter_map(|&i| snap.records.get(i).map(|r| r.track.clone()))
                .collect();
            Ok(LocalDetail {
                id: card.id.clone(),
                kind: card.kind.clone(),
                title: card.title.clone(),
                subtitle: card.subtitle.clone(),
                description: card.description.clone(),
                artwork_url: card.artwork_url.clone(),
                tracks,
                related_albums: related_albums.clone(),
            })
        }
        "local-folder" | "webdav-folder" => {
            let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
            let (card, indices) = snap
                .folder_tracks
                .get(id)
                .ok_or_else(|| "未找到该音乐目录".to_string())?;
            let tracks: Vec<AgentTrackInput> = indices
                .iter()
                .filter_map(|&i| snap.records.get(i).map(|r| r.track.clone()))
                .collect();
            let related: Vec<LocalCard> = snap
                .bundle
                .folders
                .iter()
                .filter(|c| c.id != id && c.kind == card.kind)
                .take(8)
                .cloned()
                .collect();
            Ok(LocalDetail {
                id: card.id.clone(),
                kind: card.kind.clone(),
                title: card.title.clone(),
                subtitle: card.subtitle.clone(),
                description: card.description.clone(),
                artwork_url: card.artwork_url.clone(),
                tracks,
                related_albums: related,
            })
        }
        "local-playlist" if is_user_playlist_id(id) => {
            user_playlist_detail(id).ok_or_else(|| "未找到播放列表".to_string())
        }
        "local-playlist" => {
            let snap = ensure_snapshot(sources, LocalScan::IfNeeded).await?;
            let pl = snap
                .local_playlists
                .get(id)
                .cloned()
                .ok_or_else(|| "未找到播放列表".to_string())?;
            Ok(LocalDetail {
                id: pl.card.id,
                kind: pl.card.kind,
                title: pl.card.title,
                subtitle: pl.card.subtitle,
                description: pl.card.description,
                artwork_url: pl.card.artwork_url,
                tracks: pl.tracks,
                related_albums: Vec::new(),
            })
        }
        "subsonic-album" => {
            let (src, album_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getAlbum.view", &[("id", album_id)]).await?;
            let alb = val
                .pointer("/subsonic-response/album")
                .ok_or_else(|| "Subsonic 专辑响应为空".to_string())?;
            let title = json_str_or_num(alb, "name").unwrap_or_else(|| "Subsonic 专辑".to_string());
            let artist = json_str_or_num(alb, "artist").unwrap_or_else(|| source_display_name(src));
            let year = json_u32(alb, "year");
            let cover = json_str_or_num(alb, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));
            let mut tracks = Vec::new();
            if let Some(arr) = alb.get("song").and_then(Value::as_array) {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        tracks.push(tr);
                    }
                }
            }
            let subtitle = if year > 0 {
                format!("{artist} · {year} · {} 首", tracks.len())
            } else {
                format!("{artist} · {} 首", tracks.len())
            };
            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-album".to_string(),
                title,
                subtitle,
                description: source_display_name(src),
                artwork_url: cover.or_else(|| tracks.first().and_then(|t| t.artwork_url.clone())),
                tracks,
                related_albums: Vec::new(),
            })
        }
        "subsonic-artist" => {
            let (src, artist_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getArtist.view", &[("id", artist_id)]).await?;
            let art_v = val
                .pointer("/subsonic-response/artist")
                .ok_or_else(|| "Subsonic 艺人响应为空".to_string())?;
            let name = json_str_or_num(art_v, "name").unwrap_or_else(|| "Subsonic 艺人".to_string());
            let cover = json_str_or_num(art_v, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));

            let mut related_albums = Vec::new();
            let mut first_album_raw_id: Option<String> = None;
            if let Some(arr) = art_v.get("album").and_then(Value::as_array) {
                for a in arr {
                    if first_album_raw_id.is_none() {
                        first_album_raw_id = json_str_or_num(a, "id");
                    }
                    if let Some(c) = parse_subsonic_album_card(src, a) {
                        related_albums.push(c);
                    }
                }
            }

            // Populate playable artist tracks via getTopSongs or fallback to first album
            let mut tracks = Vec::new();
            if let Ok(top_v) =
                subsonic_get_json(src, "getTopSongs.view", &[("artist", &name), ("count", "30")])
                    .await
            {
                if let Some(arr) = top_v
                    .pointer("/subsonic-response/topSongs/song")
                    .and_then(Value::as_array)
                {
                    for s in arr {
                        if let Some(tr) = parse_subsonic_song(src, s) {
                            tracks.push(tr);
                        }
                    }
                }
            }
            if tracks.is_empty() {
                if let Some(raw_aid) = first_album_raw_id {
                    if let Ok(av) =
                        subsonic_get_json(src, "getAlbum.view", &[("id", &raw_aid)]).await
                    {
                        if let Some(arr) = av
                            .pointer("/subsonic-response/album/song")
                            .and_then(Value::as_array)
                        {
                            for s in arr {
                                if let Some(tr) = parse_subsonic_song(src, s) {
                                    tracks.push(tr);
                                }
                            }
                        }
                    }
                }
            }

            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-artist".to_string(),
                title: name,
                subtitle: format!("{} 张专辑 · {}", related_albums.len(), source_display_name(src)),
                description: source_display_name(src),
                artwork_url: cover
                    .or_else(|| related_albums.first().and_then(|a| a.artwork_url.clone())),
                tracks,
                related_albums,
            })
        }
        "subsonic-playlist" => {
            let (src, pl_id) = split_prefixed_source_and_item(sources, "", id)
                .ok_or_else(|| "找不到对应的 Subsonic 源".to_string())?;
            let val = subsonic_get_json(src, "getPlaylist.view", &[("id", pl_id)]).await?;
            let pl = val
                .pointer("/subsonic-response/playlist")
                .ok_or_else(|| "Subsonic 歌单响应为空".to_string())?;
            let title =
                json_str_or_num(pl, "name").unwrap_or_else(|| "Subsonic 播放列表".to_string());
            let comment = json_str_or_num(pl, "comment").unwrap_or_default();
            let cover = json_str_or_num(pl, "coverArt")
                .and_then(|cid| build_subsonic_cover_url(src, &cid));
            let mut tracks = Vec::new();
            if let Some(arr) = pl.get("entry").and_then(Value::as_array) {
                for item in arr {
                    if let Some(tr) = parse_subsonic_song(src, item) {
                        tracks.push(tr);
                    }
                }
            }
            Ok(LocalDetail {
                id: id.to_string(),
                kind: "subsonic-playlist".to_string(),
                title,
                subtitle: format!("{} 首曲目 · {}", tracks.len(), source_display_name(src)),
                description: comment,
                artwork_url: cover.or_else(|| tracks.first().and_then(|t| t.artwork_url.clone())),
                tracks,
                related_albums: Vec::new(),
            })
        }
        other => {
            // Check cached Subsonic cards if a caller passed an unknown wrapper kind
            let inferred_kind: Option<&'static str> = LAST_SNAPSHOT
                .read()
                .ok()
                .and_then(|guard| {
                    guard.as_ref().and_then(|snap| {
                        if snap.subsonic_albums_by_id.contains_key(id) {
                            Some("subsonic-album")
                        } else if snap.subsonic_artists_by_id.contains_key(id) {
                            Some("subsonic-artist")
                        } else if snap.subsonic_playlists_by_id.contains_key(id) {
                            Some("subsonic-playlist")
                        } else {
                            None
                        }
                    })
                });
            if let Some(sub_kind) = inferred_kind {
                return Box::pin(fetch_detail(sources, sub_kind, id)).await;
            }
            Err(format!("不支持的本地/NAS 详情类型: {other}"))
        }
    }
}

pub(super) const LOCAL_PATH_EXISTS_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const LOCAL_PATH_EXISTS_TIMEOUT_ERR: &str = "无法访问文件，请检查网络连接";

pub(super) async fn check_path_exists_with_timeout(path: PathBuf, timeout: Duration) -> Result<bool, String> {
    let handle = tokio::task::spawn_blocking(move || path.exists());
    match tokio::time::timeout(timeout, handle).await {
        Ok(Ok(exists)) => Ok(exists),
        Ok(Err(e)) => Err(format!("检查本地/NAS 音频文件失败: {e}")),
        Err(_) => Err(LOCAL_PATH_EXISTS_TIMEOUT_ERR.to_string()),
    }
}

pub async fn resolve_track_stream(
    sources: &[LocalNasSource],
    track_id: &str,
) -> Result<ResolvedAudioStream, String> {
    if track_id.starts_with("local:") {
        let mut path_opt = find_local_track_path(track_id);
        if path_opt.is_none() && !sources.is_empty() {
            let _ = ensure_snapshot(sources, LocalScan::IfNeeded).await;
            path_opt = find_local_track_path(track_id);
        }
        let path = path_opt.ok_or_else(|| "找不到此文件，请重新扫描".to_string())?;
        if !check_path_exists_with_timeout(path.clone(), LOCAL_PATH_EXISTS_TIMEOUT).await? {
            return Err(format!("文件不存在或网络已断开：{}", path.display()));
        }

        let cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());
        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path_ext_lower(&path));
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let sr = cached_rec.as_ref().map(|r| r.sample_rate).unwrap_or(0);
        let bd = cached_rec.as_ref().map(|r| r.bit_depth).unwrap_or(0);
        let br = cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0);
        let prefix = if cached_rec
            .as_ref()
            .is_some_and(|r| r.source_kind == LocalSourceKind::SmbShare)
        {
            "SMB"
        } else {
            "本地"
        };
        let quality_label = format_quality_label(prefix, &codec, sr, bd, br);
        let clip = cached_rec.as_ref().and_then(|r| r.clip);
        if clip.is_none() && is_cue_track_id(track_id) {
            return Err("找不到此文件，请重新扫描".to_string());
        }

        return Ok(ResolvedAudioStream {
            clip,
            url: String::new(),
            referer: String::new(),
            cookie: None,
            file_ext: ext,
            quality_label,
            nominal_bitrate_kbps: br,
            is_trial: false,
            codec,
            extra_headers: Vec::new(),
            fallback_urls: Vec::new(),
            local_path: Some(path.to_string_lossy().to_string()),
            use_range_stream: false,
            ..Default::default()
        });
    }

    if track_id.starts_with("webdav:") {
        let (src, encoded_rel) = split_prefixed_source_and_item(sources, "webdav:", track_id)
            .ok_or_else(|| "找不到该 WebDAV 曲目所属的音乐源".to_string())?;
        let cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());

        let decoded_rel = percent_decode_str(encoded_rel)
            .decode_utf8_lossy()
            .into_owned();
        let full_url = if let Some(u) = cached_rec.as_ref().and_then(|r| r.webdav_url.clone()) {
            u
        } else {
            let base = normalize_http_base_url(&src.path_or_url);
            webdav_join_rel_path(&base, &decoded_rel)?
        };

        let mut extra_headers = Vec::new();
        if let Some(auth) = webdav_basic_auth_header(src) {
            extra_headers.push(("Authorization".to_string(), auth));
        }

        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path_ext_lower(Path::new(&decoded_rel)));
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let quality_label = if codec.is_empty() {
            "WebDAV".to_string()
        } else {
            format!("WebDAV · {codec}")
        };

        return Ok(ResolvedAudioStream {
            url: full_url,
            referer: String::new(),
            cookie: None,
            file_ext: if ext.is_empty() { "mp3".to_string() } else { ext },
            quality_label,
            nominal_bitrate_kbps: cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0),
            is_trial: false,
            codec,
            extra_headers,
            fallback_urls: Vec::new(),
            local_path: None,
            use_range_stream: true,
            ..Default::default()
        });
    }

    if track_id.starts_with("subsonic:") {
        let (src, song_id) = split_prefixed_source_and_item(sources, "subsonic:", track_id)
            .ok_or_else(|| "找不到该 Subsonic 曲目所属的服务器".to_string())?;
        let mut cached_rec = TRACK_RECORDS_BY_ID
            .read()
            .ok()
            .and_then(|g| g.get(track_id).cloned());

        if cached_rec.is_none() {
            if let Ok(val) = subsonic_get_json(src, "getSong.view", &[("id", song_id)]).await {
                if let Some(song_v) = val.pointer("/subsonic-response/song") {
                    let _ = parse_subsonic_song(src, song_v);
                    cached_rec = TRACK_RECORDS_BY_ID
                        .read()
                        .ok()
                        .and_then(|g| g.get(track_id).cloned());
                }
            }
        }

        let stream_url = build_subsonic_url(src, "stream.view", &[("id", song_id)])?;
        let ext = cached_rec
            .as_ref()
            .map(|r| r.file_ext.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "mp3".to_string());
        let codec = cached_rec
            .as_ref()
            .map(|r| r.codec.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| codec_from_ext(&ext));
        let sr = cached_rec.as_ref().map(|r| r.sample_rate).unwrap_or(0);
        let bd = cached_rec.as_ref().map(|r| r.bit_depth).unwrap_or(0);
        let br = cached_rec.as_ref().map(|r| r.bitrate_kbps).unwrap_or(0);
        let quality_label = format_quality_label("Subsonic", &codec, sr, bd, br);

        return Ok(ResolvedAudioStream {
            url: stream_url,
            referer: String::new(),
            cookie: None,
            file_ext: ext,
            quality_label,
            nominal_bitrate_kbps: br,
            is_trial: false,
            codec,
            extra_headers: Vec::new(),
            fallback_urls: Vec::new(),
            local_path: None,
            use_range_stream: true,
            ..Default::default()
        });
    }

    Err(format!("无法识别的本地/NAS 曲目 ID: {track_id}"))
}

pub async fn test_source_connection(source: &LocalNasSource) -> Result<String, String> {
    let raw = source.path_or_url.trim();
    if raw.is_empty() {
        return Err("请输入路径或地址".to_string());
    }

    match source.kind {
        LocalSourceKind::LocalFolder | LocalSourceKind::SmbShare => {
            let path = normalize_local_or_smb_path(raw);
            let is_smb = source.kind == LocalSourceKind::SmbShare;
            tokio::task::spawn_blocking(move || {
                if !path.exists() {
                    if is_smb {
                        return Err(format!(
                            "无法访问 {}。请检查网络，并在文件资源管理器中保存登录凭据",
                            path.display()
                        ));
                    }
                    return Err(format!("文件夹不存在：{}", path.display()));
                }
                if !path.is_dir() {
                    return Err(format!("不是文件夹：{}", path.display()));
                }
                let rd = fs::read_dir(&path)
                    .map_err(|e| format!("无法读取目录 {}: {e}", path.display()))?;
                let mut total = 0usize;
                let mut audio = 0usize;
                let mut dirs = 0usize;
                for entry in rd.flatten().take(200) {
                    total += 1;
                    let p = entry.path();
                    if p.is_dir() {
                        dirs += 1;
                    } else if is_audio_extension(&path_ext_lower(&p)) {
                        audio += 1;
                    }
                }
                if audio > 0 {
                    Ok(format!("已连接，{audio} 个音频文件，{dirs} 个文件夹"))
                } else {
                    Ok(format!("已连接，{total} 项，其中 {dirs} 个文件夹"))
                }
            })
            .await
            .map_err(|e| format!("检测任务异常: {e}"))?
        }
        LocalSourceKind::WebDav => {
            let base = normalize_http_base_url(raw);
            let url = ensure_trailing_slash(&base);
            let auth = webdav_basic_auth_header(source);
            if let Some(ref hdr) = auth {
                register_artwork_auth_header(&base, "Authorization", hdr);
            }
            let entries = match webdav_propfind(&url, auth.as_deref(), "1").await {
                Ok(v) => v,
                Err(_) => webdav_propfind(&url, auth.as_deref(), "0").await?,
            };
            let root_key = Url::parse(&url)
                .map(|u| normalize_url_path_key(&u))
                .unwrap_or_default();
            let count = entries
                .iter()
                .filter(|e| {
                    Url::parse(&url)
                        .ok()
                        .and_then(|u| u.join(&e.href).ok())
                        .map(|r| normalize_url_path_key(&r) != root_key)
                        .unwrap_or(true)
                })
                .count();
            Ok(format!("已连接，{count} 项"))
        }
        LocalSourceKind::Subsonic => {
            let val = subsonic_get_json(source, "ping.view", &[]).await?;
            let inner = parse_subsonic_envelope(&val)?;
            let srv_type = inner
                .get("type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Subsonic");
            let srv_ver = inner
                .get("serverVersion")
                .or_else(|| inner.get("version"))
                .and_then(Value::as_str)
                .unwrap_or(SUBSONIC_API_VERSION);
            Ok(format!("已连接到 {srv_type}（{srv_ver}）"))
        }
    }
}

// ============================================================================
// Real-Time Native Win32 Directory Watcher (Zero External Crates)
// ============================================================================

/// Coalesced filesystem change notification emitted by [`start_or_update_watcher`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchEvent {
    pub audio_changed: bool,
    pub lyrics_changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct WatchSpec {
    pub(super) canonical_key: String,
    pub(super) path: PathBuf,
    pub(super) recursive: bool,
    pub(super) watch_audio: bool,
    pub(super) watch_lyrics: bool,
}

pub(super) fn is_lyrics_extension(ext: &str) -> bool {
    let lower = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    LOCAL_LYRICS_EXTENSIONS.iter().any(|&e| e == lower)
}

pub(super) fn build_watch_specs(sources: &[LocalNasSource], lyrics_dirs: &[String]) -> Vec<WatchSpec> {
    let mut by_key: HashMap<String, WatchSpec> = HashMap::new();

    let mut upsert = |path: PathBuf, recursive: bool, watch_audio: bool, watch_lyrics: bool| {
        if !path.is_dir() {
            return;
        }
        let key = canonical_path_key(&path);
        if key.is_empty() {
            return;
        }
        by_key
            .entry(key.clone())
            .and_modify(|s| {
                s.recursive |= recursive;
                s.watch_audio |= watch_audio;
                s.watch_lyrics |= watch_lyrics;
            })
            .or_insert(WatchSpec {
                canonical_key: key,
                path,
                recursive,
                watch_audio,
                watch_lyrics,
            });
    };

    for src in sources {
        if !src.enabled || src.kind != LocalSourceKind::LocalFolder {
            continue;
        }
        let root = normalize_local_or_smb_path(&src.path_or_url);
        upsert(root, src.recursive, true, true);
    }

    for sub in discover_lyrics_subfolders(sources) {
        upsert(sub, true, false, true);
    }

    if let Some(default_dir) = default_lyrics_library_dir() {
        upsert(default_dir, true, false, true);
    }

    for raw in lyrics_dirs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dir = normalize_local_or_smb_path(trimmed);
        upsert(dir, true, false, true);
    }

    let mut specs: Vec<WatchSpec> = by_key.into_values().collect();
    specs.sort();

    // Drop child specs strictly covered by an ancestor recursive spec with equal-or-broader masks
    let all_copy = specs.clone();
    specs.retain(|child| {
        !all_copy.iter().any(|parent| {
            parent.canonical_key != child.canonical_key
                && parent.recursive
                && (!child.watch_audio || parent.watch_audio)
                && (!child.watch_lyrics || parent.watch_lyrics)
                && canonical_key_is_under_root(&child.canonical_key, &parent.canonical_key)
        })
    });
    specs
}

pub(super) fn classify_watch_relative_path(
    spec: &WatchSpec,
    is_dir_remove_or_rename_action: bool,
    rel_name: &str,
    audio_hit: &mut bool,
    lyrics_hit: &mut bool,
) {
    let clean = rel_name.trim();
    if clean.is_empty() {
        return;
    }
    let rel_path = Path::new(clean);
    let ext = path_ext_lower(rel_path);
    let full_path = spec.path.join(rel_path);
    if is_audio_extension(&ext)
        || ext == "m3u"
        || ext == "m3u8"
        || ext == "cue"
        || (SIDECAR_ARTWORK_EXTS.contains(&ext.as_str()) && !full_path.is_dir())
    {
        if spec.watch_audio {
            *audio_hit = true;
        }
    } else if is_lyrics_extension(&ext) {
        if spec.watch_lyrics {
            *lyrics_hit = true;
        }
    } else if full_path.is_dir()
        || (is_dir_remove_or_rename_action
            && !is_common_file_extension(&ext)
            && (ext.is_empty() || !full_path.exists()))
    {
        // Directory deleted / renamed (may contain audio or lyric files). Once it is gone only its
        // name is left, and names such as `Vol. 1` look like they have an extension.
        if spec.watch_audio {
            *audio_hit = true;
        }
        if spec.watch_lyrics {
            *lyrics_hit = true;
        }
    }
}

/// Extensions of files that come and go in music folders without affecting the library.
fn is_common_file_extension(ext: &str) -> bool {
    matches!(
        ext,
        "tmp" | "temp" | "part" | "partial" | "crdownload" | "download" | "bak" | "ini" | "db"
            | "log" | "txt" | "nfo" | "json" | "xml" | "pdf" | "gif" | "bmp" | "zip" | "rar" | "7z"
            | "url" | "lnk" | "sfv" | "md5" | "accurip" | "mp4" | "mkv"
    )
}

pub(super) const WATCH_DEBOUNCE_WINDOW: Duration = Duration::from_millis(400);
/// Each event in a burst leads to a scan of all folders, and songs being copied into the library
/// cause events for as long as the copy runs.
pub(super) const WATCH_DEBOUNCE_MAX_BURST: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct DebounceInner {
    pub(super) pending: WatchEvent,
    pub(super) deadline: Option<Instant>,
    pub(super) first_event_at: Option<Instant>,
    pub(super) stop: bool,
}

pub(super) struct DebounceHub {
    pub(super) state: Mutex<DebounceInner>,
    pub(super) cv: Condvar,
}

impl DebounceHub {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(DebounceInner::default()),
            cv: Condvar::new(),
        })
    }

    pub(super) fn record(&self, audio: bool, lyrics: bool) {
        if !audio && !lyrics {
            return;
        }
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if g.stop {
            return;
        }
        g.pending.audio_changed |= audio;
        g.pending.lyrics_changed |= lyrics;
        let now = Instant::now();
        let first = *g.first_event_at.get_or_insert(now);
        let max_dl = first + WATCH_DEBOUNCE_MAX_BURST;
        g.deadline = Some((now + WATCH_DEBOUNCE_WINDOW).min(max_dl));
        self.cv.notify_one();
    }

    pub(super) fn stop(&self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.stop = true;
        self.cv.notify_all();
    }
}

#[cfg(target_os = "windows")]
mod win_watcher {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::thread::JoinHandle;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME,
        FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
        FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::{
        CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        RegisterDeviceNotificationW, UnregisterDeviceNotification, DBT_DEVTYP_HANDLE,
        DEVICE_NOTIFY_WINDOW_HANDLE, DEV_BROADCAST_HANDLE, HDEVNOTIFY,
    };

    // Compile-time guarantee matching Win32 `FILE_NOTIFY_INFORMATION` header layout (NextEntryOffset + Action + FileNameLength)
    const _: () = assert!(std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName) == 12);

    #[derive(Clone, Copy)]
    struct SendHandle(HANDLE);
    unsafe impl Send for SendHandle {}
    unsafe impl Sync for SendHandle {}

    pub struct LocalLibraryWatcher {
        cancel_event: SendHandle,
        debounce: Arc<DebounceHub>,
        workers: Vec<JoinHandle<()>>,
        dispatcher: Option<JoinHandle<()>>,
    }

    fn open_watch_dir_handle(path: &Path) -> Option<SendHandle> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        Some(SendHandle(handle))
    }

    /// Has the window asked before the device of `dir` goes away. The open folder would otherwise
    /// keep Windows from ejecting the drive.
    fn notify_before_removal(dir: SendHandle) -> Option<HDEVNOTIFY> {
        let hwnd = DEVICE_NOTIFY_HWND.load(Ordering::Acquire);
        if hwnd == 0 {
            return None;
        }
        let filter = DEV_BROADCAST_HANDLE {
            dbch_size: std::mem::size_of::<DEV_BROADCAST_HANDLE>() as u32,
            dbch_devicetype: DBT_DEVTYP_HANDLE.0,
            dbch_handle: dir.0,
            ..Default::default()
        };
        unsafe {
            RegisterDeviceNotificationW(
                HANDLE(hwnd as *mut c_void),
                &filter as *const DEV_BROADCAST_HANDLE as *const c_void,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        }
        .ok()
    }

    fn run_dir_watch_loop(
        spec: WatchSpec,
        dir_handle: SendHandle,
        cancel_event: SendHandle,
        debounce: Arc<DebounceHub>,
        ready: Arc<(Mutex<usize>, Condvar)>,
    ) {
        let signal_ready = || {
            let (lock, cv) = &*ready;
            if let Ok(mut cnt) = lock.lock() {
                *cnt += 1;
                cv.notify_all();
            }
        };

        let dir_event = match unsafe { CreateEventW(None, true, false, None) } {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                signal_ready();
                unsafe {
                    let _ = CloseHandle(dir_handle.0);
                }
                return;
            }
        };

        let removal = notify_before_removal(dir_handle);
        let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;

        // 64 KiB DWORD-aligned notification buffer + heap-pinned OVERLAPPED
        let mut buf: Vec<u32> = vec![0u32; 16 * 1024];
        let mut overlapped = Box::new(OVERLAPPED::default());
        let mut armed_once = false;

        loop {
            unsafe {
                let _ = ResetEvent(dir_event);
            }
            *overlapped = OVERLAPPED {
                hEvent: dir_event,
                ..Default::default()
            };

            let read_res = unsafe {
                ReadDirectoryChangesW(
                    dir_handle.0,
                    buf.as_mut_ptr() as *mut c_void,
                    (buf.len() * 4) as u32,
                    spec.recursive,
                    notify_filter,
                    None,
                    Some(overlapped.as_mut()),
                    None,
                )
            };

            if !armed_once {
                armed_once = true;
                signal_ready();
            }

            if let Err(err) = read_res {
                if err.code() != ERROR_IO_PENDING.to_hresult() {
                    break;
                }
            }

            let wait_handles = [cancel_event.0, dir_event];
            let wait_res = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };

            if wait_res == WAIT_OBJECT_0 {
                // Cancel pending overlapped I/O and wait for kernel completion BEFORE dropping `buf`/`overlapped`!
                let mut dummy_bytes = 0u32;
                unsafe {
                    let _ = CancelIoEx(dir_handle.0, Some(overlapped.as_ref() as *const OVERLAPPED));
                    let _ = GetOverlappedResult(
                        dir_handle.0,
                        overlapped.as_ref(),
                        &mut dummy_bytes,
                        true,
                    );
                }
                break;
            }

            if wait_res != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                let mut dummy_bytes = 0u32;
                unsafe {
                    let _ = CancelIoEx(dir_handle.0, Some(overlapped.as_ref() as *const OVERLAPPED));
                    let _ = GetOverlappedResult(
                        dir_handle.0,
                        overlapped.as_ref(),
                        &mut dummy_bytes,
                        true,
                    );
                }
                break;
            }

            let mut transferred = 0u32;
            let ov_res = unsafe {
                GetOverlappedResult(dir_handle.0, overlapped.as_ref(), &mut transferred, false)
            };
            match ov_res {
                Ok(()) => {
                    if transferred == 0 {
                        // Kernel notification buffer overflowed: conservatively report change for watched kinds
                        debounce.record(spec.watch_audio, spec.watch_lyrics);
                    } else {
                        let byte_len = (transferred as usize).min(buf.len() * 4);
                        let byte_buf: &[u8] = unsafe {
                            std::slice::from_raw_parts(buf.as_ptr() as *const u8, byte_len)
                        };
                        let mut audio_hit = false;
                        let mut lyrics_hit = false;
                        let mut offset = 0usize;

                        while offset + 12 <= byte_buf.len() {
                            let next_offset = u32::from_le_bytes([
                                byte_buf[offset],
                                byte_buf[offset + 1],
                                byte_buf[offset + 2],
                                byte_buf[offset + 3],
                            ]) as usize;
                            let action = u32::from_le_bytes([
                                byte_buf[offset + 4],
                                byte_buf[offset + 5],
                                byte_buf[offset + 6],
                                byte_buf[offset + 7],
                            ]);
                            let name_bytes = u32::from_le_bytes([
                                byte_buf[offset + 8],
                                byte_buf[offset + 9],
                                byte_buf[offset + 10],
                                byte_buf[offset + 11],
                            ]) as usize;
                            let name_start = offset + 12;
                            let name_end = name_start.saturating_add(name_bytes).min(byte_buf.len());
                            let wide_units: Vec<u16> = byte_buf[name_start..name_end]
                                .chunks_exact(2)
                                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            let rel_name = String::from_utf16_lossy(&wide_units);
                            let is_dir_rm_or_ren = action == FILE_ACTION_REMOVED.0
                                || action == FILE_ACTION_RENAMED_OLD_NAME.0
                                || action == FILE_ACTION_RENAMED_NEW_NAME.0;
                            classify_watch_relative_path(
                                &spec,
                                is_dir_rm_or_ren,
                                &rel_name,
                                &mut audio_hit,
                                &mut lyrics_hit,
                            );

                            if next_offset == 0 {
                                break;
                            }
                            let Some(next_pos) = offset.checked_add(next_offset) else {
                                break;
                            };
                            if next_pos <= offset || next_pos >= byte_buf.len() {
                                break;
                            }
                            offset = next_pos;
                        }

                        if audio_hit || lyrics_hit {
                            debounce.record(audio_hit, lyrics_hit);
                        }
                    }
                }
                Err(err) => {
                    if err.code() == ERROR_OPERATION_ABORTED.to_hresult() {
                        break;
                    }
                    // Directory removed or handle invalidated — exit loop cleanly
                    break;
                }
            }
        }

        unsafe {
            if let Some(removal) = removal {
                let _ = UnregisterDeviceNotification(removal);
            }
            let _ = CloseHandle(dir_event);
            let _ = CloseHandle(dir_handle.0);
        }
    }

    impl LocalLibraryWatcher {
        pub fn start(
            specs: Vec<WatchSpec>,
            on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
        ) -> Option<Self> {
            let mut opened: Vec<(WatchSpec, SendHandle)> = Vec::with_capacity(specs.len());
            for spec in specs {
                if let Some(handle) = open_watch_dir_handle(&spec.path) {
                    opened.push((spec, handle));
                }
            }
            if opened.is_empty() {
                return None;
            }

            let cancel_raw = match unsafe { CreateEventW(None, true, false, None) } {
                Ok(h) if !h.is_invalid() => h,
                _ => {
                    for (_, h) in opened {
                        unsafe {
                            let _ = CloseHandle(h.0);
                        }
                    }
                    return None;
                }
            };
            let cancel_event = SendHandle(cancel_raw);
            let debounce = DebounceHub::new();

            let disp_hub = Arc::clone(&debounce);
            let disp_cb = Arc::clone(&on_change);
            let dispatcher = std::thread::Builder::new()
                .name("amlight-watch-debounce".to_string())
                .spawn(move || {
                    let mut g = disp_hub.state.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if g.stop {
                            break;
                        }
                        if let Some(dl) = g.deadline {
                            let now = Instant::now();
                            if now >= dl {
                                let ev = std::mem::take(&mut g.pending);
                                g.deadline = None;
                                g.first_event_at = None;
                                drop(g);
                                if ev.audio_changed || ev.lyrics_changed {
                                    (disp_cb)(ev);
                                }
                                g = disp_hub.state.lock().unwrap_or_else(|e| e.into_inner());
                            } else {
                                let (ng, _) = disp_hub
                                    .cv
                                    .wait_timeout(g, dl.saturating_duration_since(now))
                                    .unwrap_or_else(|e| e.into_inner());
                                g = ng;
                            }
                        } else {
                            g = disp_hub.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                })
                .ok();

            let expected_workers = opened.len();
            let ready = Arc::new((Mutex::new(0usize), Condvar::new()));
            let mut workers = Vec::with_capacity(expected_workers);

            for (idx, (spec, handle)) in opened.into_iter().enumerate() {
                let hub = Arc::clone(&debounce);
                let rdy = Arc::clone(&ready);
                let spawn_res = std::thread::Builder::new()
                    .name(format!("amlight-dir-watch-{idx}"))
                    .spawn(move || {
                        run_dir_watch_loop(spec, handle, cancel_event, hub, rdy);
                    });
                match spawn_res {
                    Ok(jh) => workers.push(jh),
                    Err(_) => {
                        unsafe {
                            let _ = CloseHandle(handle.0);
                        }
                        let (lock, cv) = &*ready;
                        if let Ok(mut cnt) = lock.lock() {
                            *cnt += 1;
                            cv.notify_all();
                        }
                    }
                }
            }

            // Wait briefly (up to 150ms) for all worker threads to issue their initial ReadDirectoryChangesW
            {
                let (lock, cv) = &*ready;
                let deadline = Instant::now() + Duration::from_millis(150);
                let mut cnt = lock.lock().unwrap_or_else(|e| e.into_inner());
                while *cnt < expected_workers {
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let (nc, _) = cv
                        .wait_timeout(cnt, deadline.saturating_duration_since(now))
                        .unwrap_or_else(|e| e.into_inner());
                    cnt = nc;
                }
            }

            if workers.is_empty() {
                debounce.stop();
                if let Some(d) = dispatcher {
                    let _ = d.join();
                }
                unsafe {
                    let _ = CloseHandle(cancel_event.0);
                }
                return None;
            }

            Some(Self {
                cancel_event,
                debounce,
                workers,
                dispatcher,
            })
        }

        /// `false` once a folder stopped being watched, as after its drive was unplugged.
        pub fn is_complete(&self) -> bool {
            self.workers.iter().all(|w| !w.is_finished())
        }

        pub fn stop(mut self) {
            unsafe {
                let _ = SetEvent(self.cancel_event.0);
            }
            self.debounce.stop();
            for jh in self.workers.drain(..) {
                let _ = jh.join();
            }
            if let Some(disp) = self.dispatcher.take() {
                let _ = disp.join();
            }
            unsafe {
                let _ = CloseHandle(self.cancel_event.0);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_watcher {
    use super::*;

    pub struct LocalLibraryWatcher;

    impl LocalLibraryWatcher {
        pub fn start(
            _specs: Vec<WatchSpec>,
            _on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
        ) -> Option<Self> {
            None
        }

        pub fn is_complete(&self) -> bool {
            true
        }

        pub fn stop(self) {}
    }
}

use win_watcher::LocalLibraryWatcher;

#[derive(Default)]
pub(super) struct WatcherManagerState {
    pub(super) specs: Vec<WatchSpec>,
    pub(super) active: Option<LocalLibraryWatcher>,
}

pub(super) static WATCHER_MANAGER: Lazy<Mutex<WatcherManagerState>> =
    Lazy::new(|| Mutex::new(WatcherManagerState::default()));
/// The window that hears about drives that are about to be removed.
static DEVICE_NOTIFY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn set_device_notify_window(hwnd: isize) {
    DEVICE_NOTIFY_HWND.store(hwnd, Ordering::Release);
}

/// Whether an enabled source is on one of the drives in `drive_mask` (bit 0 is `A:`).
pub fn has_source_on_drives(sources: &[LocalNasSource], drive_mask: u32) -> bool {
    sources.iter().filter(|s| s.enabled && s.kind == LocalSourceKind::LocalFolder).any(|s| {
        let key = canonical_path_key(&normalize_local_or_smb_path(&s.path_or_url));
        match key.as_bytes() {
            [drive @ b'a'..=b'z', b':', ..] => drive_mask & (1 << (drive - b'a')) != 0,
            _ => false,
        }
    })
}

pub(super) static WATCHER_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Starts or updates the native real-time directory watcher covering all enabled `LocalFolder`
/// music sources, configured lyrics directories, default `%LOCALAPPDATA%\AMLight\lyrics`, and
/// discovered sibling `Lyrics/` / `LRC/` / `歌词/` folders.
///
/// - No-op if the normalized watch specs are unchanged and the watcher is already running.
/// - Cleanly cancels and joins old watcher threads before spawning updated watchers.
pub fn start_or_update_watcher(
    sources: &[LocalNasSource],
    lyrics_dirs: &[String],
    on_change: Arc<dyn Fn(WatchEvent) + Send + Sync>,
) {
    let new_specs = build_watch_specs(sources, lyrics_dirs);
    let mut mgr = WATCHER_MANAGER.lock().unwrap_or_else(|e| e.into_inner());

    let running = mgr.active.as_ref().is_some_and(LocalLibraryWatcher::is_complete);
    if mgr.specs == new_specs && (running || (mgr.active.is_none() && new_specs.is_empty())) {
        return;
    }

    if let Some(old) = mgr.active.take() {
        WATCHER_ACTIVE.store(false, Ordering::Release);
        old.stop();
    }

    if new_specs.is_empty() {
        mgr.specs.clear();
        WATCHER_ACTIVE.store(false, Ordering::Release);
        return;
    }

    let started = LocalLibraryWatcher::start(new_specs.clone(), on_change);
    let is_active = started.is_some();
    mgr.specs = new_specs;
    mgr.active = started;
    WATCHER_ACTIVE.store(is_active, Ordering::Release);
}

/// Stops all active native directory watcher threads and releases OS handles cleanly.
pub fn stop_watcher() {
    let mut mgr = WATCHER_MANAGER.lock().unwrap_or_else(|e| e.into_inner());
    mgr.specs.clear();
    WATCHER_ACTIVE.store(false, Ordering::Release);
    if let Some(old) = mgr.active.take() {
        old.stop();
    }
}

/// Returns `true` while at least one native real-time directory watcher thread is active.
pub fn is_watcher_active() -> bool {
    WATCHER_ACTIVE.load(Ordering::Acquire)
}

// Pure byte-slice wrappers for unit tests
#[cfg(test)]
pub(super) fn parse_flac_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_flac_reader(&mut cur, bytes.len() as u64)
}

#[cfg(test)]
pub(super) fn parse_wav_bytes(bytes: &[u8]) -> ParsedAudioMeta {
    let mut cur = std::io::Cursor::new(bytes);
    parse_wav_reader(&mut cur, bytes.len() as u64)
}

