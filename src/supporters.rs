//! Live supporters & GitHub contributors fetcher for the About & Updates screen.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

pub const GITHUB_CONTRIBUTORS_API: &str =
    "https://api.github.com/repos/N20xDuli/AM-Light/contributors?per_page=30";
pub const REMOTE_SUPPORTERS_JSON_URL: &str =
    "https://raw.githubusercontent.com/N20xDuli/AM-Light/main/supporters.json";
pub const AFDIAN_SUPPORT_URL: &str = "https://afdian.com/a/amlight";
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupporterKind {
    Donor,
    Contributor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupporterEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub avatar_url: Option<String>,
    pub profile_url: Option<String>,
    pub kind: SupporterKind,
    pub contributions: Option<u32>,
}

fn sanitize_http_url(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn resized_github_avatar_url(raw: Option<&str>) -> Option<String> {
    let url = sanitize_http_url(raw)?;
    if url.contains("avatars.githubusercontent.com") && !url.contains("s=") {
        let sep = if url.contains('?') { '&' } else { '?' };
        Some(format!("{url}{sep}s=96"))
    } else {
        Some(url)
    }
}

fn is_bot_login(login: &str, user_type: &str) -> bool {
    user_type.eq_ignore_ascii_case("Bot") || login.to_ascii_lowercase().ends_with("[bot]")
}

/// Parses GitHub REST API `/contributors` array, excluding bot accounts.
pub fn parse_github_contributors_json(val: &Value) -> Result<Vec<SupporterEntry>, String> {
    let arr = val
        .as_array()
        .ok_or_else(|| "GitHub 贡献者响应格式无效".to_string())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(login) = item
            .get("login")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let user_type = item.get("type").and_then(Value::as_str).unwrap_or("");
        if is_bot_login(login, user_type) {
            continue;
        }
        let contributions = item
            .get("contributions")
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32);
        let description = match contributions {
            Some(n) if n > 0 => format!("贡献者 · {n} 次提交"),
            _ => "贡献者".to_string(),
        };
        out.push(SupporterEntry {
            id: format!("gh:{}", login.to_ascii_lowercase()),
            name: login.to_string(),
            description,
            avatar_url: resized_github_avatar_url(item.get("avatar_url").and_then(Value::as_str)),
            profile_url: sanitize_http_url(item.get("html_url").and_then(Value::as_str))
                .or_else(|| Some(format!("https://github.com/{login}"))),
            kind: SupporterKind::Contributor,
            contributions,
        });
    }
    Ok(out)
}

/// Parses optional remote `supporters.json` (either a top-level array or `{"supporters": [...]}`).
pub fn parse_remote_supporters_json(val: &Value) -> Vec<SupporterEntry> {
    let Some(arr) = val
        .as_array()
        .or_else(|| val.get("supporters").and_then(Value::as_array))
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let kind = match item
            .get("kind")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("contributor") => SupporterKind::Contributor,
            _ => SupporterKind::Donor,
        };
        let default_desc = match kind {
            SupporterKind::Donor => "赞助者",
            SupporterKind::Contributor => "贡献者",
        };
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_desc)
            .to_string();
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("sup:{idx}:{}", name.to_ascii_lowercase()));
        out.push(SupporterEntry {
            id,
            name: name.to_string(),
            description,
            avatar_url: sanitize_http_url(item.get("avatar_url").and_then(Value::as_str)),
            profile_url: sanitize_http_url(item.get("profile_url").and_then(Value::as_str)),
            kind,
            contributions: item
                .get("contributions")
                .and_then(Value::as_u64)
                .map(|n| n.min(u32::MAX as u64) as u32),
        });
    }
    out
}

/// Built-in donors shown immediately on About -> Supporters and merged ahead of GitHub
/// contributors. Remote `supporters.json` entries with matching `id` override these cleanly.
pub fn builtin_donors() -> Vec<SupporterEntry> {
    vec![SupporterEntry {
        id: "qq:3879939296".to_string(),
        name: "QQ 3879939296".to_string(),
        description: "捐献者".to_string(),
        avatar_url: Some("https://q1.qlogo.cn/g?b=qq&nk=3879939296&s=640".to_string()),
        profile_url: None,
        kind: SupporterKind::Donor,
        contributions: None,
    }]
}

/// Merges donors ahead of GitHub contributors, deduplicating case-insensitively by id, name, or
/// profile URL while attaching commit counts and avatar fallbacks when entries match.
pub fn merge_supporters(
    donors: Vec<SupporterEntry>,
    contributors: Vec<SupporterEntry>,
) -> Vec<SupporterEntry> {
    let mut merged: Vec<SupporterEntry> = Vec::with_capacity(donors.len() + contributors.len());
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_urls: HashSet<String> = HashSet::new();

    for d in donors {
        let ik = d.id.trim().to_ascii_lowercase();
        if !ik.is_empty() && seen_ids.contains(&ik) {
            if d.avatar_url.is_some() {
                if let Some(existing) = merged
                    .iter_mut()
                    .find(|e| e.id.trim().to_ascii_lowercase() == ik)
                {
                    if existing.avatar_url.is_none() {
                        existing.avatar_url = d.avatar_url;
                    }
                }
            }
            continue;
        }
        let nk = d.name.trim().to_ascii_lowercase();
        if seen_names.contains(&nk) {
            continue;
        }
        if let Some(ref u) = d.profile_url {
            let uk = u.trim().trim_end_matches('/').to_ascii_lowercase();
            if seen_urls.contains(&uk) {
                continue;
            }
            seen_urls.insert(uk);
        }
        if !ik.is_empty() {
            seen_ids.insert(ik);
        }
        seen_names.insert(nk);
        merged.push(d);
    }

    for c in contributors {
        let ik = c.id.trim().to_ascii_lowercase();
        let nk = c.name.trim().to_ascii_lowercase();
        let uk = c
            .profile_url
            .as_deref()
            .map(|u| u.trim().trim_end_matches('/').to_ascii_lowercase());
        if let Some(existing) = merged.iter_mut().find(|e| {
            (!ik.is_empty() && e.id.trim().to_ascii_lowercase() == ik)
                || e.name.trim().to_ascii_lowercase() == nk
                || (uk.is_some()
                    && e.profile_url
                        .as_deref()
                        .map(|u| u.trim().trim_end_matches('/').to_ascii_lowercase())
                        == uk)
        }) {
            if existing.avatar_url.is_none() {
                existing.avatar_url = c.avatar_url;
            }
            if existing.contributions.is_none() {
                existing.contributions = c.contributions;
            }
            continue;
        }
        if !ik.is_empty() {
            seen_ids.insert(ik);
        }
        if let Some(u) = uk {
            seen_urls.insert(u);
        }
        seen_names.insert(nk);
        merged.push(c);
    }

    merged
}

async fn fetch_contributors_inner(client: &reqwest::Client) -> Result<Vec<SupporterEntry>, String> {
    let resp = client
        .get(GITHUB_CONTRIBUTORS_API)
        .timeout(Duration::from_secs(10))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("获取贡献者失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("获取贡献者失败: HTTP {}", resp.status().as_u16()));
    }
    let val = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("解析贡献者数据失败: {e}"))?;
    parse_github_contributors_json(&val)
}

async fn fetch_remote_donors_inner(client: &reqwest::Client) -> Vec<SupporterEntry> {
    let Ok(resp) = client
        .get(REMOTE_SUPPORTERS_JSON_URL)
        .timeout(Duration::from_secs(8))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    resp.json::<Value>()
        .await
        .map(|v| parse_remote_supporters_json(&v))
        .unwrap_or_default()
}

/// Concurrently fetches live GitHub contributors and optional repo-hosted `supporters.json`.
/// Retries via the playback proxy-aware browser pool if the updater pool cannot reach GitHub.
pub async fn fetch_supporters_live() -> Result<Vec<SupporterEntry>, String> {
    let client = crate::http_client::updater_client()?;
    let (remote_donors, mut contrib_res) = tokio::join!(
        fetch_remote_donors_inner(&client),
        fetch_contributors_inner(&client)
    );
    if contrib_res.is_err() {
        let fallback_client = crate::http_client::browser_api();
        if let Ok(items) = fetch_contributors_inner(&fallback_client).await {
            contrib_res = Ok(items);
        }
    }
    let mut combined_donors = remote_donors;
    combined_donors.extend(builtin_donors());
    match contrib_res {
        Ok(contributors) => Ok(merge_supporters(combined_donors, contributors)),
        Err(err) => {
            let all_donors = merge_supporters(combined_donors, Vec::new());
            if !all_donors.is_empty() {
                Ok(all_donors)
            } else {
                Err(err)
            }
        }
    }
}

async fn download_avatar_with_client(
    client: &reqwest::Client,
    safe_url: &str,
) -> Result<Vec<u8>, String> {
    let resp = client
        .get(safe_url)
        .timeout(Duration::from_secs(15))
        .header("Accept", "image/png,image/jpeg,image/webp,image/*;q=0.8")
        .send()
        .await
        .map_err(|e| format!("下载头像失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载头像失败: HTTP {}", resp.status().as_u16()));
    }
    if resp.content_length().is_some_and(|len| len > MAX_AVATAR_BYTES as u64) {
        return Err("头像文件过大".to_string());
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取头像数据失败: {e}"))?;
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return Err("头像数据长度无效".to_string());
    }
    Ok(bytes.to_vec())
}

/// Downloads supporter avatar bytes via the updater HTTP pool, falling back to the zero-cookie
/// CDN pool (which honors playback proxy settings) if the updater route fails (bounded to 2 MiB).
pub async fn fetch_supporter_avatar_bytes(url: &str) -> Result<Vec<u8>, String> {
    let safe_url = sanitize_http_url(Some(url)).ok_or_else(|| "无效的头像地址".to_string())?;
    let primary_err = match crate::http_client::updater_client() {
        Ok(client) => match download_avatar_with_client(&client, &safe_url).await {
            Ok(bytes) => return Ok(bytes),
            Err(err) => err,
        },
        Err(err) => err,
    };
    let fallback = crate::http_client::cdn_media();
    download_avatar_with_client(&fallback, &safe_url)
        .await
        .map_err(|fb_err| format!("{primary_err}; fallback: {fb_err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_github_contributors_filters_bots_and_sizes_avatars() {
        let payload = json!([
            {
                "login": "N20xDuli",
                "type": "User",
                "avatar_url": "https://avatars.githubusercontent.com/u/116714338?v=4",
                "html_url": "https://github.com/N20xDuli",
                "contributions": 188
            },
            {
                "login": "dependabot[bot]",
                "type": "Bot",
                "avatar_url": "https://avatars.githubusercontent.com/in/29110?v=4",
                "html_url": "https://github.com/apps/dependabot",
                "contributions": 5
            },
            {
                "login": "ShiomiMio",
                "type": "User",
                "avatar_url": "https://avatars.githubusercontent.com/u/76614380?v=4",
                "html_url": "https://github.com/ShiomiMio",
                "contributions": 3
            }
        ]);
        let list = parse_github_contributors_json(&payload).expect("valid contributors json");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "N20xDuli");
        assert_eq!(list[0].description, "贡献者 · 188 次提交");
        assert_eq!(list[0].kind, SupporterKind::Contributor);
        assert_eq!(list[0].contributions, Some(188));
        assert!(list[0]
            .avatar_url
            .as_deref()
            .is_some_and(|u| u.ends_with("&s=96")));
        assert_eq!(list[1].name, "ShiomiMio");
    }

    #[test]
    fn parse_remote_supporters_and_merge_deduplicates_case_insensitively() {
        let donors_json = json!({
            "supporters": [
                {
                    "name": "TestSponsor",
                    "description": "爱发电赞助者",
                    "avatar_url": "https://example.com/sponsor.png",
                    "profile_url": "https://afdian.com/a/testsponsor",
                    "kind": "donor"
                },
                {
                    "name": "shiomimio",
                    "description": "赞助者 & 贡献者",
                    "profile_url": "https://github.com/ShiomiMio/"
                },
                {
                    "name": "",
                    "description": "skip empty"
                }
            ]
        });
        let donors = parse_remote_supporters_json(&donors_json);
        assert_eq!(donors.len(), 2);
        let contributors = vec![
            SupporterEntry {
                id: "gh:shiomimio".to_string(),
                name: "ShiomiMio".to_string(),
                description: "贡献者 · 3 次提交".to_string(),
                avatar_url: Some("https://avatars.githubusercontent.com/u/76614380?v=4&s=96".to_string()),
                profile_url: Some("https://github.com/ShiomiMio".to_string()),
                kind: SupporterKind::Contributor,
                contributions: Some(3),
            },
            SupporterEntry {
                id: "gh:jayjiang511".to_string(),
                name: "JayJiang511".to_string(),
                description: "贡献者 · 1 次提交".to_string(),
                avatar_url: None,
                profile_url: Some("https://github.com/JayJiang511".to_string()),
                kind: SupporterKind::Contributor,
                contributions: Some(1),
            },
        ];
        let merged = merge_supporters(donors, contributors);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].name, "TestSponsor");
        assert_eq!(merged[0].kind, SupporterKind::Donor);
        assert_eq!(merged[1].name, "shiomimio");
        assert_eq!(merged[1].contributions, Some(3));
        assert!(merged[1].avatar_url.is_some());
        assert_eq!(merged[2].name, "JayJiang511");
    }

    #[test]
    fn builtin_donors_contains_qq_donator_with_qlogo_avatar() {
        let donors = builtin_donors();
        assert_eq!(donors.len(), 1);
        let qq = &donors[0];
        assert_eq!(qq.id, "qq:3879939296");
        assert_eq!(qq.name, "QQ 3879939296");
        assert_eq!(qq.description, "捐献者");
        assert_eq!(
            qq.avatar_url.as_deref(),
            Some("https://q1.qlogo.cn/g?b=qq&nk=3879939296&s=640")
        );
        assert_eq!(qq.profile_url, None);
        assert_eq!(qq.kind, SupporterKind::Donor);
        assert_eq!(qq.contributions, None);
    }

    #[test]
    fn merge_supporters_dedups_by_id_and_places_donors_before_contributors() {
        let remote_override = parse_remote_supporters_json(&json!([
            {
                "id": "QQ:3879939296",
                "name": "CustomNickname",
                "description": "捐献者",
                "kind": "donor"
            }
        ]));
        let mut combined_donors = remote_override;
        combined_donors.extend(builtin_donors());

        let contributors = vec![SupporterEntry {
            id: "gh:n20xduli".to_string(),
            name: "N20xDuli".to_string(),
            description: "贡献者 · 188 次提交".to_string(),
            avatar_url: Some(
                "https://avatars.githubusercontent.com/u/116714338?v=4&s=96".to_string(),
            ),
            profile_url: Some("https://github.com/N20xDuli".to_string()),
            kind: SupporterKind::Contributor,
            contributions: Some(188),
        }];

        let merged = merge_supporters(combined_donors, contributors);
        assert_eq!(merged.len(), 2, "remote id override must deduplicate builtin donor");
        assert_eq!(merged[0].id, "QQ:3879939296");
        assert_eq!(merged[0].name, "CustomNickname");
        assert_eq!(merged[0].kind, SupporterKind::Donor);
        assert_eq!(
            merged[0].avatar_url.as_deref(),
            Some("https://q1.qlogo.cn/g?b=qq&nk=3879939296&s=640"),
            "override without avatar_url must inherit builtin q1.qlogo.cn avatar"
        );
        assert_eq!(merged[1].name, "N20xDuli");
        assert_eq!(merged[1].kind, SupporterKind::Contributor);
    }
}
