use super::*;

// ============================================================================
// WebDAV Client & Pure-Rust Namespace-Agnostic XML PROPFIND Parser
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WebDavEntry {
    pub(super) href: String,
    pub(super) is_collection: bool,
    pub(super) content_length: u64,
    pub(super) display_name: Option<String>,
}

pub(super) fn webdav_basic_auth_header(source: &LocalNasSource) -> Option<String> {
    if source.username.is_empty() && source.password.is_empty() {
        return None;
    }
    let creds = format!("{}:{}", source.username, source.password);
    Some(format!(
        "Basic {}",
        general_purpose::STANDARD.encode(creds.as_bytes())
    ))
}

pub(super) fn unescape_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded: Option<char> = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => {
                    ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

pub(super) fn xml_local_name(raw_tag_name: &str) -> &str {
    let trimmed = raw_tag_name.trim().trim_start_matches('/').trim_end_matches('/');
    match trimmed.rsplit_once(':') {
        Some((_, local)) => local,
        None => trimmed,
    }
}

/// Finds the end index (`>`) of an XML tag starting at `<` while respecting quotes.
pub(super) fn find_xml_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut quote: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Extracts inner XML slices for every top-level element whose namespace-stripped local name
/// equals `target_local` (case-insensitive).
pub(super) fn extract_xml_blocks_by_local_name<'a>(xml: &'a str, target_local: &str) -> Vec<&'a str> {
    let bytes = xml.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut block_start = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments
        if xml[i..].starts_with("<!--") {
            if let Some(end) = xml[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        // Skip CDATA
        if xml[i..].starts_with("<![CDATA[") {
            if let Some(end) = xml[i + 9..].find("]]>") {
                i += 9 + end + 3;
                continue;
            }
            break;
        }
        // Skip processing instructions & doctype
        if xml[i..].starts_with("<?") || xml[i..].starts_with("<!") {
            if let Some(end) = find_xml_tag_end(bytes, i) {
                i = end + 1;
                continue;
            }
            break;
        }

        let Some(end) = find_xml_tag_end(bytes, i) else {
            break;
        };
        let inside = xml[i + 1..end].trim();
        let is_closing = inside.starts_with('/');
        let is_self_closing = !is_closing && inside.ends_with('/');
        let tag_token = inside
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let local = xml_local_name(tag_token);

        if local.eq_ignore_ascii_case(target_local) {
            if is_closing {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        out.push(&xml[block_start..i]);
                    }
                }
            } else if !is_self_closing {
                if depth == 0 {
                    block_start = end + 1;
                }
                depth += 1;
            }
        }
        i = end + 1;
    }

    out
}

pub(super) fn xml_has_tag_local_name(xml_fragment: &str, target_local: &str) -> bool {
    let bytes = xml_fragment.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if xml_fragment[i..].starts_with("<!--") {
            if let Some(end) = xml_fragment[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        let Some(end) = find_xml_tag_end(bytes, i) else {
            break;
        };
        let inside = xml_fragment[i + 1..end].trim();
        if !inside.starts_with('/') && !inside.starts_with('?') && !inside.starts_with('!') {
            let token = inside
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if xml_local_name(token).eq_ignore_ascii_case(target_local) {
                return true;
            }
        }
        i = end + 1;
    }
    false
}

pub(super) fn strip_cdata_and_unescape(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        return inner.to_string();
    }
    unescape_xml_entities(trimmed)
}

pub(super) fn parse_webdav_propfind_xml(xml: &str) -> Vec<WebDavEntry> {
    let mut entries = Vec::new();
    for resp_block in extract_xml_blocks_by_local_name(xml, "response") {
        let Some(href_raw) = extract_xml_blocks_by_local_name(resp_block, "href")
            .into_iter()
            .next()
        else {
            continue;
        };
        let href = strip_cdata_and_unescape(href_raw).trim().to_string();
        if href.is_empty() {
            continue;
        }

        let is_collection = extract_xml_blocks_by_local_name(resp_block, "resourcetype")
            .into_iter()
            .any(|rt| xml_has_tag_local_name(rt, "collection"));

        let content_length = extract_xml_blocks_by_local_name(resp_block, "getcontentlength")
            .into_iter()
            .next()
            .and_then(|s| strip_cdata_and_unescape(s).trim().parse::<u64>().ok())
            .unwrap_or(0);

        let display_name = extract_xml_blocks_by_local_name(resp_block, "displayname")
            .into_iter()
            .next()
            .map(strip_cdata_and_unescape)
            .and_then(|s| clean_tag_string(&s));

        entries.push(WebDavEntry {
            href,
            is_collection,
            content_length,
            display_name,
        });
    }
    entries
}

pub(super) fn normalize_url_path_key(url: &Url) -> String {
    let decoded = percent_decode_str(url.path()).decode_utf8_lossy();
    let trimmed = decoded.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(super) fn ensure_trailing_slash(url_str: &str) -> String {
    if url_str.ends_with('/') {
        url_str.to_string()
    } else {
        format!("{url_str}/")
    }
}

pub(super) async fn webdav_propfind(
    dir_url: &str,
    auth_header: Option<&str>,
    depth: &str,
) -> Result<Vec<WebDavEntry>, String> {
    let method = reqwest::Method::from_bytes(b"PROPFIND")
        .map_err(|e| format!("构造 PROPFIND 方法失败: {e}"))?;
    const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:resourcetype/>
    <d:getcontentlength/>
    <d:displayname/>
  </d:prop>
</d:propfind>"#;

    let mut req = LOCAL_HTTP
        .request(method, dir_url)
        .header("Depth", depth)
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(BODY);
    if let Some(auth) = auth_header {
        req = req.header("Authorization", auth);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("WebDAV 请求失败: {}", e.without_url()))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        crate::logger::warn("webdav", &format!("sign-in refused: HTTP {}", status.as_u16()));
        return Err("用户名或密码错误".to_string());
    }
    if !(status.is_success() || status.as_u16() == 207) {
        return Err(format!("服务器返回错误（{}）", status.as_u16()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取 WebDAV XML 失败: {}", e.without_url()))?;
    crate::perf_monitor::record_net_rx(text.len() as u64);
    Ok(parse_webdav_propfind_xml(&text))
}

pub(super) fn build_webdav_track_id(source_id: &str, rel_path: &str) -> String {
    let clean_rel = rel_path.trim_start_matches('/');
    let encoded = utf8_percent_encode(clean_rel, NON_ALPHANUMERIC).to_string();
    format!("webdav:{source_id}:{encoded}")
}

pub(super) fn webdav_join_rel_path(base_url: &str, rel_path: &str) -> Result<String, String> {
    let mut url =
        Url::parse(&ensure_trailing_slash(base_url)).map_err(|e| format!("无效 WebDAV URL: {e}"))?;
    let clean_rel = rel_path.trim_start_matches('/');
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| "WebDAV URL 不支持路径拼接".to_string())?;
        segs.pop_if_empty();
        for seg in clean_rel.split('/') {
            if !seg.is_empty() {
                segs.push(seg);
            }
        }
    }
    Ok(url.to_string())
}

pub(super) async fn scan_webdav_source(source: &LocalNasSource) -> Result<Vec<TrackRecord>, String> {
    let base_clean = normalize_http_base_url(&source.path_or_url);
    let root_url_str = ensure_trailing_slash(&base_clean);
    let root_url =
        Url::parse(&root_url_str).map_err(|e| format!("WebDAV 地址无效: {e}"))?;
    let root_path_key = normalize_url_path_key(&root_url);

    let auth_header = webdav_basic_auth_header(source);
    if let Some(ref auth) = auth_header {
        register_artwork_auth_header(&base_clean, "Authorization", auth);
    }

    let max_depth = if source.recursive { MAX_WEBDAV_DEPTH } else { 0 };
    let mut visited_dirs: HashSet<String> = HashSet::new();
    visited_dirs.insert(root_path_key.clone());

    let mut queue: Vec<(Url, usize)> = vec![(root_url.clone(), 0)];
    let mut all_records: Vec<TrackRecord> = Vec::new();
    let src_name = source_display_name(source);

    // Listings that have arrived, the next one last.
    let mut listed: Vec<(Url, usize, Result<Vec<WebDavEntry>, String>)> = Vec::new();
    while all_records.len() < MAX_WEBDAV_FILES {
        if listed.is_empty() {
            let batch = queue.split_off(queue.len().saturating_sub(WEBDAV_CONCURRENCY));
            let auth = auth_header.as_deref();
            listed = crate::http_client::join_ordered(batch.into_iter().map(|(url, depth)| async move {
                let mut res = webdav_propfind(url.as_str(), auth, "1").await;
                if res.is_err() && depth > 0 {
                    res = webdav_propfind(url.as_str(), auth, "1").await;
                }
                (url, depth, res)
            }))
            .await;
        }
        let Some((dir_url, depth, listing)) = listed.pop() else {
            break;
        };
        let entries = match listing {
            Ok(v) => v,
            Err(e) if depth == 0 => return Err(e),
            Err(e) => {
                // With the server gone the rest would fail one by one, and what was read so far
                // would pass for the whole library.
                webdav_propfind(root_url.as_str(), auth_header.as_deref(), "0").await?;
                crate::logger::warn("local", &format!("WebDAV folder left out: {e}"));
                continue;
            }
        };

        let cur_dir_key = normalize_url_path_key(&dir_url);
        let folder_name = cur_dir_key
            .rsplit('/')
            .find(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| src_name.clone());
        let folder_id = format!(
            "wdv-{}-{}",
            source.id,
            &md5_hex(cur_dir_key.as_bytes())[..12]
        );

        let album_name = if is_disc_subfolder_name(&folder_name) {
            cur_dir_key
                .rsplit('/')
                .filter(|s| !s.is_empty())
                .nth(1)
                .unwrap_or(&folder_name)
                .to_string()
        } else {
            folder_name.clone()
        };

        let mut folder_cover_url: Option<String> = None;
        let mut dir_audio_items: Vec<(Url, String, u64)> = Vec::new();

        for entry in entries {
            let Ok(mut resolved) = dir_url.join(&entry.href) else {
                continue;
            };
            // Preserve HTTPS behind reverse-proxied WebDAV servers that emit `http://` hrefs
            if root_url.scheme() == "https"
                && resolved.scheme() == "http"
                && resolved.host_str() == root_url.host_str()
            {
                let _ = resolved.set_scheme("https");
                if resolved.port().is_none() {
                    let _ = resolved.set_port(root_url.port());
                }
            }
            let entry_key = normalize_url_path_key(&resolved);
            // Skip self-directory returned by PROPFIND Depth: 1
            if entry_key == cur_dir_key {
                continue;
            }

            if entry.is_collection {
                if depth < max_depth
                    && visited_dirs.len() < MAX_WEBDAV_FOLDERS
                    && visited_dirs.insert(entry_key)
                {
                    if let Ok(sub_url) = Url::parse(&ensure_trailing_slash(resolved.as_str())) {
                        queue.push((sub_url, depth + 1));
                    }
                }
                continue;
            }

            let file_name = entry_key
                .rsplit('/')
                .next()
                .map(|s| s.to_string())
                .or(entry.display_name)
                .unwrap_or_default();
            if file_name.is_empty() {
                continue;
            }

            let lower_name = file_name.to_ascii_lowercase();
            if folder_cover_url.is_none()
                && SIDECAR_ARTWORK_NAMES.iter().any(|&c| c == lower_name)
            {
                folder_cover_url = Some(resolved.to_string());
                continue;
            }

            let ext = Path::new(&file_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_audio_extension(&ext) {
                dir_audio_items.push((resolved, file_name, entry.content_length));
            }
        }

        for (item_url, file_name, content_len) in dir_audio_items {
            if all_records.len() >= MAX_WEBDAV_FILES {
                break;
            }
            let item_key = normalize_url_path_key(&item_url);
            let rel_path = item_key
                .strip_prefix(&root_path_key)
                .unwrap_or(&item_key)
                .trim_start_matches('/');
            let ext = Path::new(&file_name)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let stem = Path::new(&file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name);
            let (track_no, fn_artist, fn_title) = parse_filename_fallback(stem);
            let track_id = build_webdav_track_id(&source.id, rel_path);
            let codec = codec_from_ext(&ext);
            let mut audio_traits = Vec::new();
            if matches!(ext.as_str(), "flac" | "alac" | "wav") {
                audio_traits.push("lossless".to_string());
            }

            let track = AgentTrackInput {
                id: track_id,
                catalog_id: None,
                kind: Some("local-song".to_string()),
                name: fn_title,
                artist_name: fn_artist.unwrap_or_else(|| src_name.clone()),
                album_name: album_name.clone(),
                duration_sec: 0.0,
                artwork_url: folder_cover_url.clone(),
                audio_traits,
            };

            let rec = TrackRecord {
                track,
                source_id: source.id.clone(),
                source_kind: LocalSourceKind::WebDav,
                file_ext: ext,
                codec,
                bitrate_kbps: 0,
                sample_rate: 0,
                bit_depth: 0,
                track_number: track_no,
                disc_number: disc_subfolder_number(&folder_name),
                album_artist: None,
                compilation: false,
                file_size_bytes: content_len,
                mtime_secs: 0,
                folder_id: folder_id.clone(),
                folder_name: folder_name.clone(),
                folder_kind: "webdav-folder".to_string(),
                album_from_tag: false,
                local_path: None,
                webdav_url: Some(item_url.to_string()),
                clip: None,
            };
            store_track_record(&rec);
            all_records.push(rec);
        }
    }

    Ok(all_records)
}

// ============================================================================
// Subsonic / OpenSubsonic / Navidrome Client
// ============================================================================

pub(super) fn normalize_subsonic_base_url(raw: &str) -> String {
    let mut base = normalize_http_base_url(raw);
    if let Some(stripped) = base.strip_suffix("/rest") {
        base = stripped.trim_end_matches('/').to_string();
    }
    base
}

pub(super) fn generate_subsonic_salt() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5A5A_1234_5678);
    let seq = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let h = md5_hex(format!("{nanos}-{seq}-amlight").as_bytes());
    h[..8].to_string()
}

pub(super) fn deterministic_cover_salt(source_id: &str) -> String {
    let h = md5_hex(format!("cover-art-salt:{source_id}").as_bytes());
    h[..8].to_string()
}

pub(super) fn build_subsonic_url_with_salt(
    base_raw: &str,
    username: &str,
    password: &str,
    salt: &str,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<String, String> {
    let base = normalize_subsonic_base_url(base_raw);
    let ep = endpoint.trim_start_matches('/');
    let full = format!("{base}/rest/{ep}");
    let mut url = Url::parse(&full).map_err(|e| format!("Subsonic 地址无效: {e}"))?;
    let token = md5_hex(format!("{password}{salt}").as_bytes());

    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("u", username);
        qp.append_pair("t", &token);
        qp.append_pair("s", salt);
        qp.append_pair("v", SUBSONIC_API_VERSION);
        qp.append_pair("c", SUBSONIC_CLIENT_NAME);
        qp.append_pair("f", "json");
        for &(k, v) in extra_params {
            qp.append_pair(k, v);
        }
    }

    Ok(url.to_string())
}

pub(super) fn build_subsonic_url(
    source: &LocalNasSource,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<String, String> {
    let salt = generate_subsonic_salt();
    build_subsonic_url_with_salt(
        &source.path_or_url,
        &source.username,
        &source.password,
        &salt,
        endpoint,
        extra_params,
    )
}

pub(super) fn build_subsonic_cover_url(source: &LocalNasSource, cover_id: &str) -> Option<String> {
    let cid = cover_id.trim();
    if cid.is_empty() {
        return None;
    }
    let salt = deterministic_cover_salt(&source.id);
    build_subsonic_url_with_salt(
        &source.path_or_url,
        &source.username,
        &source.password,
        &salt,
        "getCoverArt.view",
        &[("id", cid), ("size", "600")],
    )
    .ok()
}

pub(super) fn parse_subsonic_envelope(json: &Value) -> Result<&Value, String> {
    let inner = json
        .get("subsonic-response")
        .ok_or_else(|| "Subsonic 响应缺少 subsonic-response 字段".to_string())?;
    let status = inner
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("failed");
    if status.eq_ignore_ascii_case("ok") {
        return Ok(inner);
    }
    let code = inner
        .pointer("/error/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let msg = inner
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("Subsonic 请求失败");
    Err(format!("Subsonic 错误 ({code}): {msg}"))
}

pub(super) async fn subsonic_get_json(
    source: &LocalNasSource,
    endpoint: &str,
    extra_params: &[(&str, &str)],
) -> Result<Value, String> {
    let url = build_subsonic_url(source, endpoint, extra_params)?;
    // The address holds what is needed to sign in, so no error may repeat it.
    let resp = LOCAL_HTTP
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Subsonic 连接失败: {}", e.without_url()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Subsonic 返回 HTTP {}", status.as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("解析 Subsonic JSON 失败: {}", e.without_url()))?;
    crate::perf_monitor::record_net_rx(bytes.len() as u64);
    let val: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("解析 Subsonic JSON 失败: {e}"))?;
    let _ = parse_subsonic_envelope(&val)?;
    Ok(val)
}

pub(super) fn json_str_or_num(v: &Value, key: &str) -> Option<String> {
    let f = v.get(key)?;
    if let Some(s) = f.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    } else if let Some(n) = f.as_i64() {
        return Some(n.to_string());
    } else if let Some(n) = f.as_u64() {
        return Some(n.to_string());
    }
    None
}

pub(super) fn json_u32(v: &Value, key: &str) -> u32 {
    v.get(key)
        .and_then(|x| {
            x.as_u64()
                .or_else(|| x.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0) as u32
}

pub(super) fn json_f64(v: &Value, key: &str) -> f64 {
    v.get(key)
        .and_then(|x| {
            x.as_f64()
                .or_else(|| x.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .unwrap_or(0.0)
}

pub(super) fn parse_subsonic_song(source: &LocalNasSource, v: &Value) -> Option<AgentTrackInput> {
    let song_id = json_str_or_num(v, "id")?;
    let title = json_str_or_num(v, "title").unwrap_or_else(|| "未知曲目".to_string());
    let artist = json_str_or_num(v, "artist").unwrap_or_else(|| "未知艺人".to_string());
    let album = json_str_or_num(v, "album").unwrap_or_else(|| "未知专辑".to_string());
    let duration_sec = json_f64(v, "duration");
    let cover_url = json_str_or_num(v, "coverArt")
        .or_else(|| json_str_or_num(v, "albumId"))
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let suffix = json_str_or_num(v, "suffix")
        .unwrap_or_else(|| "mp3".to_string())
        .to_ascii_lowercase();
    let bitrate_kbps = json_u32(v, "bitRate");
    let sample_rate = json_u32(v, "samplingRate");
    let bit_depth = json_u32(v, "bitDepth");
    let track_no = json_u32(v, "track");

    let mut audio_traits = Vec::new();
    if matches!(suffix.as_str(), "flac" | "alac" | "wav" | "aiff") {
        audio_traits.push("lossless".to_string());
        if sample_rate > 48_000 || bit_depth >= 24 {
            audio_traits.push("hi-res-lossless".to_string());
        }
    }

    let full_id = format!("subsonic:{}:{song_id}", source.id);
    let track = AgentTrackInput {
        id: full_id.clone(),
        catalog_id: Some(song_id),
        kind: Some("local-song".to_string()),
        name: title,
        artist_name: artist,
        album_name: album,
        duration_sec,
        artwork_url: cover_url,
        audio_traits,
    };

    let file_size_bytes = v
        .get("size")
        .and_then(|sv| {
            sv.as_u64()
                .or_else(|| sv.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .unwrap_or(0);

    let rec = TrackRecord {
        track: track.clone(),
        source_id: source.id.clone(),
        source_kind: LocalSourceKind::Subsonic,
        file_ext: suffix.clone(),
        codec: codec_from_ext(&suffix),
        bitrate_kbps,
        sample_rate,
        bit_depth,
        track_number: if track_no > 0 { Some(track_no) } else { None },
        disc_number: None,
        album_artist: None,
        compilation: false,
        file_size_bytes,
        mtime_secs: 0,
        folder_id: String::new(),
        folder_name: source_display_name(source),
        folder_kind: "subsonic-album".to_string(),
        album_from_tag: true,
        local_path: None,
        webdav_url: None,
        clip: None,
    };
    store_track_record(&rec);
    Some(track)
}

pub(super) fn parse_subsonic_album_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let album_id = json_str_or_num(v, "id")?;
    let title = json_str_or_num(v, "name")
        .or_else(|| json_str_or_num(v, "title"))
        .unwrap_or_else(|| "未知专辑".to_string());
    let artist = json_str_or_num(v, "artist").unwrap_or_else(|| source_display_name(source));
    let song_count = json_u32(v, "songCount");
    let year = json_u32(v, "year");
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));

    let subtitle = if year > 0 {
        format!("{artist} · {year}")
    } else if song_count > 0 {
        format!("{artist} · {song_count} 首")
    } else {
        artist
    };

    Some(LocalCard {
        id: format!("{}:{album_id}", source.id),
        kind: "subsonic-album".to_string(),
        title,
        subtitle,
        description: source_display_name(source),
        artwork_url: cover,
        badge: Some("Subsonic".to_string()),
        track_input: None,
    })
}

pub(super) fn parse_subsonic_artist_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let artist_id = json_str_or_num(v, "id")?;
    let name = json_str_or_num(v, "name").unwrap_or_else(|| "未知艺人".to_string());
    let album_count = json_u32(v, "albumCount");
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let subtitle = if album_count > 0 {
        format!("{album_count} 张专辑")
    } else {
        source_display_name(source)
    };
    Some(LocalCard {
        id: format!("{}:{artist_id}", source.id),
        kind: "subsonic-artist".to_string(),
        title: name,
        subtitle,
        description: source_display_name(source),
        artwork_url: cover,
        badge: Some("艺人".to_string()),
        track_input: None,
    })
}

pub(super) fn parse_subsonic_playlist_card(source: &LocalNasSource, v: &Value) -> Option<LocalCard> {
    let pl_id = json_str_or_num(v, "id")?;
    let name = json_str_or_num(v, "name").unwrap_or_else(|| "Subsonic 播放列表".to_string());
    let song_count = json_u32(v, "songCount");
    let comment = json_str_or_num(v, "comment").unwrap_or_default();
    let cover = json_str_or_num(v, "coverArt")
        .and_then(|cid| build_subsonic_cover_url(source, &cid));
    let subtitle = if song_count > 0 {
        format!("{song_count} 首曲目 · {}", source_display_name(source))
    } else {
        source_display_name(source)
    };
    Some(LocalCard {
        id: format!("{}:{pl_id}", source.id),
        kind: "subsonic-playlist".to_string(),
        title: name,
        subtitle,
        description: comment,
        artwork_url: cover,
        badge: Some("播放列表".to_string()),
        track_input: None,
    })
}

#[derive(Clone, Default)]
pub(super) struct SubsonicSourceData {
    pub(super) albums: Vec<LocalCard>,
    pub(super) artists: Vec<LocalCard>,
    pub(super) playlists: Vec<LocalCard>,
    pub(super) songs: Vec<AgentTrackInput>,
}

pub(super) async fn fetch_subsonic_source_home(source: &LocalNasSource) -> Result<SubsonicSourceData, String> {
    let (newest_res, recent_res, artists_res, playlists_res, random_res) = tokio::join!(
        subsonic_get_json(source, "getAlbumList2.view", &[("type", "newest"), ("size", "40")]),
        subsonic_get_json(source, "getAlbumList2.view", &[("type", "recent"), ("size", "20")]),
        subsonic_get_json(source, "getArtists.view", &[]),
        subsonic_get_json(source, "getPlaylists.view", &[]),
        subsonic_get_json(source, "getRandomSongs.view", &[("size", "24")]),
    );

    // If every single call failed, surface the primary error
    if newest_res.is_err() && artists_res.is_err() && playlists_res.is_err() {
        return Err(newest_res
            .err()
            .or_else(|| artists_res.err())
            .unwrap_or_else(|| "Subsonic 连接失败".to_string()));
    }

    let mut data = SubsonicSourceData::default();
    let mut seen_albums: HashSet<String> = HashSet::new();

    for res in [newest_res, recent_res] {
        if let Ok(val) = res {
            if let Some(arr) = val
                .pointer("/subsonic-response/albumList2/album")
                .and_then(Value::as_array)
            {
                for item in arr {
                    if let Some(card) = parse_subsonic_album_card(source, item) {
                        if seen_albums.insert(card.id.clone()) {
                            data.albums.push(card);
                        }
                    }
                }
            }
        }
    }

    if let Ok(val) = artists_res {
        if let Some(indices) = val
            .pointer("/subsonic-response/artists/index")
            .and_then(Value::as_array)
        {
            for idx in indices {
                if let Some(arr) = idx.get("artist").and_then(Value::as_array) {
                    for a in arr {
                        if let Some(card) = parse_subsonic_artist_card(source, a) {
                            data.artists.push(card);
                        }
                    }
                }
            }
        }
    }

    if let Ok(val) = playlists_res {
        if let Some(arr) = val
            .pointer("/subsonic-response/playlists/playlist")
            .and_then(Value::as_array)
        {
            for pl in arr {
                if let Some(card) = parse_subsonic_playlist_card(source, pl) {
                    data.playlists.push(card);
                }
            }
        }
    }

    if let Ok(val) = random_res {
        if let Some(arr) = val
            .pointer("/subsonic-response/randomSongs/song")
            .and_then(Value::as_array)
        {
            for s in arr {
                if let Some(tr) = parse_subsonic_song(source, s) {
                    data.songs.push(tr);
                }
            }
        }
    }

    Ok(data)
}

pub(super) fn split_prefixed_source_and_item<'a>(
    sources: &'a [LocalNasSource],
    prefix: &str,
    full: &'a str,
) -> Option<(&'a LocalNasSource, &'a str)> {
    let stripped = if prefix.is_empty() {
        full
    } else {
        full.strip_prefix(prefix)?
    };
    // First match longest exact `source.id:` prefix so even custom source IDs containing `:` resolve cleanly
    let mut best: Option<(&LocalNasSource, &str)> = None;
    for src in sources {
        if let Some(rest) = stripped.strip_prefix(&src.id) {
            if let Some(item_id) = rest.strip_prefix(':') {
                if best.is_none_or(|(prev, _)| src.id.len() > prev.id.len()) {
                    best = Some((src, item_id));
                }
            }
        }
    }
    if best.is_some() {
        return best;
    }
    // Fallback split on first `:`
    let (sid, item_id) = stripped.split_once(':')?;
    sources
        .iter()
        .find(|s| s.id == sid)
        .map(|s| (s, item_id))
}

// ============================================================================
// Shelf & Bundle Builders
// ============================================================================

pub(super) fn card_to_editorial_item(card: &LocalCard) -> EditorialItem {
    EditorialItem {
        id: card.id.clone(),
        kind: card.kind.clone(),
        play_kind: card.kind.clone(),
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        badge: card.badge.clone().unwrap_or_default(),
        artwork_url: card.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "local".to_string(),
    }
}

pub(super) fn track_to_editorial_item(track: &AgentTrackInput) -> EditorialItem {
    let badge = if track.audio_traits.iter().any(|t| t == "hi-res-lossless") {
        "Hi-Res".to_string()
    } else if track.audio_traits.iter().any(|t| t == "lossless") {
        "无损".to_string()
    } else {
        "本地".to_string()
    };
    EditorialItem {
        id: track.id.clone(),
        kind: "local-song".to_string(),
        play_kind: "local-song".to_string(),
        title: track.name.clone(),
        subtitle: if track.album_name.is_empty() {
            track.artist_name.clone()
        } else {
            format!("{} · {}", track.artist_name, track.album_name)
        },
        badge,
        artwork_url: track.artwork_url.clone().unwrap_or_default(),
        motion_video_url: None,
        motion_tall_video_url: None,
        storefront: "local".to_string(),
    }
}

fn disc_and_track(rec: &TrackRecord) -> (u32, u32) {
    (rec.disc_number.unwrap_or(1), rec.track_number.unwrap_or(u32::MAX))
}

/// The artists a song is listed under. Tags with several artist values are joined by " / ", see
/// `audio_tags`; names such as "AC/DC" are written without the spaces.
fn artist_names(artist: &str) -> impl Iterator<Item = &str> {
    let whole = artist.trim();
    let parts = whole.split(" / ").map(str::trim).filter(|p| !p.is_empty());
    let several = parts.clone().nth(1).is_some();
    parts.filter(move |_| several).chain((!several).then_some(whole))
}

/// Order of the songs of one album.
fn album_order_cmp(a: &TrackRecord, b: &TrackRecord) -> std::cmp::Ordering {
    disc_and_track(a)
        .cmp(&disc_and_track(b))
        .then_with(|| a.track.name.cmp(&b.track.name))
}

fn main_artist_key(artist: &str) -> String {
    if is_unknown_artist_name(artist) {
        return String::new();
    }
    split_artist_parts(artist).into_iter().next().unwrap_or_default()
}

/// Owner of albums by several artists.
const VARIOUS_KEY: &str = "various";

fn album_artist_key(name: &str) -> String {
    if is_unknown_artist_name(name) {
        // "Various Artists", "群星" and the like.
        return VARIOUS_KEY.to_string();
    }
    main_artist_key(name)
}

/// Who an album belongs to, for each of the songs in `idxs`, which share an album name. Without an
/// album artist tag it is the artist all songs in the album's folder have in common, or the folder.
/// The folder also owns a compilation whose songs each name their own artist as the album artist.
fn album_owners(records: &[TrackRecord], idxs: &[usize]) -> Vec<String> {
    let tagged = |rec: &TrackRecord| match &rec.album_artist {
        Some(name) => Some(album_artist_key(name)),
        None => rec.compilation.then(|| VARIOUS_KEY.to_string()),
    };
    let folder = |rec: &TrackRecord| {
        let dir = rec.local_path.as_deref().and_then(Path::parent);
        match dir.filter(|_| is_disc_subfolder_name(&rec.folder_name)).and_then(Path::parent) {
            Some(album_dir) => canonical_path_key(album_dir),
            None => rec.folder_id.clone(),
        }
    };
    #[derive(Default)]
    struct Folder {
        tagged: HashSet<String>,
        artists: HashSet<String>,
        /// Some album artist is not just the artist of the song that names it.
        has_real_owner: bool,
        positions: HashMap<(u32, u32), String>,
        /// Two owners have a song at the same position, so these are several albums.
        clash: bool,
    }
    let mut folders: HashMap<String, Folder> = HashMap::new();
    for &i in idxs {
        let rec = &records[i];
        let f = folders.entry(folder(rec)).or_default();
        let artist = main_artist_key(&rec.track.artist_name);
        let Some(owner) = tagged(rec) else {
            f.artists.insert(artist);
            continue;
        };
        f.has_real_owner |= rec.album_artist.is_some() && owner != artist;
        if rec.track_number.is_some() {
            let first = f.positions.entry(disc_and_track(rec)).or_insert_with(|| owner.clone());
            f.clash |= *first != owner;
        }
        f.tagged.insert(owner);
    }
    let single = |set: &HashSet<String>| set.iter().next().filter(|_| set.len() == 1).cloned();
    idxs.iter()
        .map(|&i| {
            let key = folder(&records[i]);
            let f = &folders[&key];
            let compilation = f.tagged.len() > 1 && !f.has_real_owner && !f.clash;
            tagged(&records[i])
                .filter(|_| !compilation)
                .or_else(|| single(&f.tagged))
                .or_else(|| single(&f.artists).filter(|_| !compilation))
                .unwrap_or_else(|| format!("folder {key}"))
        })
        .collect()
}

/// Songs per album. Albums of the same name are kept apart when their album artists differ or, for
/// songs without that tag, when two owners have a song at the same position. The key of an album
/// whose name is unique is just the name.
fn group_by_album(records: &[TrackRecord]) -> HashMap<String, Vec<usize>> {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, rec) in records.iter().enumerate() {
        by_name
            .entry(rec.track.album_name.trim().to_ascii_lowercase())
            .or_default()
            .push(idx);
    }
    let mut groups: HashMap<String, Vec<usize>> = HashMap::with_capacity(by_name.len());
    for (name, idxs) in by_name {
        if is_generic_album_name(&name) {
            groups.insert(name, idxs);
            continue;
        }
        let owners = album_owners(records, &idxs);
        let mut tagged_owner: Option<&str> = None;
        let mut positions: HashMap<(u32, u32), &str> = HashMap::new();
        let split = idxs.iter().zip(&owners).any(|(&i, owner)| {
            let rec = &records[i];
            if (rec.album_artist.is_some() || rec.compilation)
                && *tagged_owner.get_or_insert(owner) != *owner
            {
                return true;
            }
            rec.track_number.is_some()
                && *positions.entry(disc_and_track(rec)).or_insert(owner) != *owner
        });
        if !split {
            groups.insert(name, idxs);
            continue;
        }
        for (i, owner) in idxs.into_iter().zip(owners) {
            groups.entry(format!("{name}\u{1f}{owner}")).or_default().push(i);
        }
    }
    groups
}

/// The artist shown on an album card.
fn album_display_artist(records: &[TrackRecord], songs: &[usize]) -> String {
    const VARIOUS: &str = "群星";
    let mut tagged = songs.iter().filter_map(|&i| records[i].album_artist.as_deref());
    if let Some(name) = tagged.next() {
        let owner = album_artist_key(name);
        if tagged.all(|other| album_artist_key(other) == owner) {
            return name.to_string();
        }
    }
    let artists: HashSet<&str> = songs.iter().map(|&i| records[i].track.artist_name.as_str()).collect();
    let main: HashSet<String> = artists.iter().map(|a| main_artist_key(a)).collect();
    if main.len() > 2 || songs.iter().any(|&i| records[i].compilation) {
        return VARIOUS.to_string();
    }
    if main.len() == 1 {
        // Guests make a name longer: `A`, `A / B`, `A feat. C`.
        if let Some(name) = artists.iter().min_by_key(|a| (a.len(), **a)) {
            return name.to_string();
        }
    }
    songs
        .first()
        .map_or_else(|| "未知艺人".to_string(), |&i| records[i].track.artist_name.clone())
}

pub(super) fn build_snapshot(
    sources: &[LocalNasSource],
    fingerprint: String,
    mut records: Vec<TrackRecord>,
    mut local_playlists: Vec<PlaylistRecord>,
    subsonic_per_source: Vec<(String, SubsonicSourceData)>,
    warnings: Vec<String>,
) -> CachedSnapshot {
    let enabled_sources: Vec<&LocalNasSource> = sources.iter().filter(|s| s.enabled).collect();
    let user_library = user_library();
    if !user_library.excluded.is_empty() {
        records.retain(|r| !user_library.excluded.contains(&r.track.id));
    }

    // Propagate covers to coverless album siblings before building albums/artists/folders/songs
    inherit_album_sibling_artwork(&mut records);

    // Sync any newly inherited covers into M3U playlist tracks & card covers as well
    if !local_playlists.is_empty() {
        let art_by_id: HashMap<&str, &str> = records
            .iter()
            .filter_map(|r| {
                r.track
                    .artwork_url
                    .as_deref()
                    .map(|u| (r.track.id.as_str(), u))
            })
            .collect();
        for pl in &mut local_playlists {
            for tr in &mut pl.tracks {
                if tr.artwork_url.is_none() {
                    if let Some(&u) = art_by_id.get(tr.id.as_str()) {
                        tr.artwork_url = Some(u.to_string());
                    }
                }
            }
            if pl.card.artwork_url.is_none() {
                pl.card.artwork_url = pl.tracks.iter().find_map(|t| t.artwork_url.clone());
            }
            if let Some(ref mut ti) = pl.card.track_input {
                if ti.artwork_url.is_none() {
                    if let Some(&u) = art_by_id.get(ti.id.as_str()) {
                        ti.artwork_url = Some(u.to_string());
                    }
                }
            }
        }
    }

    // Sort records: newest modified first, then album & track number
    records.sort_by(|a, b| {
        b.mtime_secs
            .cmp(&a.mtime_secs)
            .then_with(|| a.track.album_name.cmp(&b.track.album_name))
            .then_with(|| album_order_cmp(a, b))
    });

    // 1. Group local/SMB/WebDAV records by index into `records` (0 TrackRecord clones!).
    let album_groups = group_by_album(&records);
    let mut artist_groups: HashMap<String, Vec<usize>> = HashMap::new();
    let mut folder_groups: HashMap<String, Vec<usize>> = HashMap::new();

    for (idx, rec) in records.iter().enumerate() {
        for name in artist_names(&rec.track.artist_name) {
            let songs = artist_groups.entry(name.to_ascii_lowercase()).or_default();
            if songs.last() != Some(&idx) {
                songs.push(idx);
            }
        }

        folder_groups
            .entry(rec.folder_id.clone())
            .or_default()
            .push(idx);
    }

    // Build album cards & index-backed lookup map
    let mut albums: Vec<LocalCard> = Vec::new();
    let mut album_tracks: HashMap<String, (LocalCard, Vec<usize>)> = HashMap::new();
    let mut album_order: Vec<(u64, LocalCard, Vec<usize>, String)> = Vec::new();
    let mut album_id_of: Vec<String> = vec![String::new(); records.len()];

    for (alb_key, mut grp) in album_groups {
        let max_mtime = grp.iter().map(|&i| records[i].mtime_secs).max().unwrap_or(0);
        grp.sort_by(|&a, &b| album_order_cmp(&records[a], &records[b]));

        let first_rec = grp.first().map(|&i| &records[i]);
        let album_title = first_rec
            .map(|r| r.track.album_name.clone())
            .unwrap_or_else(|| "未知专辑".to_string());
        let display_artist = album_display_artist(&records, &grp);
        let art = grp
            .iter()
            .find_map(|&i| records[i].track.artwork_url.clone());
        let has_hires = grp
            .iter()
            .any(|&i| records[i].track.audio_traits.iter().any(|t| t == "hi-res-lossless"));
        let has_lossless = grp
            .iter()
            .any(|&i| records[i].track.audio_traits.iter().any(|t| t == "lossless"));
        let badge = if has_hires {
            Some("Hi-Res".to_string())
        } else if has_lossless {
            Some("无损".to_string())
        } else {
            Some("专辑".to_string())
        };
        let source_id = first_rec.map(|r| r.source_id.clone()).unwrap_or_default();
        let alb_id = format!("alb-{}", &md5_hex(alb_key.as_bytes())[..16]);
        for &i in &grp {
            album_id_of[i].clone_from(&alb_id);
        }
        let card = LocalCard {
            id: alb_id,
            kind: "local-album".to_string(),
            title: album_title,
            subtitle: format!("{display_artist} · {} 首", grp.len()),
            description: format!("{} 首歌曲", grp.len()),
            artwork_url: art,
            badge,
            track_input: first_rec.map(|r| r.track.clone()),
        };
        album_order.push((max_mtime, card, grp, source_id));
    }

    album_order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    let mut source_cards_map: HashMap<String, Vec<LocalCard>> = HashMap::new();
    for (_, card, indices, sid) in album_order {
        album_tracks.insert(card.id.clone(), (card.clone(), indices));
        source_cards_map
            .entry(sid)
            .or_default()
            .push(card.clone());
        albums.push(card);
    }

    // Build artist cards & index-backed lookup map
    let mut artists: Vec<LocalCard> = Vec::new();
    let mut artist_tracks: HashMap<String, (LocalCard, Vec<usize>, Vec<LocalCard>)> =
        HashMap::new();
    let mut artist_list: Vec<(usize, LocalCard, Vec<usize>, Vec<LocalCard>)> = Vec::new();

    for (art_key, mut grp) in artist_groups {
        grp.sort_by(|&a, &b| {
            let ra = &records[a];
            let rb = &records[b];
            ra.track
                .album_name
                .cmp(&rb.track.album_name)
                .then_with(|| album_order_cmp(ra, rb))
        });
        let first_rec = grp.first().map(|&i| &records[i]);
        let artist_name = first_rec
            .and_then(|r| {
                artist_names(&r.track.artist_name)
                    .find(|name| name.to_ascii_lowercase() == art_key)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "未知艺人".to_string());
        let art = grp
            .iter()
            .find_map(|&i| records[i].track.artwork_url.clone());
        let mut rel_album_ids: HashSet<&str> = HashSet::new();
        let mut rel_albums: Vec<LocalCard> = Vec::new();
        for &i in &grp {
            let aid = &album_id_of[i];
            if rel_album_ids.insert(aid) {
                if let Some((acard, _)) = album_tracks.get(aid) {
                    rel_albums.push(acard.clone());
                }
            }
        }
        let art_id = format!("art-{}", &md5_hex(art_key.as_bytes())[..16]);
        let card = LocalCard {
            id: art_id,
            kind: "local-artist".to_string(),
            title: artist_name,
            subtitle: format!("{} 首歌曲 · {} 张专辑", grp.len(), rel_albums.len()),
            description: format!("{} 首歌曲", grp.len()),
            artwork_url: art,
            badge: Some("艺人".to_string()),
            track_input: first_rec.map(|r| r.track.clone()),
        };
        artist_list.push((grp.len(), card, grp, rel_albums));
    }
    artist_list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    for (_, card, indices, rel_albums) in artist_list {
        artist_tracks.insert(card.id.clone(), (card.clone(), indices, rel_albums));
        artists.push(card);
    }

    // Build folder cards & index-backed lookup map
    let mut folders: Vec<LocalCard> = Vec::new();
    let mut folder_tracks: HashMap<String, (LocalCard, Vec<usize>)> = HashMap::new();
    let mut folder_list: Vec<(LocalCard, Vec<usize>, String)> = Vec::new();

    for (fid, mut grp) in folder_groups {
        grp.sort_by(|&a, &b| album_order_cmp(&records[a], &records[b]));
        let first = grp.first().map(|&i| &records[i]);
        let folder_name = first
            .map(|r| r.folder_name.clone())
            .unwrap_or_else(|| "音乐目录".to_string());
        let folder_kind = first
            .map(|r| r.folder_kind.clone())
            .unwrap_or_else(|| "local-folder".to_string());
        let sid = first.map(|r| r.source_id.clone()).unwrap_or_default();
        let badge = if folder_kind == "webdav-folder" {
            Some("WebDAV".to_string())
        } else if first.is_some_and(|r| r.source_kind == LocalSourceKind::SmbShare) {
            Some("SMB".to_string())
        } else {
            Some("目录".to_string())
        };
        let art = grp
            .iter()
            .find_map(|&i| records[i].track.artwork_url.clone());
        let desc = first
            .and_then(|r| r.local_path.as_ref().and_then(|p| p.parent()))
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| folder_name.clone());
        let card = LocalCard {
            id: fid,
            kind: folder_kind,
            title: folder_name,
            subtitle: format!("{} 首歌曲", grp.len()),
            description: desc,
            artwork_url: art,
            badge,
            track_input: first.map(|r| r.track.clone()),
        };
        folder_list.push((card, grp, sid));
    }
    folder_list.sort_by(|a, b| a.0.title.cmp(&b.0.title));
    let mut source_folders_map: HashMap<String, Vec<LocalCard>> = HashMap::new();
    for (card, indices, sid) in folder_list {
        folder_tracks.insert(card.id.clone(), (card.clone(), indices));
        source_folders_map
            .entry(sid)
            .or_default()
            .push(card.clone());
        folders.push(card);
    }

    // Build playlists map
    let mut playlists: Vec<LocalCard> = Vec::new();
    let mut local_playlists_map: HashMap<String, PlaylistRecord> = HashMap::new();
    for pl in local_playlists {
        playlists.push(pl.card.clone());
        source_folders_map
            .entry(pl.source_id.clone())
            .or_default()
            .push(pl.card.clone());
        local_playlists_map.insert(pl.card.id.clone(), pl);
    }

    // Merge Subsonic items
    let mut subsonic_albums_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_artists_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_playlists_by_id: HashMap<String, LocalCard> = HashMap::new();
    let mut subsonic_songs: Vec<AgentTrackInput> = Vec::new();

    for (sid, sdata) in subsonic_per_source {
        for c in sdata.albums {
            subsonic_albums_by_id.insert(c.id.clone(), c.clone());
            source_cards_map
                .entry(sid.clone())
                .or_default()
                .push(c.clone());
            albums.push(c);
        }
        for c in sdata.artists {
            subsonic_artists_by_id.insert(c.id.clone(), c.clone());
            artists.push(c);
        }
        for c in sdata.playlists {
            subsonic_playlists_by_id.insert(c.id.clone(), c.clone());
            source_cards_map
                .entry(sid.clone())
                .or_default()
                .push(c.clone());
            playlists.push(c);
        }
        subsonic_songs.extend(
            sdata.songs.into_iter().filter(|t| !user_library.excluded.contains(&t.id)),
        );
    }

    // Combine songs (local/SMB/WebDAV + Subsonic sample) & per-track size / folder lookup tables
    let mut track_file_sizes: HashMap<String, u64> = HashMap::with_capacity(records.len());
    let mut track_folder_paths: HashMap<String, String> = HashMap::with_capacity(records.len());
    for rec in &records {
        if rec.file_size_bytes > 0 {
            track_file_sizes.insert(rec.track.id.clone(), rec.file_size_bytes);
        }
        let dir_path = rec
            .local_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_string_lossy().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rec.folder_name.clone());
        if !dir_path.is_empty() {
            track_folder_paths.insert(rec.track.id.clone(), dir_path);
        }
    }
    if !subsonic_songs.is_empty() {
        if let Ok(guard) = TRACK_RECORDS_BY_ID.read() {
            for tr in &subsonic_songs {
                if let Some(rec) = guard.get(&tr.id) {
                    if rec.file_size_bytes > 0 {
                        track_file_sizes.insert(tr.id.clone(), rec.file_size_bytes);
                    }
                    if !rec.folder_name.trim().is_empty() {
                        track_folder_paths.insert(tr.id.clone(), rec.folder_name.clone());
                    }
                }
            }
        }
    }
    let mut songs: Vec<AgentTrackInput> = records.iter().map(|r| r.track.clone()).collect();
    songs.extend(subsonic_songs.clone());

    // Build Home shelves
    let mut shelves: Vec<EditorialShelf> = Vec::new();
    if !albums.is_empty() {
        shelves.push(EditorialShelf {
            title: "最近添加".to_string(),
            subtitle: format!("{} 张专辑", albums.len()),
            kind: EditorialShelfKind::SquareShelf,
            items: albums.iter().take(24).map(card_to_editorial_item).collect(),
        });
    }

    let mut dir_and_pl: Vec<EditorialItem> = playlists
        .iter()
        .take(12)
        .map(card_to_editorial_item)
        .collect();
    dir_and_pl.extend(folders.iter().take(18).map(card_to_editorial_item));
    if !dir_and_pl.is_empty() {
        shelves.push(EditorialShelf {
            title: "播放列表与文件夹".to_string(),
            subtitle: format!("{} 个播放列表 · {} 个文件夹", playlists.len(), folders.len()),
            kind: EditorialShelfKind::SquareShelf,
            items: dir_and_pl,
        });
    }

    if !songs.is_empty() {
        shelves.push(EditorialShelf {
            title: "歌曲".to_string(),
            subtitle: String::new(),
            kind: EditorialShelfKind::TrackGrid,
            items: songs.iter().take(24).map(track_to_editorial_item).collect(),
        });
    }

    // Build Browse shelves grouped by each enabled source
    let mut browse_shelves: Vec<EditorialShelf> = Vec::new();
    for src in &enabled_sources {
        let mut items: Vec<EditorialItem> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        if let Some(fcards) = source_folders_map.get(&src.id) {
            for c in fcards.iter().take(24) {
                if seen_ids.insert(c.id.clone()) {
                    items.push(card_to_editorial_item(c));
                }
            }
        }
        if let Some(acards) = source_cards_map.get(&src.id) {
            for c in acards.iter().take(24) {
                if seen_ids.insert(c.id.clone()) {
                    items.push(card_to_editorial_item(c));
                }
            }
        }
        if !items.is_empty() {
            let kind_tag = match src.kind {
                LocalSourceKind::LocalFolder => "本地文件夹",
                LocalSourceKind::SmbShare => "SMB 共享",
                LocalSourceKind::WebDav => "WebDAV",
                LocalSourceKind::Subsonic => "Subsonic / Navidrome",
            };
            browse_shelves.push(EditorialShelf {
                title: format!("{kind_tag} · {}", source_display_name(src)),
                subtitle: src.path_or_url.clone(),
                kind: EditorialShelfKind::SquareShelf,
                items,
            });
        }
    }

    let summary_note = if enabled_sources.is_empty() {
        "未添加音乐文件夹，请在设置中添加。".to_string()
    } else {
        let base_note = format!(
            "{} 个文件夹 · {} 首歌曲 · {} 张专辑",
            enabled_sources.len(),
            songs.len(),
            albums.len()
        );
        if warnings.is_empty() {
            base_note
        } else {
            format!("{base_note}（部分无法访问：{}）", warnings.join("；"))
        }
    };

    let bundle = LocalHomeBundle {
        shelves,
        browse_shelves,
        albums,
        artists,
        playlists,
        folders,
        songs,
        track_file_sizes,
        track_folder_paths,
        summary_note,
    };

    CachedSnapshot {
        sources_fingerprint: fingerprint,
        bundle,
        records,
        local_playlists: local_playlists_map,
        album_tracks,
        artist_tracks,
        folder_tracks,
        subsonic_albums_by_id,
        subsonic_artists_by_id,
        subsonic_playlists_by_id,
        subsonic_songs,
    }
}

