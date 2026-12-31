use super::*;

// ============================================================================
// 1-RTT Batched Audio Stream Resolver (`UrlGetVkey` / `CgiGetVkey`)
// ============================================================================

#[inline]
pub(super) fn is_encrypted_qq_filename(filename_or_purl: &str) -> bool {
    let lower = filename_or_purl.to_ascii_lowercase();
    lower.contains(".mflac")
        || lower.contains(".mgg")
        || lower.contains(".qmc")
        || lower.contains(".mmp4")
        || lower.starts_with("f0m0")
        || lower.starts_with("o6m0")
        || lower.starts_with("o8m0")
        || lower.starts_with("m5m0")
        || lower.starts_with("m8m0")
        || lower.contains("/f0m0")
        || lower.contains("/o6m0")
        || lower.contains("/o8m0")
        || lower.contains("/m5m0")
        || lower.contains("/m8m0")
}

#[inline]
pub(super) fn codec_for_ext(ext: &str) -> &'static str {
    match ext {
        "flac" => "flac",
        "mp3" => "mp3",
        "m4a" | "mp4" | "aac" => "aac",
        "ogg" => "ogg",
        _ => "",
    }
}

pub(super) fn is_allowed_qq_cdn_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "qq.com"
        || h.ends_with(".qq.com")
        || h == "gtimg.cn"
        || h.ends_with(".gtimg.cn")
}

/// Validates and upgrades an official QQ Music CDN URL to HTTPS.
/// Rejects non-HTTP/HTTPS schemes, userinfo, non-standard ports, raw IPv4/IPv6 (loopback/private),
/// and non-official third-party domains.
pub fn sanitize_qq_stream_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_domain = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if !is_allowed_qq_cdn_host(&host_domain) {
        return None;
    }
    match (scheme, parsed.port()) {
        ("http", None | Some(80)) => {
            let _ = parsed.set_port(None);
            let _ = parsed.set_scheme("https");
        }
        ("https", None | Some(443)) => {
            if parsed.port() == Some(443) {
                let _ = parsed.set_port(None);
            }
        }
        _ => return None,
    }
    Some(parsed.to_string())
}

pub(super) fn sanitize_qq_stream_base_url(raw: &str) -> Option<String> {
    let sanitized = sanitize_qq_stream_url(raw)?;
    let mut parsed = url::Url::parse(&sanitized).ok()?;
    parsed.set_query(None);
    parsed.set_fragment(None);
    let mut out = parsed.to_string();
    if !out.ends_with('/') {
        out.push('/');
    }
    Some(out)
}

pub(super) fn collect_https_sip_mirrors(data: &Value) -> Vec<String> {
    let mut mirrors: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = data.get("sip").and_then(Value::as_array) {
        for v in arr {
            if let Some(https) = v.as_str().and_then(sanitize_qq_stream_base_url) {
                if seen.insert(https.clone()) {
                    mirrors.push(https);
                }
            }
        }
    }
    if seen.insert(QQ_DEFAULT_STREAM_SIP.to_string()) {
        mirrors.push(QQ_DEFAULT_STREAM_SIP.to_string());
    }
    mirrors
}

pub(super) fn build_stream_urls(sip_mirrors: &[String], purl: &str) -> Option<(String, Vec<String>)> {
    let clean_purl = purl.trim();
    if clean_purl.is_empty() || clean_purl.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    if clean_purl.starts_with("http://") || clean_purl.starts_with("https://") {
        let primary = sanitize_qq_stream_url(clean_purl)?;
        return Some((primary, Vec::new()));
    }
    if clean_purl.starts_with("//") {
        let primary = sanitize_qq_stream_url(&format!("https:{clean_purl}"))?;
        return Some((primary, Vec::new()));
    }
    // Reject scheme-prefixed non-HTTP URLs (e.g. `file://...`, `ftp://...`) or backslash tricks
    if clean_purl.contains("://") || clean_purl.contains('\\') {
        return None;
    }
    let rel = clean_purl.trim_start_matches('/');
    let mut all: Vec<String> = sip_mirrors
        .iter()
        .filter_map(|sip| sanitize_qq_stream_url(&format!("{sip}{rel}")))
        .collect();
    if all.is_empty() {
        let fallback = sanitize_qq_stream_url(&format!("{QQ_DEFAULT_STREAM_SIP}{rel}"))?;
        return Some((fallback, Vec::new()));
    }
    let primary = all.remove(0);
    Some((primary, all))
}

/// Derives the actual `(file_ext, quality_label, nominal_bitrate_kbps)` from the returned `purl`
/// path basename/extension/prefix so MP3/M4A downgrades are never cached as `.flac` or mislabeled.
pub(super) fn infer_qq_stream_format_from_purl(
    purl: &str,
    fallback_ext: &str,
    fallback_qlabel: &str,
    fallback_kbps: u32,
) -> (String, String, u32) {
    let path_part = purl.split(['?', '#']).next().unwrap_or(purl).trim();
    let base = path_part.rsplit('/').next().unwrap_or(path_part).trim();
    let upper = base.to_ascii_uppercase();
    let purl_ext = base
        .rsplit_once('.')
        .map(|(_, e)| e.trim().to_ascii_lowercase())
        .filter(|e| {
            matches!(
                e.as_str(),
                "flac" | "mp3" | "m4a" | "mp4" | "aac" | "ogg" | "wav" | "ape"
            )
        });

    let effective_ext = purl_ext
        .as_deref()
        .unwrap_or(fallback_ext)
        .to_ascii_lowercase();

    // 1. Authoritative prefix directly present in `purl` basename (when consistent with actual ext)
    if upper.starts_with("AI00") && effective_ext == "flac" {
        return ("flac".to_string(), "臻品母带 FLAC".to_string(), 2304);
    }
    if upper.starts_with("Q001") && effective_ext == "flac" {
        return ("flac".to_string(), "臻品音质 2.0 FLAC".to_string(), 1920);
    }
    if upper.starts_with("Q000") && effective_ext == "flac" {
        return ("flac".to_string(), "臻品全景声 FLAC".to_string(), 1920);
    }
    if upper.starts_with("RS01") && effective_ext == "flac" {
        return ("flac".to_string(), "Hi-Res FLAC".to_string(), 1920);
    }
    if upper.starts_with("F000") && effective_ext == "flac" {
        return ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960);
    }
    if upper.starts_with("M800") && effective_ext == "mp3" {
        return ("mp3".to_string(), "HQ 320k MP3".to_string(), 320);
    }
    if upper.starts_with("O800") && effective_ext == "ogg" {
        return ("ogg".to_string(), "HQ 320k OGG".to_string(), 320);
    }
    if upper.starts_with("C600") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 192k".to_string(), 192);
    }
    if upper.starts_with("O600") && effective_ext == "ogg" {
        return ("ogg".to_string(), "标准 192k OGG".to_string(), 192);
    }
    if upper.starts_with("M500") && effective_ext == "mp3" {
        return ("mp3".to_string(), "标准 128k MP3".to_string(), 128);
    }
    if upper.starts_with("C400") && matches!(effective_ext.as_str(), "m4a" | "mp4" | "aac") {
        return (effective_ext, "M4A 96k".to_string(), 96);
    }

    // 2. If `purl` is a trial clip (`RS02`/`RS01`) or its actual extension differs from requested `fallback_ext`,
    //    recompute label & bitrate strictly from the actual extension (never keep a stale FLAC label!).
    let ext_mismatch = purl_ext
        .as_deref()
        .is_some_and(|pe| !pe.eq_ignore_ascii_case(fallback_ext));
    if upper.starts_with("RS02")
        || (upper.starts_with("RS01") && effective_ext != "flac")
        || ext_mismatch
    {
        return match effective_ext.as_str() {
            "flac" => ("flac".to_string(), "SQ 无损 FLAC".to_string(), 960),
            "mp3" => ("mp3".to_string(), "标准 128k MP3".to_string(), 128),
            "m4a" | "mp4" => ("m4a".to_string(), "M4A 标准".to_string(), 96),
            "aac" => ("aac".to_string(), "AAC 标准".to_string(), 128),
            "ogg" => ("ogg".to_string(), "OGG 标准".to_string(), 192),
            other => (other.to_string(), "标准音频".to_string(), 128),
        };
    }

    (
        effective_ext,
        fallback_qlabel.to_string(),
        fallback_kbps,
    )
}

/// Pure parser selecting the highest-priority plaintext stream from a batched `UrlGetVkey` /
/// `CgiGetVkey` response while populating HTTPS CDN `fallback_urls`, `expires_at_unix`, and trial flags.
///
/// Security: validates `sip`/`purl` against official QQ CDN domains and ALWAYS sets `cookie: None`
/// on the returned `ResolvedAudioStream` so session cookies never leak to media CDNs.
pub fn parse_qq_vkey_batch_response(
    json: &Value,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    _cookie: Option<&str>,
    now_unix: u64,
) -> Option<ResolvedAudioStream> {
    let data = json.pointer("/req_0/data").unwrap_or(json);
    let midurlinfo = data.get("midurlinfo").and_then(Value::as_array)?;
    if midurlinfo.is_empty() {
        return None;
    }

    let sip_mirrors = collect_https_sip_mirrors(data);
    let expiration_secs = data.get("expiration").and_then(json_u64).unwrap_or(0);
    let expires_at_unix = (expiration_secs > 0).then(|| now_unix.saturating_add(expiration_secs));

    let make_stream = |entry: &Value,
                       fallback_ext: &str,
                       fallback_qlabel: &str,
                       fallback_kbps: u32|
     -> Option<ResolvedAudioStream> {
        let purl = entry.get("purl").and_then(Value::as_str)?.trim();
        if purl.is_empty() {
            return None;
        }
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        // Strictly reject QMC encrypted files (plaintext streams only)
        if is_encrypted_qq_filename(fname) || is_encrypted_qq_filename(purl) {
            return None;
        }

        let (url, fallback_urls) = build_stream_urls(&sip_mirrors, purl)?;
        let (actual_ext, actual_qlabel, actual_kbps) =
            infer_qq_stream_format_from_purl(purl, fallback_ext, fallback_qlabel, fallback_kbps);

        let try_begin = entry
            .get("trybegin")
            .or_else(|| entry.get("try_begin"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let try_end = entry
            .get("tryend")
            .or_else(|| entry.get("try_end"))
            .and_then(json_u64)
            .filter(|&n| n > 0);
        let lower_fname = fname.to_ascii_lowercase();
        let lower_purl = purl.to_ascii_lowercase();
        let purl_path = lower_purl.split(['?', '#']).next().unwrap_or(&lower_purl);
        let purl_base = purl_path.rsplit('/').next().unwrap_or(purl_path);
        let matches_opi30s = entry
            .get("opi30surl")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|u| !u.is_empty() && u.eq_ignore_ascii_case(purl));
        let explicit_trial_flag = entry
            .get("is_trial")
            .or_else(|| entry.get("istry"))
            .or_else(|| entry.get("is_try"))
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n > 0)))
            .unwrap_or(false);
        // Full tracks can carry chorus/preview metadata (`trybegin`/`tryend > 0`), so only classify
        // a stream as trial when the actual filename/purl/flag indicates a preview clip (`RS02`/`RS01` non-FLAC/`opi30s`).
        let is_rs01_non_flac =
            (lower_fname.starts_with("rs01") || purl_base.starts_with("rs01")) && actual_ext != "flac";
        let is_trial = lower_fname.starts_with("rs02")
            || purl_base.starts_with("rs02")
            || is_rs01_non_flac
            || lower_purl.contains("opi30s")
            || matches_opi30s
            || explicit_trial_flag;

        Some(ResolvedAudioStream {
            url,
            referer: QQ_REFERER.to_string(),
            cookie: None,
            file_ext: actual_ext.clone(),
            quality_label: if is_trial {
                if actual_qlabel.contains("试听") {
                    actual_qlabel
                } else {
                    format!("{actual_qlabel} (试听)")
                }
            } else {
                actual_qlabel
            },
            nominal_bitrate_kbps: actual_kbps,
            is_trial,
            codec: codec_for_ext(&actual_ext).to_string(),
            fallback_urls,
            expires_at_unix,
            trial_start_ms: if is_trial { try_begin } else { None },
            trial_end_ms: if is_trial { try_end } else { None },
            ..Default::default()
        })
    };

    let mut best_trial: Option<ResolvedAudioStream> = None;

    // Match entries in requested quality priority order (by filename prefix first, then positional
    // ONLY when the entry's filename is absent or matches the expected prefix — preventing mislabeling
    // when upstream omits unavailable quality slots). Always prefer any full non-trial stream over a
    // trial/preview clip already present in the same batch (0 extra RTT).
    for (idx, &(prefix, ext, qlabel, kbps)) in chain.iter().enumerate() {
        let by_prefix = midurlinfo.iter().find(|item| {
            item.get("filename")
                .and_then(Value::as_str)
                .is_some_and(|f| f.starts_with(prefix))
                && item
                    .get("purl")
                    .and_then(Value::as_str)
                    .is_some_and(|p| !p.trim().is_empty())
        });
        let candidate = by_prefix.or_else(|| {
            midurlinfo.get(idx).filter(|item| {
                let f = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                f.is_empty() || f.starts_with(prefix)
            })
        });
        if let Some(entry) = candidate {
            if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
                if !stream.is_trial {
                    return Some(stream);
                }
                best_trial = Some(pick_better_qq_trial(best_trial, stream));
            }
        }
    }

    // Fallback: inspect any remaining entry with a non-empty plaintext purl (e.g. server auto-selected)
    for entry in midurlinfo {
        let fname = entry
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (ext, qlabel, kbps) = if fname.starts_with("AI00") {
            ("flac", "臻品母带 FLAC", 2304)
        } else if fname.starts_with("Q001") {
            ("flac", "臻品音质 2.0 FLAC", 1920)
        } else if fname.starts_with("Q000") {
            ("flac", "臻品全景声 FLAC", 1920)
        } else if fname.starts_with("RS01") && fname.ends_with(".flac") {
            ("flac", "Hi-Res FLAC", 1920)
        } else if fname.ends_with(".flac") {
            ("flac", "SQ 无损 FLAC", 960)
        } else if fname.starts_with("M800") {
            ("mp3", "HQ 320k MP3", 320)
        } else if fname.starts_with("O800") {
            ("ogg", "HQ 320k OGG", 320)
        } else if fname.starts_with("C600") {
            ("m4a", "M4A 192k", 192)
        } else if fname.starts_with("O600") {
            ("ogg", "标准 192k OGG", 192)
        } else if fname.ends_with(".ogg") {
            ("ogg", "OGG 标准", 192)
        } else if fname.ends_with(".mp3") {
            ("mp3", "标准 128k MP3", 128)
        } else if fname.starts_with("C400") {
            ("m4a", "M4A 96k", 96)
        } else {
            ("m4a", "M4A 标准", 96)
        };
        if let Some(stream) = make_stream(entry, ext, qlabel, kbps) {
            if !stream.is_trial {
                return Some(stream);
            }
            best_trial = Some(pick_better_qq_trial(best_trial, stream));
        }
    }

    best_trial
}

pub(super) fn pick_better_qq_trial(
    current: Option<ResolvedAudioStream>,
    candidate: ResolvedAudioStream,
) -> ResolvedAudioStream {
    match current {
        None => candidate,
        Some(prev) => {
            if candidate.nominal_bitrate_kbps > prev.nominal_bitrate_kbps {
                candidate
            } else {
                prev
            }
        }
    }
}

/// Accumulated diagnostics across all 4 stages of `resolve_song_stream` so failures are logged
/// truthfully and mapped to actionable user-facing Chinese messages instead of one generic banner.
#[derive(Clone, Debug, Default)]
pub(super) struct QQVkeyAttemptDiag {
    pub(super) req_codes: Vec<i64>,
    pub(super) data_retcodes: Vec<i64>,
    pub(super) mid_results: Vec<i64>,
    pub(super) rejected_encrypted: bool,
    pub(super) saw_auth_expired: bool,
    pub(super) saw_copyright_or_vip: bool,
    pub(super) saw_gateway_104009: bool,
    pub(super) transport_errors: Vec<String>,
}

impl QQVkeyAttemptDiag {
    pub(super) fn record_transport_error(&mut self, stage: &str, song_mid: &str, err: String) {
        crate::logger::warn(
            "qq_api",
            &format!("vkey stage={stage} song_mid={song_mid} transport_err={err}"),
        );
        self.transport_errors.push(err);
    }

    pub(super) fn record_vkey_response(&mut self, stage: &str, song_mid: &str, json: &Value) {
        let top_code = json.get("code").and_then(Value::as_i64);
        let req_code = json.pointer("/req_0/code").and_then(Value::as_i64);
        let data = json.pointer("/req_0/data").unwrap_or(json);
        let data_retcode = data.get("retcode").and_then(Value::as_i64);

        if let Some(c) = req_code.or(top_code) {
            self.req_codes.push(c);
            if matches!(c, 1000 | 2000 | 4000) {
                self.saw_auth_expired = true;
            }
            if c == 104009 {
                self.saw_gateway_104009 = true;
            }
        }
        if let Some(rc) = data_retcode {
            self.data_retcodes.push(rc);
            if matches!(rc, 1000 | 2000 | 4000) {
                self.saw_auth_expired = true;
            }
            if rc == 104009 {
                self.saw_gateway_104009 = true;
            }
        }

        let mut stage_results = Vec::new();
        let mut stage_enc_rejected = false;
        let mut non_empty_purls = 0usize;
        if let Some(arr) = data.get("midurlinfo").and_then(Value::as_array) {
            for item in arr {
                if let Some(res) = item.get("result").and_then(Value::as_i64) {
                    if stage_results.len() < 4 {
                        stage_results.push(res);
                    }
                    if self.mid_results.len() < 32 {
                        self.mid_results.push(res);
                    }
                    if res == 104003 {
                        self.saw_copyright_or_vip = true;
                    }
                }
                let fname = item
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                let purl = item
                    .get("purl")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                if !purl.is_empty() {
                    non_empty_purls += 1;
                    if is_encrypted_qq_filename(fname) || is_encrypted_qq_filename(purl) {
                        self.rejected_encrypted = true;
                        stage_enc_rejected = true;
                    }
                }
            }
        }

        if non_empty_purls == 0 || stage_enc_rejected {
            let msg_hint = data
                .get("msg")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            crate::logger::warn(
                "qq_api",
                &format!(
                    "vkey stage={stage} song_mid={song_mid} req_code={req_code:?} retcode={data_retcode:?} mid_results={stage_results:?} non_empty_purls={non_empty_purls} encrypted_rejected={stage_enc_rejected} msg={msg_hint}"
                ),
            );
        }
    }
}

pub(super) fn format_qq_stream_failure_message(
    raw_cookie: Option<&str>,
    auth: &QQCookieAuth,
    diag: &QQVkeyAttemptDiag,
) -> String {
    // Pure transport / network failure (server never returned any API response)
    if diag.req_codes.is_empty() && !diag.transport_errors.is_empty() {
        let last_err = diag
            .transport_errors
            .last()
            .map(String::as_str)
            .unwrap_or("网络连接异常");
        return format!("QQ 音乐音频接口网络请求失败（{last_err}），请检查网络后重试");
    }

    let raw_trimmed = raw_cookie.map(str::trim).unwrap_or("");
    if raw_trimmed.is_empty() {
        return "未配置 QQ 音乐登录凭证，无法获取该曲目播放链接（请在设置中使用扫码登录或粘贴完整 Cookie）"
            .to_string();
    }

    if auth.keyst.is_empty() {
        return "当前 QQ 音乐 Cookie 缺少关键鉴权字段 qm_keyst / qqmusic_key（document.cookie 会省略 HttpOnly Cookie），请在设置中使用扫码登录或在开发者工具 Network 请求头中复制完整 Cookie"
            .to_string();
    }

    if auth.uin.is_empty() {
        return "当前 QQ 音乐 Cookie 缺少账号标识 uin / euin，请在设置中重新扫码登录或复制完整 Cookie"
            .to_string();
    }

    if diag.saw_auth_expired {
        return "QQ 音乐登录态已过期或鉴权失效 (code=1000)，请在设置中重新扫码登录或粘贴最新完整 Cookie"
            .to_string();
    }

    if diag.rejected_encrypted {
        return "该曲目在 QQ 音乐仅下发加密格式音频（.mflac/.mgg），当前播放器仅支持官方明文音频流，暂无法播放"
            .to_string();
    }

    if diag.saw_copyright_or_vip {
        return "该曲目需要数字专辑购买、受地区版权限制，或 QQ 音乐强制要求加密格式（result=104003；当前播放器仅支持明文音频流）"
            .to_string();
    }

    if diag.saw_gateway_104009 {
        return "QQ 音乐流媒体网关返回异常 (code=104009)，请检查网络环境后重试或重新扫码登录"
            .to_string();
    }

    if !diag.transport_errors.is_empty() {
        let last_err = diag
            .transport_errors
            .last()
            .map(String::as_str)
            .unwrap_or("接口通信异常");
        return format!("QQ 音乐音频接口异常（{last_err}），请稍后重试");
    }

    "该曲目未返回可用的 QQ 音乐明文播放链接（可能需要数字专辑/版权受限，或仅提供加密格式）"
        .to_string()
}

pub(super) fn build_vkey_batch_payload(
    module: &str,
    method: &str,
    song_mid: &str,
    media_mid: &str,
    song_type: i64,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    uin_param: &str,
    guid: &str,
) -> Value {
    let filenames: Vec<String> = chain
        .iter()
        .map(|&(prefix, ext, _, _)| format!("{prefix}{media_mid}.{ext}"))
        .collect();
    let songmids: Vec<&str> = vec![song_mid; chain.len()];
    let songtypes: Vec<i64> = vec![song_type; chain.len()];

    json!({
        "req_0": {
            "module": module,
            "method": method,
            "param": {
                "guid": guid,
                "songmid": songmids,
                "songtype": songtypes,
                "uin": uin_param,
                "loginflag": 1,
                "platform": "20",
                "filename": filenames
            }
        }
    })
}

pub(super) fn build_vkey_default_payload(
    song_mid: &str,
    song_type: i64,
    uin_param: &str,
    guid: &str,
) -> Value {
    json!({
        "req_0": {
            "module": "vkey.GetVkeyServer",
            "method": "CgiGetVkey",
            "param": {
                "guid": guid,
                "songmid": [song_mid],
                "songtype": [song_type],
                "uin": uin_param,
                "loginflag": 1,
                "platform": "20"
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn request_vkey_batch(
    module: &str,
    method: &str,
    song_mid: &str,
    media_mid: &str,
    song_type: i64,
    chain: &[(&'static str, &'static str, &'static str, u32)],
    auth: &QQCookieAuth,
    uin_param: &str,
    ct: u32,
    cookie: Option<&str>,
    stage_label: &str,
    diag: &std::sync::Mutex<QQVkeyAttemptDiag>,
) -> Option<ResolvedAudioStream> {
    let payload = build_vkey_batch_payload(
        module,
        method,
        song_mid,
        media_mid,
        song_type,
        chain,
        uin_param,
        &QQ_SESSION_GUID,
    );
    let comm = build_qq_web_comm(auth, ct, &QQ_SESSION_GUID);
    let vj = match qq_musicu_with_exact_comm(payload, cookie, comm).await {
        Ok(v) => v,
        Err(e) => {
            if let Ok(mut d) = diag.lock() {
                d.record_transport_error(stage_label, song_mid, e);
            }
            return None;
        }
    };
    if let Ok(mut d) = diag.lock() {
        d.record_vkey_response(stage_label, song_mid, &vj);
    }
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    parse_qq_vkey_batch_response(&vj, chain, None, now_unix)
}

/// Orchestrates the 4-stage QQ stream resolution pipeline without short-circuiting on trial clips:
/// any trial returned by an earlier stage is saved in `best_trial_fallback` while subsequent stages
/// (`CgiGetVkey`, `file.media_mid` + `song_type` hydration, default `CgiGetVkey`) still attempt to
/// find a full stream.
pub(super) async fn resolve_qq_stream_pipeline<F1, Fut1, F2, Fut2, F3, Fut3, F4, Fut4>(
    should_hydrate_detail: bool,
    initial_media_mid: &str,
    probe_url_vkey: F1,
    probe_cgi_vkey: F2,
    hydrate_detail: F3,
    probe_default_cgi: F4,
) -> Option<ResolvedAudioStream>
where
    F1: Fn(String, i64) -> Fut1,
    Fut1: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F2: Fn(String, i64) -> Fut2,
    Fut2: std::future::Future<Output = Option<ResolvedAudioStream>>,
    F3: FnOnce() -> Fut3,
    Fut3: std::future::Future<Output = Option<(String, i64)>>,
    F4: FnOnce(i64) -> Fut4,
    Fut4: std::future::Future<Output = Option<ResolvedAudioStream>>,
{
    let mut best_trial_fallback: Option<ResolvedAudioStream> = None;
    let mut effective_song_type: i64 = 0;

    // 1. Primary 1-RTT batched `music.vkey.GetVkey.UrlGetVkey` (with alternate `comm` retry inside)
    if let Some(stream) = probe_url_vkey(initial_media_mid.to_string(), 0).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 2. Fallback 1-RTT batched `vkey.GetVkeyServer.CgiGetVkey`
    if let Some(stream) = probe_cgi_vkey(initial_media_mid.to_string(), 0).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    // 3. Auto-hydrate real `file.media_mid` & `song_type` via `get_song_detail_yqq`
    if should_hydrate_detail {
        if let Some((real_media_mid, real_song_type)) = hydrate_detail().await {
            effective_song_type = real_song_type;
            let eff_media_mid = if real_media_mid.is_empty() {
                initial_media_mid.to_string()
            } else {
                real_media_mid
            };
            if eff_media_mid != initial_media_mid || real_song_type != 0 {
                if let Some(stream) = probe_url_vkey(eff_media_mid.clone(), real_song_type).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
                if let Some(stream) = probe_cgi_vkey(eff_media_mid, real_song_type).await {
                    if !stream.is_trial {
                        return Some(stream);
                    }
                    best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
                }
            }
        }
    }

    // 4. Final default `CgiGetVkey` without explicit filename, forwarding real `song_type`
    if let Some(stream) = probe_default_cgi(effective_song_type).await {
        if !stream.is_trial {
            return Some(stream);
        }
        best_trial_fallback = Some(pick_better_qq_trial(best_trial_fallback, stream));
    }

    best_trial_fallback
}

/// Resolves a direct-playable QQ Music plaintext audio stream in **1 RTT** by batching the full
/// `QQQuality::fallback_chain()` into a single Web `y.qq.com` `music.vkey.GetVkey.UrlGetVkey` call
/// (with alternate `comm` retry, `vkey.GetVkeyServer.CgiGetVkey` fallback, automatic `media_mid` +
/// `song_type` recovery, HTTPS CDN mirrors in `fallback_urls`, and truthful failure diagnostics).
pub async fn resolve_song_stream(
    raw_song_mid: &str,
    media_mid_opt: Option<&str>,
    quality: QQQuality,
    cookie: Option<&str>,
) -> Result<ResolvedAudioStream, String> {
    let song_mid = strip_qq_id(raw_song_mid);
    if song_mid.is_empty() {
        return Err("无效的 QQ 音乐 songmid".to_string());
    }
    let explicit_media_mid = media_mid_opt
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let media_mid = explicit_media_mid.unwrap_or(&song_mid);

    let auth = cookie.map(parse_qq_cookie_auth).unwrap_or_default();
    let uin_param = if auth.uin.is_empty() {
        "0".to_string()
    } else {
        auth.uin.clone()
    };
    let chain = quality.fallback_chain();
    let diag = std::sync::Arc::new(std::sync::Mutex::new(QQVkeyAttemptDiag::default()));

    let diag_s1 = diag.clone();
    let diag_s2 = diag.clone();
    let diag_s4 = diag.clone();

    let resolved = resolve_qq_stream_pipeline(
        true,
        media_mid,
        |mm, st| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s1.clone();
            async move {
                let primary = request_vkey_batch(
                    "music.vkey.GetVkey",
                    "UrlGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    24,
                    cookie,
                    "stage1_urlvkey_ct24",
                    &d,
                )
                .await;
                if let Some(ref s) = primary {
                    if !s.is_trial {
                        return primary;
                    }
                }
                // Fallback retry with alternate Web `comm` (`ct: 19`) when Stage 1 returned empty purl or trial-only
                let alt = request_vkey_batch(
                    "music.vkey.GetVkey",
                    "UrlGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    19,
                    cookie,
                    "stage1_urlvkey_ct19",
                    &d,
                )
                .await;
                match (primary, alt) {
                    (_, Some(s)) if !s.is_trial => Some(s),
                    (Some(p), Some(a)) => Some(pick_better_qq_trial(Some(p), a)),
                    (Some(p), None) => Some(p),
                    (None, Some(a)) => Some(a),
                    (None, None) => None,
                }
            }
        },
        |mm, st| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s2.clone();
            async move {
                request_vkey_batch(
                    "vkey.GetVkeyServer",
                    "CgiGetVkey",
                    &sm,
                    &mm,
                    st,
                    chain,
                    &auth_c,
                    &uin,
                    24,
                    cookie,
                    "stage2_cgivkey_ct24",
                    &d,
                )
                .await
            }
        },
        || {
            let sm = song_mid.clone();
            async move {
                fetch_song_detail(&sm, cookie)
                    .await
                    .ok()
                    .map(|m| (m.media_mid, m.song_type))
            }
        },
        |eff_song_type| {
            let sm = song_mid.clone();
            let uin = uin_param.clone();
            let auth_c = auth.clone();
            let d = diag_s4.clone();
            async move {
                let fallback_payload =
                    build_vkey_default_payload(&sm, eff_song_type, &uin, &QQ_SESSION_GUID);
                let comm = build_qq_web_comm(&auth_c, 24, &QQ_SESSION_GUID);
                let vj = match qq_musicu_with_exact_comm(fallback_payload, cookie, comm).await {
                    Ok(v) => v,
                    Err(e) => {
                        if let Ok(mut g) = d.lock() {
                            g.record_transport_error("stage4_default_cgivkey", &sm, e);
                        }
                        return None;
                    }
                };
                if let Ok(mut g) = d.lock() {
                    g.record_vkey_response("stage4_default_cgivkey", &sm, &vj);
                }
                let now_unix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|dur| dur.as_secs())
                    .unwrap_or(0);
                parse_qq_vkey_batch_response(&vj, &[], None, now_unix)
            }
        },
    )
    .await;

    resolved.ok_or_else(|| {
        let snap = diag.lock().map(|g| g.clone()).unwrap_or_default();
        let msg = format_qq_stream_failure_message(cookie, &auth, &snap);
        crate::logger::warn(
            "qq_api",
            &format!(
                "resolve_song_stream failed song_mid={song_mid} has_uin={} has_keyst={} login_type={} req_codes={:?} retcodes={:?} mid_results={:?} encrypted_rejected={} transport_errs={}",
                !auth.uin.is_empty(),
                !auth.keyst.is_empty(),
                auth.login_type,
                snap.req_codes,
                snap.data_retcodes,
                snap.mid_results,
                snap.rejected_encrypted,
                snap.transport_errors.len(),
            ),
        );
        msg
    })
}

// ============================================================================
// Direct Lyrics (`GetPlayLyricInfo` Base64 LRC/Trans/Roma + Legacy Fallback)
// ============================================================================

pub(super) fn decode_maybe_base64_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Already plain LRC text
    if trimmed.starts_with('[') || trimmed.contains("\n[") {
        return decode_html_entities(trimmed);
    }
    // Try standard Base64 decoding (QQ `GetPlayLyricInfo` returns Base64-encoded UTF-8 LRC)
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(bytes) = general_purpose::STANDARD.decode(compact.as_bytes()) {
        if let Ok(text) = String::from_utf8(bytes) {
            if text.contains('[') {
                return decode_html_entities(&text);
            }
        }
    }
    decode_html_entities(trimmed)
}

/// Strips QQ Music's empty `//` translation placeholders (e.g. `[00:12.34]//`) so untranslated
/// lines don't render literal slashes underneath lyrics.
pub(super) fn clean_qq_secondary_lrc(raw: &str) -> Option<String> {
    let mut kept = Vec::new();
    let mut has_real_text = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Inspect text after the last `]` timestamp tag
        if let Some(pos) = trimmed.rfind(']') {
            let body = trimmed[pos + 1..].trim();
            if body == "//" || body == "/" {
                continue;
            }
            if !body.is_empty() {
                has_real_text = true;
            }
        }
        kept.push(trimmed);
    }
    if has_real_text {
        Some(kept.join("\n"))
    } else {
        None
    }
}

/// Pure parser for both `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0`)
/// and legacy `fcg_query_lyric_new.fcg` JSON payloads.
pub fn parse_qq_lyric_payload(json: &Value) -> Option<ParsedLyrics> {
    let node = json.pointer("/lyr/data").unwrap_or(json);
    let raw_lrc = node
        .get("lyric")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let lrc = decode_maybe_base64_text(raw_lrc);
    if !lrc.contains('[') {
        return None;
    }

    let trans_clean = node
        .get("trans")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let roma_clean = node
        .get("roma")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(decode_maybe_base64_text)
        .and_then(|s| clean_qq_secondary_lrc(&s));

    let label = if trans_clean.is_some() {
        "QQ 音乐歌词 (LRC + 翻译)"
    } else {
        "QQ 音乐歌词 (LRC)"
    };

    let mut parsed = lyrics::parse_lrc_lyrics(&lrc, trans_clean.as_deref(), label)?;
    if let Some(roma) = roma_clean.as_deref() {
        lyrics::add_pronunciation(&mut parsed.lines, roma);
    }
    lyrics::sanitize_parsed_lyrics_transliteration(&mut parsed);
    if trans_clean.is_none() && parsed.lines.iter().any(|l| l.romaji.is_some()) {
        parsed.source_name = "QQ 音乐歌词 (LRC + 音译)".to_string();
    }
    Some(parsed)
}

/// Fetches direct QQ Music LRC + translation / romanization by exact `songmid` using modern
/// `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (`crypt=0, qrc=0, trans=1, roma=1`)
/// with fallback to `c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg`.
pub async fn fetch_lyrics_by_mid(raw_song_mid: &str, cookie: Option<&str>) -> Option<ParsedLyrics> {
    let mid = strip_qq_id(raw_song_mid);
    if mid.is_empty() {
        return None;
    }

    // 1. Primary: `music.musichallSong.PlayLyricInfo.GetPlayLyricInfo` (supports LRC + trans + roma)
    let param = if mid.bytes().all(|b| b.is_ascii_digit()) {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songId": mid.parse::<u64>().unwrap_or(0)
        })
    } else {
        json!({
            "crypt": 0,
            "lrc_t": 0,
            "qrc": 0,
            "qrc_t": 0,
            "roma": 1,
            "roma_t": 0,
            "trans": 1,
            "trans_t": 0,
            "type": 0,
            "songMid": mid
        })
    };
    let payload = json!({
        "lyr": {
            "module": "music.musichallSong.PlayLyricInfo",
            "method": "GetPlayLyricInfo",
            "param": param
        }
    });
    if let Ok(json) = qq_musicu(payload, cookie).await {
        if let Some(parsed) = parse_qq_lyric_payload(&json) {
            return Some(parsed);
        }
    }

    // 2. Fallback: legacy `fcg_query_lyric_new.fcg` (validate & percent-encode `mid` cleanly)
    if !mid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let encoded_mid =
        percent_encoding::utf8_percent_encode(&mid, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={encoded_mid}&format=json&nobase64=1"
    );
    let mut req = QQ_HTTP.get(&url).header("Referer", QQ_REFERER);
    if let Some(ck) = safe_qq_cookie_header(cookie) {
        req = req.header("Cookie", ck);
    }
    let resp = req.send().await.ok()?;
    let json: Value = resp.json().await.ok()?;
    parse_qq_lyric_payload(&json)
}

// ============================================================================
// Official QQ Music QR Code Login (QQ Connect ptlogin2 + WeChat QR Connect)
// ============================================================================

pub(super) const QQ_QR_APPID: &str = "716027609";
pub(super) const QQ_QR_DAID: &str = "383";
pub(super) const QQ_QR_3RD_AID: &str = "100497308";
pub(super) const QQ_QR_WX_APPID: &str = "wx48db31d50e334801";
pub(super) const QQ_QR_PTLOGIN_REFERER: &str = "https://xui.ptlogin2.qq.com/";
pub(super) const QQ_QR_REDIRECT_URI: &str =
    "https://y.qq.com/portal/wx_redirect.html?login_type=1&surl=https://y.qq.com/";
pub(super) const QQ_QR_WX_CONNECT_URL: &str = "https://open.weixin.qq.com/connect/qrconnect?appid=wx48db31d50e334801&redirect_uri=https%3A%2F%2Fy.qq.com%2Fportal%2Fwx_redirect.html%3Flogin_type%3D2%26surl%3Dhttps%253A%252F%252Fy.qq.com%252F&response_type=code&scope=snsapi_login&state=STATE#wechat_redirect";

pub(super) static QQ_QR_NONCE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn qq_qr_now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_700_000_000_000)
}

pub(super) fn qq_qr_rand_fraction() -> String {
    let seq = QQ_QR_NONCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(123_456_789);
    let mixed = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(seq.wrapping_mul(1_442_695_040_888_963_407));
    format!("0.{:016}", mixed % 10_000_000_000_000_000)
}

pub(super) fn qq_qr_pseudo_uuid() -> String {
    let seq = QQ_QR_NONCE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0xCAFE_BABE);
    let pid = std::process::id() as u64;
    let hi = nanos
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(seq);
    let lo = pid
        .wrapping_mul(1_442_695_040_888_963_407)
        .wrapping_add(nanos.rotate_left(17));
    format!(
        "{:08X}-{:04X}-4{:03X}-{:04X}-{:012X}",
        (hi >> 32) as u32,
        ((hi >> 16) & 0xFFFF) as u16,
        (hi & 0x0FFF) as u16,
        (((lo >> 48) & 0x3FFF) | 0x8000) as u16,
        lo & 0xFFFF_FFFF_FFFF,
    )
}

/// Validates and upgrades a Tencent QR auth / redirect URL to HTTPS so auth cookies are NEVER
/// sent to untrusted third-party domains, raw IPs, or non-standard ports.
pub(super) fn sanitize_qq_auth_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host_domain = match parsed.host()? {
        url::Host::Domain(d) => d.trim_end_matches('.').to_ascii_lowercase(),
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => return None,
    };
    if !(host_domain == "qq.com" || host_domain.ends_with(".qq.com")) {
        return None;
    }
    match (scheme, parsed.port()) {
        ("http", None | Some(80)) => {
            let _ = parsed.set_port(None);
            let _ = parsed.set_scheme("https");
        }
        ("https", None | Some(443)) => {
            if parsed.port() == Some(443) {
                let _ = parsed.set_port(None);
            }
        }
        _ => return None,
    }
    Some(parsed.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PtuiCbResult {
    pub(super) code: String,
    pub(super) subcode: String,
    pub(super) jump_url: String,
    pub(super) flag: String,
    pub(super) message: String,
    pub(super) nickname: String,
}

/// Parses QQ ptlogin2 callback responses of the form:
/// `ptuiCB('66','0','','0','二维码未失效。', '')`
pub(super) fn parse_ptui_cb(raw: &str) -> Option<PtuiCbResult> {
    let start = raw.find("ptuiCB(")?;
    let rest = &raw[start + "ptuiCB(".len()..];
    let mut args: Vec<String> = Vec::with_capacity(6);
    let mut chars = rest.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' | '\r' | '\n' | ',' => continue,
            ')' => break,
            '\'' | '"' => {
                let quote = ch;
                let mut buf = String::new();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        if let Some(esc) = chars.next() {
                            buf.push(esc);
                        }
                    } else if c == quote {
                        break;
                    } else {
                        buf.push(c);
                    }
                }
                args.push(buf);
            }
            other => {
                // Unquoted scalar token fallback
                let mut buf = String::new();
                buf.push(other);
                while let Some(&next) = chars.peek() {
                    if next == ',' || next == ')' {
                        break;
                    }
                    buf.push(chars.next().unwrap());
                }
                args.push(buf.trim().to_string());
            }
        }
    }

    if args.len() < 5 {
        return None;
    }
    Some(PtuiCbResult {
        code: args[0].trim().to_string(),
        subcode: args[1].trim().to_string(),
        jump_url: args[2].trim().to_string(),
        flag: args[3].trim().to_string(),
        message: args[4].trim().to_string(),
        nickname: args.get(5).map(|s| s.trim().to_string()).unwrap_or_default(),
    })
}

/// Extracts an OAuth2 authorization `code` from a redirect `Location` URL or HTML/JS response body.
pub(super) fn extract_qq_oauth_code(location_or_body: &str) -> Option<String> {
    let trimmed = location_or_body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_valid_code = |s: &str| {
        let t = s.trim();
        t.len() >= 4
            && t.len() <= 256
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };

    // 1. Direct URL parse (`Location` header)
    if let Ok(parsed) = url::Url::parse(trimmed) {
        for (k, v) in parsed.query_pairs() {
            if k == "code" && is_valid_code(&v) {
                return Some(v.trim().to_string());
            }
        }
        if let Some(frag) = parsed.fragment() {
            for seg in frag.split('&') {
                if let Some((k, v)) = seg.split_once('=') {
                    if k.trim() == "code" && is_valid_code(v) {
                        return Some(v.trim().to_string());
                    }
                }
            }
        }
    }

    // 2. HTML / JS body scan (`?code=...`, `&code=...`, `#code=...`)
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i + 6 <= bytes.len() {
        let delim = bytes[i];
        if (delim == b'?' || delim == b'&' || delim == b'#')
            && trimmed[i + 1..].starts_with("code=")
        {
            let val_start = i + 6;
            let val_end = trimmed[val_start..]
                .find(|c: char| {
                    matches!(
                        c,
                        '&' | '#' | '\'' | '"' | '<' | '>' | ';' | ')' | ' ' | '\t' | '\r' | '\n'
                    )
                })
                .map(|off| val_start + off)
                .unwrap_or(trimmed.len());
            let cand = trimmed[val_start..val_end].trim();
            if is_valid_code(cand) {
                return Some(cand.to_string());
            }
        }
        i += 1;
    }
    None
}

/// Extracts the WeChat QR `uuid` from `open.weixin.qq.com/connect/qrconnect` HTML.
pub(super) fn parse_wx_qrconnect_uuid(html: &str) -> Option<String> {
    let take_token = |rest: &str| -> Option<String> {
        let tok: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if tok.len() >= 8 {
            Some(tok)
        } else {
            None
        }
    };
    if let Some(pos) = html.find("/connect/qrcode/") {
        if let Some(tok) = take_token(&html[pos + "/connect/qrcode/".len()..]) {
            return Some(tok);
        }
    }
    if let Some(pos) = html.find("uuid=") {
        if let Some(tok) = take_token(&html[pos + "uuid=".len()..]) {
            return Some(tok);
        }
    }
    None
}

/// Parses WeChat long-poll JS responses such as `window.wx_errcode=405;window.wx_code='041abc...';`.
pub(super) fn parse_wx_qr_poll_script(body: &str) -> Option<(i64, String)> {
    let err_pos = body.find("wx_errcode")?;
    let after_err = &body[err_pos + "wx_errcode".len()..];
    let eq_pos = after_err.find('=')?;
    let num_part = after_err[eq_pos + 1..].trim_start();
    let num_str: String = num_part
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    let errcode = num_str.parse::<i64>().ok()?;

    let mut wx_code = String::new();
    if let Some(code_pos) = body.find("wx_code") {
        let after_code = &body[code_pos + "wx_code".len()..];
        if let Some(eq_c) = after_code.find('=') {
            let val_part = after_code[eq_c + 1..].trim_start();
            if let Some(quote) = val_part.chars().next().filter(|&c| c == '\'' || c == '"') {
                let inner = &val_part[quote.len_utf8()..];
                if let Some(end_q) = inner.find(quote) {
                    wx_code = inner[..end_q].trim().to_string();
                }
            }
        }
    }
    Some((errcode, wx_code))
}

pub(super) fn merge_set_cookie_headers(
    headers: &reqwest::header::HeaderMap,
    jar: &mut HashMap<String, String>,
    raw_lines: &mut Vec<String>,
) {
    for val in headers.get_all(reqwest::header::SET_COOKIE) {
        let Ok(s) = val.to_str() else {
            continue;
        };
        raw_lines.push(format!("Set-Cookie: {s}"));
        let first_pair = s.split(';').next().unwrap_or("").trim();
        if let Some((k, v)) = first_pair.split_once('=') {
            let kt = k.trim();
            let vt = v.trim().trim_matches('"').trim();
            // Skip empty/deleted values so Set-Cookie deletions never overwrite valid tokens.
            if !kt.is_empty() && !vt.is_empty() {
                jar.insert(kt.to_string(), vt.to_string());
            }
        }
    }
}

pub(super) fn jar_to_cookie_header(jar: &HashMap<String, String>) -> String {
    let mut parts: Vec<String> = jar
        .iter()
        .filter(|(k, v)| {
            !k.is_empty()
                && !v.is_empty()
                && !k.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b';')
                && !v.bytes().any(|b| b < 0x20 || b == 0x7f || b == b';')
        })
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    parts.sort();
    parts.join("; ")
}

pub(super) fn build_qq_login_cookie_from_exchange(
    mode: QQQrLoginMode,
    set_cookies: &[String],
    req_data: &Value,
) -> (String, Option<String>) {
    let mut lines: Vec<String> = set_cookies.to_vec();
    let is_wechat = mode == QQQrLoginMode::WeChat;

    let musicid_str = req_data
        .get("str_musicid")
        .and_then(json_string_id)
        .or_else(|| req_data.get("musicid").and_then(json_string_id))
        .unwrap_or_default();
    let musickey = req_data
        .get("musickey")
        .or_else(|| req_data.get("qm_keyst"))
        .or_else(|| req_data.get("qqmusic_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_usable_qq_keyst(s))
        .unwrap_or("")
        .to_string();
    let euin = req_data
        .get("encryptUin")
        .or_else(|| req_data.get("euin"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0")
        .unwrap_or("")
        .to_string();
    let openid = req_data
        .get("openid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let unionid = req_data
        .get("unionid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let access_token = req_data
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let refresh_token = req_data
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    if !musicid_str.is_empty() {
        lines.push(format!("uin={musicid_str}"));
        if is_wechat {
            lines.push(format!("wxuin={musicid_str}"));
        }
    }
    if !euin.is_empty() {
        lines.push(format!("euin={euin}"));
    }
    if !musickey.is_empty() {
        lines.push(format!("qm_keyst={musickey}"));
        lines.push(format!("qqmusic_key={musickey}"));
    }
    if is_wechat {
        lines.push("login_type=1".to_string());
        lines.push("tmeLoginType=1".to_string());
        if !openid.is_empty() {
            lines.push(format!("wxopenid={openid}"));
        }
        if !unionid.is_empty() {
            lines.push(format!("wxunionid={unionid}"));
        }
        if !refresh_token.is_empty() {
            lines.push(format!("wxrefresh_token={refresh_token}"));
        }
    } else {
        lines.push("login_type=2".to_string());
        lines.push("tmeLoginType=2".to_string());
        if !openid.is_empty() {
            lines.push(format!("psrf_qqopenid={openid}"));
        }
        if !unionid.is_empty() {
            lines.push(format!("psrf_qqunionid={unionid}"));
        }
        if !access_token.is_empty() {
            lines.push(format!("psrf_qqaccess_token={access_token}"));
        }
        if !refresh_token.is_empty() {
            lines.push(format!("psrf_qqrefresh_token={refresh_token}"));
        }
    }

    let auth = parse_qq_cookie_auth(&lines.join("\n"));
    let nick = req_data
        .get("nick")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cookie = if auth.has_auth() {
        auth.normalized_cookie
    } else {
        String::new()
    };
    (cookie, nick)
}

/// Creates a new QQ Music QR code login session (`QQQrLoginMode::QQ` via `ptqrshow`, or
/// `QQQrLoginMode::WeChat` via `open.weixin.qq.com/connect/qrconnect`).
pub async fn create_qq_qr_session(mode: QQQrLoginMode) -> Result<QQQrSession, String> {
    match mode {
        QQQrLoginMode::QQ => {
            let t = qq_qr_rand_fraction();
            let url = format!(
                "https://ssl.ptlogin2.qq.com/ptqrshow?appid={QQ_QR_APPID}&e=2&l=M&s=5&d=72&v=4&t={t}&daid={QQ_QR_DAID}&pt_3rd_aid={QQ_QR_3RD_AID}"
            );
            let resp = QQ_QR_HTTP
                .get(&url)
                .header("Referer", QQ_QR_PTLOGIN_REFERER)
                .send()
                .await
                .map_err(|e| format!("获取 QQ 扫码登录二维码失败: {}", e.without_url()))?;
            if !resp.status().is_success() {
                return Err(format!("获取 QQ 登录二维码 HTTP {}", resp.status().as_u16()));
            }
            let mut jar = HashMap::new();
            let mut raw_cookies = Vec::new();
            merge_set_cookie_headers(resp.headers(), &mut jar, &mut raw_cookies);
            let qrsig = jar
                .get("qrsig")
                .cloned()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "QQ 登录接口未返回 qrsig 凭证".to_string())?;
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("读取 QQ 二维码图像失败: {}", e.without_url()))?
                .to_vec();
            if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
                return Err("QQ 登录二维码返回内容不是有效的 PNG 图像".to_string());
            }
            Ok(QQQrSession {
                qrsig,
                qr_png_bytes: bytes,
                mode: QQQrLoginMode::QQ,
                status: QQQrStatus::Waiting,
                status_text: "请使用手机 QQ 扫码登录".to_string(),
                last_code: None,
            })
        }
        QQQrLoginMode::WeChat => {
            let page_resp = QQ_QR_HTTP
                .get(QQ_QR_WX_CONNECT_URL)
                .header("Referer", QQ_REFERER)
                .send()
                .await
                .map_err(|e| format!("获取微信扫码登录页面失败: {}", e.without_url()))?;
            if !page_resp.status().is_success() {
                return Err(format!(
                    "获取微信登录二维码页面 HTTP {}",
                    page_resp.status().as_u16()
                ));
            }
            let html = page_resp
                .text()
                .await
                .map_err(|e| format!("读取微信扫码登录页面失败: {}", e.without_url()))?;
            let uuid = parse_wx_qrconnect_uuid(&html)
                .ok_or_else(|| "未能从微信登录页解析二维码 uuid".to_string())?;
            let qr_img_url = format!("https://open.weixin.qq.com/connect/qrcode/{uuid}");
            let img_resp = QQ_QR_HTTP
                .get(&qr_img_url)
                .header("Referer", "https://open.weixin.qq.com/")
                .send()
                .await
                .map_err(|e| format!("下载微信登录二维码图像失败: {}", e.without_url()))?;
            if !img_resp.status().is_success() {
                return Err(format!(
                    "获取微信登录二维码图像 HTTP {}",
                    img_resp.status().as_u16()
                ));
            }
            let bytes = img_resp
                .bytes()
                .await
                .map_err(|e| format!("读取微信登录二维码图像失败: {}", e.without_url()))?
                .to_vec();
            let valid_img = (bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n")
                || (bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF);
            if !valid_img {
                return Err("微信登录二维码返回内容不是有效的图像数据".to_string());
            }
            Ok(QQQrSession {
                qrsig: uuid,
                qr_png_bytes: bytes,
                mode: QQQrLoginMode::WeChat,
                status: QQQrStatus::Waiting,
                status_text: "请使用微信扫一扫登录 QQ 音乐".to_string(),
                last_code: None,
            })
        }
    }
}

pub(super) async fn complete_qq_qr_oauth_exchange(
    jump_url: &str,
    initial_jar: HashMap<String, String>,
    pt_nickname: &str,
) -> Result<QQQrPollResult, String> {
    let mut jar = initial_jar;
    let mut scratch_lines = Vec::new();

    // 1. Follow `check_sig` jump URL safely (no third-party redirects) to collect `p_skey` / `skey`
    let mut current_url = sanitize_qq_auth_url(jump_url)
        .ok_or_else(|| "QQ 登录跳转地址未通过官方域名校验".to_string())?;
    for _hop in 0..3 {
        let cookie_hdr = jar_to_cookie_header(&jar);
        let mut req = QQ_QR_HTTP
            .get(&current_url)
            .header("Referer", QQ_QR_PTLOGIN_REFERER);
        if !cookie_hdr.is_empty() {
            req = req.header("Cookie", cookie_hdr);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("校验 QQ 登录签名失败: {}", e.without_url()))?;
        merge_set_cookie_headers(resp.headers(), &mut jar, &mut scratch_lines);
        let status = resp.status();
        let next_loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        if status.is_redirection() {
            if let Some(loc) = next_loc {
                if let Some(safe_next) = sanitize_qq_auth_url(&loc) {
                    current_url = safe_next;
                    continue;
                }
            }
        }
        break;
    }

    let auth_skey = jar
        .get("p_skey")
        .or_else(|| jar.get("skey"))
        .cloned()
        .unwrap_or_default();
    if auth_skey.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 登录已完成签名校验但未获得 p_skey，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    // 2. Authorize QQ Music OAuth2 (`client_id=100497308`) to obtain temporary `code`
    let g_tk = compute_qq_gtk(&auth_skey);
    let now_ms = qq_qr_now_millis();
    let ui_uuid = qq_qr_pseudo_uuid();
    let form_params = [
        ("response_type", "code".to_string()),
        ("client_id", QQ_QR_3RD_AID.to_string()),
        ("redirect_uri", QQ_QR_REDIRECT_URI.to_string()),
        ("scope", "get_user_info,get_app_friends".to_string()),
        ("state", "state".to_string()),
        ("switch", String::new()),
        ("from_ptlogin", "1".to_string()),
        ("src", "1".to_string()),
        ("update_auth", "1".to_string()),
        ("openapi", "1010_1030".to_string()),
        ("g_tk", g_tk.to_string()),
        ("auth_time", now_ms.to_string()),
        ("ui", ui_uuid),
    ];
    let graph_cookie = jar_to_cookie_header(&jar);
    let auth_resp = QQ_QR_HTTP
        .post("https://graph.qq.com/oauth2.0/authorize")
        .header(
            "Referer",
            "https://graph.qq.com/oauth2.0/show?which=Login&display=pc&response_type=code&client_id=100497308",
        )
        .header("Origin", "https://graph.qq.com")
        .header("Cookie", graph_cookie)
        .form(&form_params)
        .send()
        .await
        .map_err(|e| format!("请求 QQ 互联授权码失败: {}", e.without_url()))?;

    let loc_opt = auth_resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body_text = auth_resp.text().await.unwrap_or_default();
    let oauth_code = loc_opt
        .as_deref()
        .and_then(extract_qq_oauth_code)
        .or_else(|| extract_qq_oauth_code(&body_text));

    let Some(code) = oauth_code else {
        crate::logger::warn(
            "qq_api",
            "QQ QR authorize did not return an OAuth2 code in Location or body",
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 互联授权未返回 code（可能触发二次安全校验），请重试或改用粘贴 Cookie"
                .to_string(),
            ..Default::default()
        });
    };

    // 3. Exchange OAuth `code` at `u.y.qq.com/cgi-bin/musicu.fcg` (`QQConnectLogin.LoginServer.QQLogin`)
    let login_body = json!({
        "comm": {
            "g_tk": g_tk,
            "platform": "yqq",
            "ct": 24,
            "cv": 0,
            "format": "json",
            "tmeAppID": "qqmusic"
        },
        "req": {
            "module": "QQConnectLogin.LoginServer",
            "method": "QQLogin",
            "param": {
                "code": code
            }
        }
    });
    let exchange_resp = QQ_QR_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&login_body)
        .send()
        .await
        .map_err(|e| format!("换取 QQ 音乐登录态失败: {}", e.without_url()))?;

    let mut set_cookies = Vec::new();
    let mut dummy_jar = HashMap::new();
    merge_set_cookie_headers(exchange_resp.headers(), &mut dummy_jar, &mut set_cookies);
    let exchange_json = exchange_resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析 QQ 音乐登录态响应失败: {}", e.without_url()))?;

    let req_code = exchange_json
        .pointer("/req/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let req_data = exchange_json.pointer("/req/data").unwrap_or(&Value::Null);
    if req_code != 0 {
        let err_hint = req_data
            .get("errtip")
            .or_else(|| req_data.get("errMsg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("换取音乐登录态失败");
        crate::logger::warn(
            "qq_api",
            &format!("QQConnectLogin.QQLogin failed req_code={req_code} hint={err_hint}"),
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: format!("QQ 音乐登录态换取失败 (code={req_code}): {err_hint}"),
            ..Default::default()
        });
    }

    let (cookie, api_nick) =
        build_qq_login_cookie_from_exchange(QQQrLoginMode::QQ, &set_cookies, req_data);
    if cookie.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "QQ 登录成功但未下发有效的 qm_keyst，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    let final_nick = api_nick.or_else(|| {
        let trimmed = pt_nickname.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    });
    crate::logger::info("qq_api", "QQ QR code login completed successfully");
    Ok(QQQrPollResult {
        status: QQQrStatus::Confirmed,
        message: "登录成功！正在同步 QQ 音乐账号与歌单...".to_string(),
        cookie: Some(cookie),
        nickname: final_nick,
        next_last_code: None,
    })
}

pub(super) async fn exchange_wx_code_for_qq_cookie(wx_code: &str) -> Result<QQQrPollResult, String> {
    let login_body = json!({
        "comm": {
            "g_tk": 5381,
            "platform": "yqq",
            "ct": 24,
            "cv": 0,
            "format": "json",
            "tmeAppID": "qqmusic",
            "tmeLoginType": "1"
        },
        "req": {
            "module": "music.login.LoginServer",
            "method": "Login",
            "param": {
                "strAppid": QQ_QR_WX_APPID,
                "code": wx_code
            }
        }
    });
    let resp = QQ_QR_HTTP
        .post(QQ_MUSICU_URL)
        .header("Referer", QQ_REFERER)
        .header("Origin", QQ_ORIGIN)
        .header("Content-Type", "application/json")
        .json(&login_body)
        .send()
        .await
        .map_err(|e| format!("换取微信 QQ 音乐登录态失败: {}", e.without_url()))?;

    let mut set_cookies = Vec::new();
    let mut dummy_jar = HashMap::new();
    merge_set_cookie_headers(resp.headers(), &mut dummy_jar, &mut set_cookies);
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析微信 QQ 音乐登录响应失败: {}", e.without_url()))?;

    let req_code = json
        .pointer("/req/code")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let req_data = json.pointer("/req/data").unwrap_or(&Value::Null);
    if req_code != 0 {
        let err_hint = req_data
            .get("errtip")
            .or_else(|| req_data.get("errMsg"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("微信登录态换取失败");
        crate::logger::warn(
            "qq_api",
            &format!("WeChat music.login.LoginServer.Login failed req_code={req_code} hint={err_hint}"),
        );
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: format!("微信登录 QQ 音乐失败 (code={req_code}): {err_hint}"),
            ..Default::default()
        });
    }

    let (cookie, nick) =
        build_qq_login_cookie_from_exchange(QQQrLoginMode::WeChat, &set_cookies, req_data);
    if cookie.is_empty() {
        return Ok(QQQrPollResult {
            status: QQQrStatus::Error,
            message: "微信授权成功但未返回有效 qm_keyst，请重试或改用粘贴 Cookie".to_string(),
            ..Default::default()
        });
    }

    crate::logger::info("qq_api", "WeChat QR code login for QQ Music completed successfully");
    Ok(QQQrPollResult {
        status: QQQrStatus::Confirmed,
        message: "微信扫码登录成功！正在同步 QQ 音乐账号与歌单...".to_string(),
        cookie: Some(cookie),
        nickname: nick,
        next_last_code: None,
    })
}

/// Polls an active [`QQQrSession`] once (bounded `<= 12s`). When the user confirms on mobile,
/// completes the official OAuth2 / `musicu.fcg` login exchange and returns the full normalized
/// QQ Music cookie (`uin`/`wxuin` + `qm_keyst`/`qqmusic_key`).
pub async fn poll_qq_qr_session(session: &QQQrSession) -> Result<QQQrPollResult, String> {
    let qrsig = session.qrsig.trim();
    if qrsig.is_empty() {
        return Err("无效的 QQ 音乐二维码会话凭证".to_string());
    }

    match session.mode {
        QQQrLoginMode::QQ => {
            let ptqrtoken = compute_qq_ptqrtoken(qrsig);
            let now_ms = qq_qr_now_millis();
            let poll_url = format!(
                "https://ssl.ptlogin2.qq.com/ptqrlogin?u1=https%3A%2F%2Fgraph.qq.com%2Foauth2.0%2Flogin_jump&ptqrtoken={ptqrtoken}&ptredirect=0&h=1&t=1&g=1&from_ui=1&ptlang=2052&action=0-0-{now_ms}&js_ver=23111510&js_type=1&login_sig=&pt_uistyle=40&aid={QQ_QR_APPID}&daid={QQ_QR_DAID}&pt_3rd_aid={QQ_QR_3RD_AID}&"
            );
            let resp = QQ_QR_HTTP
                .get(&poll_url)
                .header("Referer", QQ_QR_PTLOGIN_REFERER)
                .header("Cookie", format!("qrsig={qrsig}"))
                .send()
                .await
                .map_err(|e| format!("轮询 QQ 扫码状态失败: {}", e.without_url()))?;
            if !resp.status().is_success() {
                return Err(format!("QQ 扫码轮询 HTTP {}", resp.status().as_u16()));
            }
            let mut initial_jar = HashMap::new();
            let mut raw_lines = Vec::new();
            merge_set_cookie_headers(resp.headers(), &mut initial_jar, &mut raw_lines);
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 QQ 扫码轮询响应失败: {}", e.without_url()))?;
            let parsed = parse_ptui_cb(&text)
                .ok_or_else(|| "无法解析 QQ 扫码轮询响应".to_string())?;

            match parsed.code.as_str() {
                "66" => Ok(QQQrPollResult {
                    status: QQQrStatus::Waiting,
                    message: "请使用手机 QQ 扫码登录".to_string(),
                    ..Default::default()
                }),
                "67" => Ok(QQQrPollResult {
                    status: QQQrStatus::Scanned,
                    message: "已扫码，请在手机 QQ 上确认登录".to_string(),
                    ..Default::default()
                }),
                "65" => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "二维码已过期，请点击刷新".to_string(),
                    ..Default::default()
                }),
                "68" => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "已取消本次 QQ 扫码登录，请点击刷新重试".to_string(),
                    ..Default::default()
                }),
                "0" => {
                    if parsed.jump_url.is_empty() {
                        return Ok(QQQrPollResult {
                            status: QQQrStatus::Error,
                            message: "QQ 扫码确认后未返回签名校验链接，请刷新重试".to_string(),
                            ..Default::default()
                        });
                    }
                    complete_qq_qr_oauth_exchange(&parsed.jump_url, initial_jar, &parsed.nickname)
                        .await
                }
                _ => Ok(QQQrPollResult {
                    status: QQQrStatus::Error,
                    message: if !parsed.message.is_empty() {
                        parsed.message
                    } else {
                        format!("QQ 扫码返回未知状态 ({})", parsed.code)
                    },
                    ..Default::default()
                }),
            }
        }
        QQQrLoginMode::WeChat => {
            let encoded_uuid =
                percent_encoding::utf8_percent_encode(qrsig, percent_encoding::NON_ALPHANUMERIC)
                    .to_string();
            let mut poll_url =
                format!("https://lp.open.weixin.qq.com/connect/l/qrconnect?uuid={encoded_uuid}");
            if let Some(last) = session.last_code {
                poll_url.push_str(&format!("&last={last}"));
            }
            let resp = match QQ_QR_HTTP
                .get(&poll_url)
                .header("Referer", "https://open.weixin.qq.com/")
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) if e.is_timeout() => {
                    // Long-poll idle timeout simply means no user action yet.
                    let (status, message) = if session.last_code == Some(404) {
                        (
                            QQQrStatus::Scanned,
                            "已扫码，请在微信手机端确认登录".to_string(),
                        )
                    } else {
                        (
                            QQQrStatus::Waiting,
                            "请使用微信扫一扫登录 QQ 音乐".to_string(),
                        )
                    };
                    return Ok(QQQrPollResult {
                        status,
                        message,
                        next_last_code: session.last_code,
                        ..Default::default()
                    });
                }
                Err(e) => return Err(format!("轮询微信扫码状态失败: {e}")),
            };
            if !resp.status().is_success() {
                return Err(format!("微信扫码轮询 HTTP {}", resp.status().as_u16()));
            }
            let body = resp
                .text()
                .await
                .map_err(|e| format!("读取微信扫码轮询响应失败: {}", e.without_url()))?;
            let (errcode, wx_code) = parse_wx_qr_poll_script(&body)
                .ok_or_else(|| "无法解析微信扫码轮询响应".to_string())?;
            match errcode {
                408 => Ok(QQQrPollResult {
                    status: QQQrStatus::Waiting,
                    message: "请使用微信扫一扫登录 QQ 音乐".to_string(),
                    next_last_code: None,
                    ..Default::default()
                }),
                404 => Ok(QQQrPollResult {
                    status: QQQrStatus::Scanned,
                    message: "已扫码，请在微信手机端确认登录".to_string(),
                    next_last_code: Some(404),
                    ..Default::default()
                }),
                403 => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "已取消微信登录授权，请点击刷新重试".to_string(),
                    next_last_code: Some(403),
                    ..Default::default()
                }),
                402 | 500 => Ok(QQQrPollResult {
                    status: QQQrStatus::Expired,
                    message: "微信二维码已过期，请点击刷新".to_string(),
                    next_last_code: None,
                    ..Default::default()
                }),
                405 => {
                    if wx_code.is_empty() {
                        return Ok(QQQrPollResult {
                            status: QQQrStatus::Error,
                            message: "微信确认登录但未返回授权码，请点击刷新重试".to_string(),
                            ..Default::default()
                        });
                    }
                    exchange_wx_code_for_qq_cookie(&wx_code).await
                }
                other => Ok(QQQrPollResult {
                    status: QQQrStatus::Error,
                    message: format!("微信扫码返回未知状态 ({other})"),
                    ..Default::default()
                }),
            }
        }
    }
}

