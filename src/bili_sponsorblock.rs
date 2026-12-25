//! PiliPlus-inspired SponsorBlock (空降助手) integration for Bilibili videos.
//!
//! Fetches crowd-sourced segment timestamps from `https://bsbsb.top/api/skipSegments` without
//! sending any Bilibili account cookies. Response parsing is a pure function over
//! `serde_json::Value` so every schema edge case is verified offline.

use crate::theme::Color;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

const SPONSORBLOCK_API_URL: &str = "https://bsbsb.top/api/skipSegments";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

/// Crowd-sourced SponsorBlock segment categories supported on Bilibili.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SponsorBlockCategory {
    Sponsor,
    SelfPromo,
    Intro,
    Outro,
    Interaction,
}

impl SponsorBlockCategory {
    pub const ALL: [SponsorBlockCategory; 5] = [
        Self::Sponsor,
        Self::SelfPromo,
        Self::Intro,
        Self::Outro,
        Self::Interaction,
    ];

    pub fn api_name(self) -> &'static str {
        match self {
            Self::Sponsor => "sponsor",
            Self::SelfPromo => "selfpromo",
            Self::Intro => "intro",
            Self::Outro => "outro",
            Self::Interaction => "interaction",
        }
    }

    pub fn from_api_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sponsor" => Some(Self::Sponsor),
            "selfpromo" => Some(Self::SelfPromo),
            "intro" => Some(Self::Intro),
            "outro" => Some(Self::Outro),
            "interaction" => Some(Self::Interaction),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sponsor => "广告赞助",
            Self::SelfPromo => "自我推广",
            Self::Intro => "片头",
            Self::Outro => "片尾",
            Self::Interaction => "互动提醒",
        }
    }

    pub fn skipped_toast_label(self) -> &'static str {
        match self {
            Self::Sponsor => "已跳过广告赞助 · 点击撤销",
            Self::SelfPromo => "已跳过自我推广 · 点击撤销",
            Self::Intro => "已跳过片头 · 点击撤销",
            Self::Outro => "已跳过片尾 · 点击撤销",
            Self::Interaction => "已跳过互动提醒 · 点击撤销",
        }
    }

    pub fn bar_color(self) -> Color {
        match self {
            Self::Sponsor => Color::rgb(0x22, 0xC5, 0x5E),     // #22C55E green
            Self::SelfPromo => Color::rgb(0xFA, 0xCC, 0x15),   // #FACC15 yellow
            Self::Intro => Color::rgb(0x06, 0xB6, 0xD4),       // #06B6D4 cyan
            Self::Outro => Color::rgb(0x3B, 0x82, 0xF6),       // #3B82F6 blue
            Self::Interaction => Color::rgb(0xC0, 0x84, 0xFC), // #C084FC purple
        }
    }
}

/// One validated SponsorBlock skip segment for a Bilibili video.
#[derive(Clone, Debug, PartialEq)]
pub struct SponsorSegment {
    pub uuid: String,
    pub cid: Option<u64>,
    pub category: SponsorBlockCategory,
    pub start_sec: f64,
    pub end_sec: f64,
    pub action_type: String,
}

fn parse_optional_cid(val: Option<&Value>) -> Option<u64> {
    match val? {
        Value::Number(n) => n.as_u64().filter(|&v| v > 0),
        Value::String(s) => s.trim().parse::<u64>().ok().filter(|&v| v > 0),
        _ => None,
    }
}

/// Pure parser for `https://bsbsb.top/api/skipSegments` JSON array responses.
///
/// - Drops segments whose duration is `<= 0.4s` or with non-finite / negative timestamps.
/// - Drops non-skip marker actions (`poi`, `full`, `chapter`).
/// - When `expected_cid` is `Some(c)` (`c > 0`) and a segment carries a non-zero `cid`,
///   retains only segments matching `expected_cid`.
/// - Deduplicates by `uuid` and sorts ascending by `(start_sec, end_sec)`.
pub fn parse_sponsor_segments(
    json: &serde_json::Value,
    expected_cid: Option<u64>,
) -> Vec<SponsorSegment> {
    let Some(arr) = json.as_array() else {
        return Vec::new();
    };
    let expected_cid = expected_cid.filter(|&c| c > 0);
    let mut out = Vec::with_capacity(arr.len());
    let mut seen_uuids = HashSet::with_capacity(arr.len());

    for item in arr {
        let Some(cat) = item
            .get("category")
            .and_then(Value::as_str)
            .and_then(SponsorBlockCategory::from_api_name)
        else {
            continue;
        };
        let action_type = item
            .get("actionType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("skip")
            .to_ascii_lowercase();
        if action_type != "skip" {
            continue;
        }
        let Some(seg_arr) = item.get("segment").and_then(Value::as_array) else {
            continue;
        };
        if seg_arr.len() < 2 {
            continue;
        }
        let Some(start_sec) = seg_arr[0].as_f64() else {
            continue;
        };
        let Some(end_sec) = seg_arr[1].as_f64() else {
            continue;
        };
        if !start_sec.is_finite()
            || !end_sec.is_finite()
            || start_sec < 0.0
            || end_sec <= start_sec + 0.4
        {
            continue;
        }
        let seg_cid = parse_optional_cid(item.get("cid"));
        if let (Some(exp), Some(actual)) = (expected_cid, seg_cid) {
            if actual != exp {
                continue;
            }
        }
        let uuid = item
            .get("UUID")
            .or_else(|| item.get("uuid"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}-{start_sec:.2}-{end_sec:.2}", cat.api_name()));
        if !seen_uuids.insert(uuid.clone()) {
            continue;
        }
        out.push(SponsorSegment {
            uuid,
            cid: seg_cid,
            category: cat,
            start_sec,
            end_sec,
            action_type,
        });
    }

    out.sort_by(|a, b| {
        a.start_sec
            .total_cmp(&b.start_sec)
            .then_with(|| a.end_sec.total_cmp(&b.end_sec))
    });
    out
}

/// Fetches SponsorBlock skip segments for `bvid` from `bsbsb.top`.
///
/// Strictly omits Bilibili cookies, applies a 6-second timeout, and treats HTTP 404
/// ("no segments submitted for this video") as `Ok(Vec::new())`.
pub async fn fetch_sponsor_segments(
    bvid: &str,
    cid: Option<u64>,
    categories: &[SponsorBlockCategory],
) -> Result<Vec<SponsorSegment>, String> {
    let bvid = bvid.trim();
    if bvid.is_empty() || categories.is_empty() {
        return Ok(Vec::new());
    }
    let cat_names: Vec<&'static str> = categories.iter().map(|c| c.api_name()).collect();
    let cats_json = serde_json::to_string(&cat_names)
        .map_err(|e| format!("序列化空降助手分类失败: {e}"))?;

    let resp = crate::http_client::browser_api()
        .get(SPONSORBLOCK_API_URL)
        .timeout(REQUEST_TIMEOUT)
        .query(&[("videoID", bvid), ("categories", cats_json.as_str())])
        .send()
        .await
        .map_err(|e| format!("空降助手请求失败: {e}"))?;

    if resp.status().as_u16() == 404 {
        return Ok(Vec::new());
    }
    if !resp.status().is_success() {
        return Err(format!("空降助手 HTTP {}", resp.status().as_u16()));
    }
    let json = resp
        .json::<Value>()
        .await
        .map_err(|e| format!("空降助手响应解析失败: {e}"))?;
    Ok(parse_sponsor_segments(&json, cid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn category_metadata_matches_contract() {
        assert_eq!(SponsorBlockCategory::ALL.len(), 5);
        assert_eq!(SponsorBlockCategory::Sponsor.api_name(), "sponsor");
        assert_eq!(SponsorBlockCategory::SelfPromo.api_name(), "selfpromo");
        assert_eq!(SponsorBlockCategory::Intro.api_name(), "intro");
        assert_eq!(SponsorBlockCategory::Outro.api_name(), "outro");
        assert_eq!(SponsorBlockCategory::Interaction.api_name(), "interaction");

        assert_eq!(SponsorBlockCategory::Sponsor.label(), "广告赞助");
        assert_eq!(SponsorBlockCategory::SelfPromo.label(), "自我推广");
        assert_eq!(SponsorBlockCategory::Intro.label(), "片头");
        assert_eq!(SponsorBlockCategory::Outro.label(), "片尾");
        assert_eq!(SponsorBlockCategory::Interaction.label(), "互动提醒");

        assert_eq!(
            SponsorBlockCategory::Sponsor.bar_color(),
            Color::rgb(0x22, 0xC5, 0x5E)
        );
        assert_eq!(
            SponsorBlockCategory::SelfPromo.bar_color(),
            Color::rgb(0xFA, 0xCC, 0x15)
        );
        assert_eq!(
            SponsorBlockCategory::Intro.bar_color(),
            Color::rgb(0x06, 0xB6, 0xD4)
        );
        assert_eq!(
            SponsorBlockCategory::Outro.bar_color(),
            Color::rgb(0x3B, 0x82, 0xF6)
        );
        assert_eq!(
            SponsorBlockCategory::Interaction.bar_color(),
            Color::rgb(0xC0, 0x84, 0xFC)
        );
    }

    #[test]
    fn parse_sponsor_segments_filters_cid_duration_action_and_sorts() {
        let payload = json!([
            {
                "UUID": "seg-outro",
                "cid": "1001",
                "category": "outro",
                "actionType": "skip",
                "segment": [210.0, 235.5]
            },
            {
                "UUID": "seg-sponsor",
                "cid": 1001,
                "category": "sponsor",
                "actionType": "skip",
                "segment": [45.0, 78.2]
            },
            {
                "UUID": "seg-sponsor",
                "cid": 1001,
                "category": "sponsor",
                "actionType": "skip",
                "segment": [45.0, 78.2]
            },
            {
                "UUID": "seg-other-part",
                "cid": "2002",
                "category": "sponsor",
                "actionType": "skip",
                "segment": [10.0, 25.0]
            },
            {
                "UUID": "seg-no-cid-intro",
                "cid": "",
                "category": "intro",
                "actionType": "skip",
                "segment": [0.0, 12.0]
            },
            {
                "UUID": "seg-too-short",
                "cid": "1001",
                "category": "interaction",
                "actionType": "skip",
                "segment": [90.0, 90.3]
            },
            {
                "UUID": "seg-poi",
                "cid": "1001",
                "category": "sponsor",
                "actionType": "poi",
                "segment": [120.0, 140.0]
            },
            {
                "UUID": "seg-unknown-cat",
                "cid": "1001",
                "category": "filler",
                "actionType": "skip",
                "segment": [150.0, 165.0]
            },
            {
                "UUID": "seg-selfpromo",
                "category": "selfpromo",
                "segment": [100.0, 115.0]
            }
        ]);

        let segs = parse_sponsor_segments(&payload, Some(1001));
        assert_eq!(segs.len(), 4);
        assert_eq!(segs[0].uuid, "seg-no-cid-intro");
        assert_eq!(segs[0].cid, None);
        assert_eq!(segs[0].category, SponsorBlockCategory::Intro);
        assert!((segs[0].start_sec - 0.0).abs() < 1e-6);

        assert_eq!(segs[1].uuid, "seg-sponsor");
        assert_eq!(segs[1].cid, Some(1001));
        assert_eq!(segs[1].category, SponsorBlockCategory::Sponsor);

        assert_eq!(segs[2].uuid, "seg-selfpromo");
        assert_eq!(segs[2].action_type, "skip");
        assert_eq!(segs[2].category, SponsorBlockCategory::SelfPromo);

        assert_eq!(segs[3].uuid, "seg-outro");
        assert_eq!(segs[3].cid, Some(1001));
        assert_eq!(segs[3].category, SponsorBlockCategory::Outro);

        // When expected_cid is None, segments from all parts are returned
        let all_segs = parse_sponsor_segments(&payload, None);
        assert_eq!(all_segs.len(), 5);
        assert!(all_segs.iter().any(|s| s.uuid == "seg-other-part"));

        // Non-array JSON safely yields empty vec
        assert!(parse_sponsor_segments(&json!({"error": "not found"}), Some(1001)).is_empty());
    }
}
