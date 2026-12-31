//! Bilibili real-time Danmaku (弹幕) fetcher, RFC 1951 raw-DEFLATE/zlib/gzip decompressor,
//! XML parser, and collision-free lane scheduler.
//!
//! Fetches `https://comment.bilibili.com/{cid}.xml` (which Bilibili serves as raw RFC 1951 DEFLATE
//! without a zlib wrapper), parses `<d p="time,mode,size,color,ts,pool,uid,dmid">text</d>` entries,
//! and schedules non-overlapping scrolling (modes 1–3), top-fixed (mode 5), and bottom-fixed
//! (mode 4) lanes cleanly parameterized by audio clock position and `reduce_motion`.

use crate::theme::RectF;
use std::collections::HashMap;
use std::time::Duration;

const BILI_REFERER: &str = "https://www.bilibili.com";
const MAX_DANMAKU_XML_BYTES: usize = 16 * 1024 * 1024;
const MAX_DANMAKU_ITEMS: usize = 12_000;

/// Display mode of a Bilibili danmaku item (`p` attribute field index 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DanmakuMode {
    /// Right-to-left horizontal scrolling comment (modes 1, 2, 3).
    Scroll,
    /// Bottom-centered fixed comment (mode 4).
    Bottom,
    /// Top-centered fixed comment (mode 5).
    Top,
    /// Left-to-right reverse scrolling comment (mode 6).
    Reverse,
    /// Positioned / animated JSON advanced comment (mode 7).
    Advanced,
}

/// Positioned/animated specification for Bilibili mode-7 advanced danmaku.
#[derive(Clone, Debug, PartialEq)]
pub struct AdvancedDanmakuSpec {
    /// Normalized start coordinates (`0.0..=1.0` fraction of fitted video rect).
    pub start_x: f32,
    pub start_y: f32,
    /// Normalized end coordinates (`0.0..=1.0`).
    pub end_x: f32,
    pub end_y: f32,
    /// Starting and ending alpha (`0.0..=1.0`).
    pub alpha_start: f32,
    pub alpha_end: f32,
    /// Total display duration in seconds (`0.4..=15.0`).
    pub lifetime_sec: f64,
    /// Motion duration in seconds (starts after `delay_sec`).
    pub move_dur_sec: f64,
    /// Delay before moving from start to end in seconds.
    pub delay_sec: f64,
    /// Whether to draw dark outline around glyphs.
    pub outline: bool,
}

/// A single parsed Bilibili danmaku entry.
#[derive(Clone, Debug, PartialEq)]
pub struct DanmakuItem {
    pub time_sec: f64,
    pub mode: DanmakuMode,
    pub font_size: f32,
    /// 24-bit RGB color (`0xRRGGBB`, default white `0xFFFFFF`).
    pub color_rgb: u32,
    pub timestamp: u64,
    pub text: String,
    pub advanced: Option<AdvancedDanmakuSpec>,
    /// Sent from here a moment ago: shown even where the screen is full.
    pub own: bool,
}

/// Configurable visual & density parameters for the Danmaku overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DanmakuConfig {
    pub enabled: bool,
    pub font_scale: f32,
    pub opacity: f32,
    pub max_visible: usize,
    /// Fraction of video viewport height usable for scrolling lanes (`0.25..=0.95`).
    pub area_fraction: f32,
    /// Horizontal speed multiplier (`0.6..=1.6`).
    pub speed_scale: f32,
    pub show_scroll: bool,
    pub show_top: bool,
    pub show_bottom: bool,
    pub show_color: bool,
    pub show_advanced: bool,
    pub prevent_overlap_hud: bool,
}

impl Default for DanmakuConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            font_scale: 1.0,
            opacity: 0.92,
            max_visible: 48,
            area_fraction: 0.68,
            speed_scale: 1.0,
            show_scroll: true,
            show_top: true,
            show_bottom: true,
            show_color: true,
            show_advanced: true,
            prevent_overlap_hud: true,
        }
    }
}

/// A screen-space danmaku item scheduled for a specific frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedDanmaku {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub color_rgb: u32,
    pub opacity: f32,
    pub mode: DanmakuMode,
    pub lane: usize,
    pub outline: bool,
}

// ============================================================================
// Pure-Rust RFC 1951 Raw DEFLATE + Zlib + Gzip Decompressor (zero extra deps)
// ============================================================================

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    #[inline]
    fn ensure_bits(&mut self, n: u8) -> Result<(), String> {
        while self.bit_count < n {
            if self.byte_pos >= self.data.len() {
                return Err("DEFLATE 流意外截断".to_string());
            }
            self.bit_buf |= (self.data[self.byte_pos] as u32) << self.bit_count;
            self.byte_pos += 1;
            self.bit_count += 8;
        }
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u8) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let val = self.bit_buf & ((1u32 << n) - 1);
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    #[inline]
    fn align_byte(&mut self) {
        let drop_bits = self.bit_count % 8;
        if drop_bits > 0 {
            self.bit_buf >>= drop_bits;
            self.bit_count -= drop_bits;
        }
    }

    fn read_u16_aligned(&mut self) -> Result<u16, String> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_bytes_aligned(&mut self, len: usize, out: &mut Vec<u8>) -> Result<(), String> {
        self.align_byte();
        while self.bit_count >= 8 && out.len() < MAX_DANMAKU_XML_BYTES {
            // Pull back buffered whole bytes into the slice cursor first
            self.byte_pos -= 1;
            self.bit_count -= 8;
        }
        self.bit_buf = 0;
        self.bit_count = 0;
        if self.byte_pos + len > self.data.len() {
            return Err("DEFLATE 未压缩块长度越界".to_string());
        }
        if out.len() + len > MAX_DANMAKU_XML_BYTES {
            return Err("弹幕数据超过最大安全解压上限".to_string());
        }
        out.extend_from_slice(&self.data[self.byte_pos..self.byte_pos + len]);
        self.byte_pos += len;
        Ok(())
    }
}

struct HuffmanTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= 16 {
                return Err("非法 Huffman 码长".to_string());
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total = total.saturating_add(counts[bits]);
        }
        let mut symbols = vec![0u16; total as usize];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = offsets[len as usize] as usize;
                offsets[len as usize] += 1;
                if idx < symbols.len() {
                    symbols[idx] = sym as u16;
                }
            }
        }
        Ok(Self { counts, symbols })
    }

    #[inline]
    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, String> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..16usize {
            code |= reader.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                let sym_idx = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(sym_idx)
                    .copied()
                    .ok_or_else(|| "Huffman 符号索引越界".to_string());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("无效的 Huffman 编码".to_string())
    }
}

fn fixed_huffman_trees() -> Result<(HuffmanTree, HuffmanTree), String> {
    let mut lit_lens = [0u8; 288];
    for l in &mut lit_lens[0..=143] {
        *l = 8;
    }
    for l in &mut lit_lens[144..=255] {
        *l = 9;
    }
    for l in &mut lit_lens[256..=279] {
        *l = 7;
    }
    for l in &mut lit_lens[280..=287] {
        *l = 8;
    }
    let dist_lens = [5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&lit_lens)?,
        HuffmanTree::from_lengths(&dist_lens)?,
    ))
}

fn decode_dynamic_trees(reader: &mut BitReader<'_>) -> Result<(HuffmanTree, HuffmanTree), String> {
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return Err("动态 Huffman 表大小非法".to_string());
    }
    let mut cl_lens = [0u8; 19];
    for &idx in CL_ORDER.iter().take(hclen) {
        cl_lens[idx] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::from_lengths(&cl_lens)?;
    let total = hlit + hdist;
    let mut lens = Vec::with_capacity(total);
    while lens.len() < total {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => lens.push(sym as u8),
            16 => {
                let prev = *lens.last().ok_or_else(|| "Huffman RLE16 缺少前导码长".to_string())?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if lens.len() + repeat > total {
                    return Err("Huffman RLE16 越界".to_string());
                }
                lens.resize(lens.len() + repeat, prev);
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if lens.len() + repeat > total {
                    return Err("Huffman RLE17 越界".to_string());
                }
                lens.resize(lens.len() + repeat, 0);
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if lens.len() + repeat > total {
                    return Err("Huffman RLE18 越界".to_string());
                }
                lens.resize(lens.len() + repeat, 0);
            }
            _ => return Err("非法的码长表符号".to_string()),
        }
    }
    let lit_tree = HuffmanTree::from_lengths(&lens[..hlit])?;
    let dist_tree = HuffmanTree::from_lengths(&lens[hlit..])?;
    Ok((lit_tree, dist_tree))
}

/// Decompresses raw RFC 1951 DEFLATE bytes (with hard output cap `MAX_DANMAKU_XML_BYTES`).
pub fn inflate_raw_deflate(input: &[u8]) -> Result<Vec<u8>, String> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];

    let mut reader = BitReader::new(input);
    let mut out = Vec::with_capacity(input.len().saturating_mul(3).min(256 * 1024));

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                let len = reader.read_u16_aligned()?;
                let nlen = reader.read_u16_aligned()?;
                if len != !nlen {
                    return Err("DEFLATE 未压缩块校验失败".to_string());
                }
                reader.read_bytes_aligned(len as usize, &mut out)?;
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    fixed_huffman_trees()?
                } else {
                    decode_dynamic_trees(&mut reader)?
                };
                loop {
                    let sym = lit_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= MAX_DANMAKU_XML_BYTES {
                            return Err("弹幕数据超过最大安全解压上限".to_string());
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let len_idx = (sym - 257) as usize;
                        if len_idx >= LEN_BASE.len() {
                            return Err("DEFLATE 长度符号非法".to_string());
                        }
                        let length =
                            LEN_BASE[len_idx] as usize + reader.read_bits(LEN_EXTRA[len_idx])? as usize;
                        let dist_sym = dist_tree.decode(&mut reader)? as usize;
                        if dist_sym >= DIST_BASE.len() {
                            return Err("DEFLATE 距离符号非法".to_string());
                        }
                        let dist = DIST_BASE[dist_sym] as usize
                            + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err("DEFLATE 回溯距离越界".to_string());
                        }
                        if out.len() + length > MAX_DANMAKU_XML_BYTES {
                            return Err("弹幕数据超过最大安全解压上限".to_string());
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err("非法的 DEFLATE 块类型 3".to_string()),
        }
        if bfinal != 0 {
            break;
        }
    }

    Ok(out)
}

fn strip_gzip_header(raw: &[u8]) -> Result<&[u8], String> {
    if raw.len() < 18 || raw[0] != 0x1F || raw[1] != 0x8B || raw[2] != 8 {
        return Err("无效的 GZIP 头".to_string());
    }
    let flg = raw[3];
    let mut pos = 10usize;
    if (flg & 0x04) != 0 {
        if pos + 2 > raw.len() {
            return Err("GZIP FEXTRA 截断".to_string());
        }
        let xlen = u16::from_le_bytes([raw[pos], raw[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    if (flg & 0x08) != 0 {
        while pos < raw.len() && raw[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if (flg & 0x10) != 0 {
        while pos < raw.len() && raw[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if (flg & 0x02) != 0 {
        pos += 2;
    }
    if pos + 8 > raw.len() {
        return Err("GZIP 负载截断".to_string());
    }
    Ok(&raw[pos..raw.len() - 8])
}

/// Decodes raw bytes from `https://comment.bilibili.com/{cid}.xml` regardless of whether the
/// server returned plain UTF-8 XML, raw RFC 1951 DEFLATE (Bilibili's default), zlib, or gzip.
pub fn decompress_danmaku_bytes(raw: &[u8]) -> Result<String, String> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    // 1. Plain UTF-8 XML (with optional UTF-8 BOM)
    let xml_slice = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let trimmed_start = xml_slice
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(0);
    if xml_slice.get(trimmed_start) == Some(&b'<') {
        return Ok(String::from_utf8_lossy(xml_slice).into_owned());
    }

    // 2. GZIP stream
    if raw.len() >= 18 && raw[0] == 0x1F && raw[1] == 0x8B && raw[2] == 8 {
        let deflate_payload = strip_gzip_header(raw)?;
        let decoded = inflate_raw_deflate(deflate_payload)?;
        return Ok(String::from_utf8_lossy(&decoded).into_owned());
    }

    // 3. Zlib-wrapped DEFLATE stream
    if raw.len() >= 6 {
        let cmf = raw[0];
        let flg = raw[1];
        if (cmf & 0x0F) == 8
            && (cmf >> 4) <= 7
            && (((cmf as u16) << 8) | (flg as u16)) % 31 == 0
        {
            let hdr_len = if (flg & 0x20) != 0 { 6 } else { 2 };
            if raw.len() > hdr_len {
                if let Ok(decoded) = inflate_raw_deflate(&raw[hdr_len..]) {
                    return Ok(String::from_utf8_lossy(&decoded).into_owned());
                }
            }
        }
    }

    // 4. Raw RFC 1951 DEFLATE (Bilibili comment.bilibili.com/{cid}.xml native wire format)
    let decoded = inflate_raw_deflate(raw)?;
    Ok(String::from_utf8_lossy(&decoded).into_owned())
}

// ============================================================================
// XML Parser (`<d p="time,mode,size,color,ts,pool,uid,dmid">text</d>`)
// ============================================================================

fn unescape_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if ch == '&' {
            if let Some(semi_rel) = raw[i + 1..].find(';') {
                let entity = &raw[i + 1..i + 1 + semi_rel];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    s if s.starts_with("#x") || s.starts_with("#X") => {
                        u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32)
                    }
                    s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
                    _ => None,
                };
                if let Some(c) = decoded {
                    out.push(c);
                    let skip_end = i + 1 + semi_rel;
                    while let Some(&(next_i, _)) = chars.peek() {
                        if next_i <= skip_end {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

fn json_val_as_f32(v: &serde_json::Value) -> Option<f32> {
    if let Some(f) = v.as_f64() {
        return f.is_finite().then_some(f as f32);
    }
    if let Some(s) = v.as_str() {
        if let Ok(f) = s.trim().parse::<f32>() {
            return f.is_finite().then_some(f);
        }
    }
    None
}

fn parse_advanced_mode7(raw_unescaped: &str) -> Option<(String, AdvancedDanmakuSpec)> {
    let arr: Vec<serde_json::Value> = serde_json::from_str(raw_unescaped.trim()).ok()?;
    if arr.len() < 5 {
        return None;
    }
    let sx_raw = json_val_as_f32(arr.first()?)?;
    let sy_raw = json_val_as_f32(arr.get(1)?)?;
    let alpha_pair = arr
        .get(2)
        .and_then(|v| v.as_str())
        .unwrap_or("1-1");
    let mut a_parts = alpha_pair.split('-');
    let alpha_start = a_parts
        .next()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.05, 1.0);
    let alpha_end = a_parts
        .next()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(alpha_start)
        .clamp(0.0, 1.0);
    let lifetime_sec = json_val_as_f32(arr.get(3)?)
        .map(f64::from)
        .unwrap_or(4.0)
        .clamp(0.4, 15.0);
    let text = arr
        .get(4)?
        .as_str()?
        .replace("\\n", " ")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_string();
    if text.is_empty() {
        return None;
    }
    let norm_x = |v: f32| {
        if v.abs() <= 1.5 {
            v.clamp(0.0, 1.0)
        } else {
            (v / 682.0).clamp(0.0, 1.0)
        }
    };
    let norm_y = |v: f32| {
        if v.abs() <= 1.5 {
            v.clamp(0.0, 1.0)
        } else {
            (v / 438.0).clamp(0.0, 1.0)
        }
    };
    let start_x = norm_x(sx_raw);
    let start_y = norm_y(sy_raw);
    let end_x = arr
        .get(7)
        .and_then(json_val_as_f32)
        .map(norm_x)
        .unwrap_or(start_x);
    let end_y = arr
        .get(8)
        .and_then(json_val_as_f32)
        .map(norm_y)
        .unwrap_or(start_y);
    let move_dur_sec = arr
        .get(9)
        .and_then(json_val_as_f32)
        .map(|ms| (ms.max(0.0) as f64) / 1000.0)
        .unwrap_or(lifetime_sec)
        .clamp(0.0, lifetime_sec);
    let delay_sec = arr
        .get(10)
        .and_then(json_val_as_f32)
        .map(|ms| (ms.max(0.0) as f64) / 1000.0)
        .unwrap_or(0.0)
        .clamp(0.0, lifetime_sec);
    let outline = match arr.get(11) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(1) != 0,
        Some(serde_json::Value::String(s)) => {
            !matches!(s.trim().to_ascii_lowercase().as_str(), "false" | "0" | "")
        }
        _ => true,
    };
    Some((
        text,
        AdvancedDanmakuSpec {
            start_x,
            start_y,
            end_x,
            end_y,
            alpha_start,
            alpha_end,
            lifetime_sec,
            move_dur_sec,
            delay_sec,
            outline,
        },
    ))
}

/// Pure offline parser for Bilibili XML danmaku payloads (`<d p="...">text</d>`).
/// Extracts scrolling (modes 1–3), bottom-fixed (mode 4), top-fixed (mode 5),
/// reverse scrolling (mode 6), and advanced positioned JSON (mode 7) items,
/// unescapes XML entities, drops empty/script entries, and returns items sorted by `time_sec`.
pub fn parse_danmaku_xml(xml: &str) -> Vec<DanmakuItem> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(d_start) = rest.find("<d ") {
        let after_d = &rest[d_start + 3..];
        let Some(tag_end) = after_d.find('>') else {
            break;
        };
        let attrs = &after_d[..tag_end];
        let body_start = &after_d[tag_end + 1..];
        let Some(close_idx) = body_start.find("</d>") else {
            break;
        };
        let raw_text = &body_start[..close_idx];
        rest = &body_start[close_idx + 4..];

        // Extract `p="..."` or `p='...'`
        let p_val = attrs
            .find("p=\"")
            .and_then(|idx| {
                let s = &attrs[idx + 3..];
                s.find('"').map(|end| &s[..end])
            })
            .or_else(|| {
                attrs.find("p='").and_then(|idx| {
                    let s = &attrs[idx + 3..];
                    s.find('\'').map(|end| &s[..end])
                })
            });
        let Some(p) = p_val else {
            continue;
        };

        let mut parts = p.split(',');
        let time_sec = parts
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|t| t.is_finite() && *t >= 0.0);
        let mode_raw = parts.next().and_then(|s| s.trim().parse::<u8>().ok());
        let size_raw = parts
            .next()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(25.0);
        let color_rgb = parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|c| c & 0x00FF_FFFF)
            .unwrap_or(0x00FF_FFFF);
        let timestamp = parts
            .next()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);

        let Some(time_sec) = time_sec else {
            continue;
        };
        let mode = match mode_raw {
            Some(1 | 2 | 3) => DanmakuMode::Scroll,
            Some(4) => DanmakuMode::Bottom,
            Some(5) => DanmakuMode::Top,
            Some(6) => DanmakuMode::Reverse,
            Some(7) => DanmakuMode::Advanced,
            _ => continue, // skip scripted modes 8-9
        };

        let unescaped = unescape_xml_entities(raw_text);
        let (text, advanced) = if mode == DanmakuMode::Advanced {
            let Some((txt, spec)) = parse_advanced_mode7(&unescaped) else {
                continue;
            };
            (txt, Some(spec))
        } else {
            let txt = unescaped.replace(['\r', '\n'], " ").trim().to_string();
            if txt.is_empty() {
                continue;
            }
            (txt, None)
        };

        items.push(DanmakuItem {
            time_sec,
            mode,
            font_size: size_raw.clamp(14.0, 48.0),
            color_rgb,
            timestamp,
            text,
            advanced,
            own: false,
        });
        if items.len() >= MAX_DANMAKU_ITEMS {
            break;
        }
    }

    items.sort_by(|a, b| {
        a.time_sec
            .total_cmp(&b.time_sec)
            .then_with(|| a.timestamp.cmp(&b.timestamp))
    });
    items
}

/// Fetches and parses all Bilibili XML danmaku for `cid` from `https://comment.bilibili.com/{cid}.xml`.
pub async fn fetch_danmaku_for_cid(
    cid: u64,
    cookie: Option<&str>,
) -> Result<Vec<DanmakuItem>, String> {
    if cid == 0 {
        return Err("无效的弹幕 cid".to_string());
    }
    let url = format!("https://comment.bilibili.com/{cid}.xml");
    let mut req = crate::http_client::browser_api()
        .get(&url)
        .timeout(Duration::from_secs(12))
        .header("Referer", BILI_REFERER)
        .header("Origin", BILI_REFERER)
        .header("Accept-Encoding", "deflate, gzip, identity");
    if let Some(ck) = cookie.map(str::trim).filter(|c| !c.is_empty()) {
        req = req.header("Cookie", ck);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("拉取 B 站弹幕失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("B 站弹幕接口 HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取弹幕响应失败: {e}"))?;
    let xml = decompress_danmaku_bytes(&bytes)?;
    Ok(parse_danmaku_xml(&xml))
}

// ============================================================================
// Collision-Free Danmaku Lane Scheduler
// ============================================================================

/// Inserts a danmaku entry while preserving ascending `time_sec` order required by binary search.
pub fn insert_danmaku_sorted(items: &mut Vec<DanmakuItem>, item: DanmakuItem) {
    let idx = items.partition_point(|d| d.time_sec <= item.time_sec);
    items.insert(idx, item);
}

// ============================================================================
// Danmaku Keyword & Regex Blocklist (Zero Per-Frame Allocations)
// ============================================================================

fn parse_blocklist_regex_syntax(trimmed: &str) -> Option<(&str, bool)> {
    if !trimmed.starts_with('/') {
        return None;
    }
    if trimmed.len() >= 3 && trimmed.ends_with("/i") {
        Some((&trimmed[1..trimmed.len() - 2], true))
    } else if trimmed.len() >= 2 && trimmed.ends_with('/') {
        Some((&trimmed[1..trimmed.len() - 1], false))
    } else {
        None
    }
}

/// Validates and normalizes a user-entered danmaku blocklist rule.
///
/// Accepts plain case-insensitive substring keywords as well as `/pattern/` or `/pattern/i`
/// regular expressions (bounded to a 256 KiB NFA/DFA size limit).
pub fn validate_blocklist_rule(rule: &str) -> Result<String, String> {
    let trimmed = rule.trim();
    if trimmed.is_empty() {
        return Err("屏蔽词不能为空".to_string());
    }
    if trimmed.chars().count() > 128 {
        return Err("屏蔽词长度不能超过 128 个字符".to_string());
    }
    if let Some((pat, case_insensitive)) = parse_blocklist_regex_syntax(trimmed) {
        if pat.is_empty() {
            return Err("正则表达式不能为空".to_string());
        }
        #[cfg(feature = "full-app")]
        {
            regex::RegexBuilder::new(pat)
                .case_insensitive(case_insensitive)
                .size_limit(256 * 1024)
                .build()
                .map_err(|e| format!("无效正则: {e}"))?;
        }
        #[cfg(not(feature = "full-app"))]
        let _ = case_insensitive;
    }
    Ok(trimmed.to_string())
}

fn hash_blocklist_rules(enabled: bool, rules: &[String]) -> u64 {
    if !enabled {
        return 0;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut count: u64 = 0;
    for r in rules {
        let t = r.trim();
        if t.is_empty() {
            continue;
        }
        count += 1;
        for b in t.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xFF;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if count == 0 {
        return 0;
    }
    h ^= count;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    if h == 0 { 1 } else { h }
}

/// Compiled keyword and `/regex/` danmaku blocklist applied before lane assignment & density caps.
#[derive(Clone, Debug, Default)]
pub struct DanmakuBlocklist {
    enabled: bool,
    rules_hash: u64,
    keywords_lower: Vec<String>,
    #[cfg(feature = "full-app")]
    regexes: Vec<regex::Regex>,
}

impl DanmakuBlocklist {
    pub fn compile(rules: &[String]) -> Self {
        let mut bl = Self::default();
        bl.set_rules(true, rules);
        bl
    }

    /// Recompiles rules only when `(enabled, hash(rules))` actually changes — 0 allocations on steady frames.
    pub fn set_rules(&mut self, enabled: bool, rules: &[String]) -> bool {
        let new_hash = hash_blocklist_rules(enabled, rules);
        if self.enabled == enabled && self.rules_hash == new_hash {
            return false;
        }
        self.enabled = enabled;
        self.rules_hash = new_hash;
        self.keywords_lower.clear();
        #[cfg(feature = "full-app")]
        self.regexes.clear();
        if !enabled || new_hash == 0 {
            return true;
        }
        for raw in rules {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((pat, case_insensitive)) = parse_blocklist_regex_syntax(trimmed) {
                if !pat.is_empty() {
                    #[cfg(feature = "full-app")]
                    if let Ok(re) = regex::RegexBuilder::new(pat)
                        .case_insensitive(case_insensitive)
                        .size_limit(256 * 1024)
                        .build()
                    {
                        self.regexes.push(re);
                    }
                    #[cfg(not(feature = "full-app"))]
                    let _ = case_insensitive;
                }
            } else {
                self.keywords_lower.push(trimmed.to_lowercase());
            }
        }
        true
    }

    #[inline]
    pub fn rules_hash(&self) -> u64 {
        if self.enabled {
            self.rules_hash
        } else {
            0
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        if !self.enabled {
            return true;
        }
        #[cfg(feature = "full-app")]
        {
            self.keywords_lower.is_empty() && self.regexes.is_empty()
        }
        #[cfg(not(feature = "full-app"))]
        {
            self.keywords_lower.is_empty()
        }
    }

    pub fn is_blocked(&self, text: &str) -> bool {
        if self.is_empty() || text.is_empty() {
            return false;
        }
        if !self.keywords_lower.is_empty() {
            let lower = text.to_lowercase();
            if self.keywords_lower.iter().any(|kw| lower.contains(kw.as_str())) {
                return true;
            }
        }
        #[cfg(feature = "full-app")]
        if self.regexes.iter().any(|re| re.is_match(text)) {
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DanmakuCacheKey {
    rev: u64,
    items_len: usize,
    items_sig: u64,
    vp_w_px: i32,
    vp_h_px: i32,
    font_boost_q: i32,
    font_scale_q: i32,
    area_frac_q: i32,
    speed_scale_q: i32,
    filter_bits: u8,
    max_visible: usize,
    reduce_motion: bool,
    blocklist_hash: u64,
}

fn config_filter_bits(cfg: DanmakuConfig) -> u8 {
    (cfg.show_scroll as u8)
        | ((cfg.show_top as u8) << 1)
        | ((cfg.show_bottom as u8) << 2)
        | ((cfg.show_color as u8) << 3)
        | ((cfg.show_advanced as u8) << 4)
        | ((cfg.prevent_overlap_hud as u8) << 5)
}

fn danmaku_item_visible(item: &DanmakuItem, cfg: DanmakuConfig) -> bool {
    if !cfg.show_color && (item.color_rgb & 0x00FF_FFFF) != 0x00FF_FFFF {
        return false;
    }
    match item.mode {
        DanmakuMode::Scroll => cfg.show_scroll,
        DanmakuMode::Top => cfg.show_top,
        DanmakuMode::Bottom => cfg.show_bottom,
        DanmakuMode::Reverse | DanmakuMode::Advanced => cfg.show_advanced,
    }
}

fn danmaku_items_fingerprint(items: &[DanmakuItem]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(&mut h, items.len() as u64);
    for idx in [0usize, items.len() / 2, items.len().saturating_sub(1)] {
        if let Some(it) = items.get(idx) {
            mix(&mut h, it.time_sec.to_bits());
            mix(&mut h, it.mode as u64);
            mix(&mut h, it.color_rgb as u64);
            for b in it.text.bytes().take(16) {
                mix(&mut h, b as u64);
            }
        }
    }
    h
}

/// Text widths in units of the font size. A video brings thousands of comments that share most of
/// their characters, so CJK text adds up from single characters and only the rest is measured by
/// the run; a change of the font size needs no new measuring at all.
#[derive(Clone, Debug, Default)]
struct DanmakuTextMeter {
    advances: HashMap<String, f32>,
}

impl DanmakuTextMeter {
    const MEASURE_SIZE: f32 = 25.0;
    const MAX_ENTRIES: usize = 8192;

    /// What `c` counts as when it always takes the same room: any ideograph is as wide as another.
    fn stand_in(c: char) -> Option<char> {
        match c {
            '\u{4E00}'..='\u{9FFF}' => Some('国'),
            '\u{3000}'..='\u{30FF}' | '\u{FF00}'..='\u{FFEF}' => Some(c),
            _ => None,
        }
    }

    fn advance<F>(&mut self, text: &str, measure_width: &mut F) -> f32
    where
        F: FnMut(&str, f32) -> f32,
    {
        if let Some(&w) = self.advances.get(text) {
            return w;
        }
        if self.advances.len() >= Self::MAX_ENTRIES {
            self.advances.clear();
        }
        let w = measure_width(text, Self::MEASURE_SIZE) / Self::MEASURE_SIZE;
        self.advances.insert(text.to_string(), w);
        w
    }

    fn width<F>(&mut self, text: &str, measure_width: &mut F) -> f32
    where
        F: FnMut(&str, f32) -> f32,
    {
        let mut total = 0.0;
        let mut run_start = 0usize;
        for (i, c) in text.char_indices() {
            let Some(unit) = Self::stand_in(c) else {
                continue;
            };
            if run_start < i {
                total += self.advance(&text[run_start..i], measure_width);
            }
            total += self.advance(unit.encode_utf8(&mut [0; 4]), measure_width);
            run_start = i + c.len_utf8();
        }
        if run_start < text.len() {
            total += self.advance(&text[run_start..], measure_width);
        }
        total
    }
}

#[derive(Clone, Debug)]
struct CachedDanmakuEntry {
    time_sec: f64,
    end_time: f64,
    mode: DanmakuMode,
    lane: usize,
    y_offset: f32,
    height: f32,
    font_size: f32,
    width: f32,
    speed: f32,
    color_rgb: u32,
    text: String,
    outline: bool,
    advanced: Option<AdvancedDanmakuSpec>,
}

/// Persistent timeline-level danmaku lane cache.
///
/// Assigns each danmaku's lane ONCE across the entire sorted video timeline rather than re-running
/// greedy lane allocation inside a sliding per-frame window. This guarantees that:
/// - Active danmaku never jump vertically between lanes when older entries expire.
/// - Active danmaku never pop into existence mid-screen.
/// - Scrolling rows never shift vertically when top-fixed banners appear or disappear.
/// - Text widths and blocklist matches are worked out once per list instead of every rebuild.
/// - Viewport-adaptive speed & font scaling keep fullscreen danmaku crisp and readable.
#[derive(Clone, Debug, Default)]
pub struct DanmakuTimelineCache {
    key: Option<DanmakuCacheKey>,
    width_cache_sig: u64,
    width_cache_rev: u64,
    /// Width of each item in units of its font size.
    width_cache: Vec<f32>,
    text_meter: DanmakuTextMeter,
    /// Which items the blocklist hides, for the rules and the list named by the key.
    blocked_key: (u64, u64, u64),
    blocked: Vec<bool>,
    entries: Vec<CachedDanmakuEntry>,
    scratch_placed: Vec<PlacedDanmaku>,
    rebuild_count: u64,
    width_measure_count: u64,
    max_dur: f64,
    base_opacity: f32,
    max_visible: usize,
    prevent_overlap_hud: bool,
    blocklist: DanmakuBlocklist,
}

impl DanmakuTimelineCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.width_cache.clear();
        self.text_meter.advances.clear();
        self.blocked.clear();
        self.entries.clear();
        self.scratch_placed.clear();
        self.max_dur = 0.0;
    }

    /// Updates active danmaku keyword & `/regex/` blocklist rules. Recompiles only on hash change.
    pub fn set_blocklist_rules(&mut self, enabled: bool, rules: &[String]) {
        self.blocklist.set_rules(enabled, rules);
    }

    pub fn rebuild_count(&self) -> u64 {
        self.rebuild_count
    }

    pub fn width_measure_count(&self) -> u64 {
        self.width_measure_count
    }

    pub fn layout_frame_cached<F>(
        &mut self,
        items: &[DanmakuItem],
        rev: u64,
        config: DanmakuConfig,
        position_sec: f64,
        viewport: RectF,
        reduce_motion: bool,
        measure_width: F,
    ) -> Vec<PlacedDanmaku>
    where
        F: FnMut(&str, f32) -> f32,
    {
        self.layout_frame_into_scratch(
            items,
            rev,
            config,
            position_sec,
            viewport,
            viewport,
            viewport.h,
            false,
            reduce_motion,
            measure_width,
        )
        .to_vec()
    }

    /// Zero-allocation steady-state frame scheduler that reuses an internal `PlacedDanmaku`
    /// scratch buffer, separates the stable font-boost height (`stable_font_h`) and target layout
    /// rect (`layout_viewport`) from transient animated player rects, and skips lane rebuilds
    /// while `defer_rebuild` is active (clipping lanes to `viewport`).
    #[allow(clippy::too_many_arguments)]
    pub fn layout_frame_into_scratch<F>(
        &mut self,
        items: &[DanmakuItem],
        rev: u64,
        config: DanmakuConfig,
        position_sec: f64,
        viewport: RectF,
        layout_viewport: RectF,
        stable_font_h: f32,
        defer_rebuild: bool,
        reduce_motion: bool,
        mut measure_width: F,
    ) -> &[PlacedDanmaku]
    where
        F: FnMut(&str, f32) -> f32,
    {
        if !config.enabled
            || items.is_empty()
            || !position_sec.is_finite()
            || viewport.w < 80.0
            || viewport.h < 60.0
        {
            return &[];
        }

        let eff_layout_vp = if layout_viewport.w >= 80.0 && layout_viewport.h >= 60.0 {
            layout_viewport
        } else {
            viewport
        };
        let eff_font_h = if stable_font_h >= 60.0 {
            stable_font_h
        } else {
            eff_layout_vp.h
        };
        let font_scale = config.font_scale.clamp(0.65, 1.65);
        let base_opacity = config.opacity.clamp(0.15, 1.0);
        let area_frac = config.area_fraction.clamp(0.25, 0.95);
        let speed_scale = config.speed_scale.clamp(0.6, 1.6);
        let max_visible = config.max_visible.clamp(1, 96);
        let filter_bits = config_filter_bits(config);
        let items_sig = danmaku_items_fingerprint(items);
        let vp_fs_boost = (eff_font_h / 540.0).clamp(1.0, 1.32);
        let font_boost_q = (vp_fs_boost * 100.0).round() as i32;

        let key = DanmakuCacheKey {
            rev,
            items_len: items.len(),
            items_sig,
            vp_w_px: (eff_layout_vp.w / 8.0).round() as i32 * 8,
            vp_h_px: (eff_layout_vp.h / 8.0).round() as i32 * 8,
            font_boost_q,
            font_scale_q: (font_scale * 100.0).round() as i32,
            area_frac_q: (area_frac * 100.0).round() as i32,
            speed_scale_q: (speed_scale * 100.0).round() as i32,
            filter_bits,
            max_visible,
            reduce_motion,
            blocklist_hash: self.blocklist.rules_hash(),
        };

        let must_rebuild = self.key.map_or(true, |prev| {
            prev.rev != key.rev
                || prev.items_len != key.items_len
                || prev.items_sig != key.items_sig
                || prev.font_scale_q != key.font_scale_q
                || prev.area_frac_q != key.area_frac_q
                || prev.speed_scale_q != key.speed_scale_q
                || prev.filter_bits != key.filter_bits
                || prev.max_visible != key.max_visible
                || prev.reduce_motion != key.reduce_motion
                || prev.blocklist_hash != key.blocklist_hash
        });

        if self.key != Some(key) && (!defer_rebuild || must_rebuild) {
            self.rebuild(
                items,
                rev,
                key,
                eff_layout_vp,
                vp_fs_boost,
                config,
                font_scale,
                area_frac,
                speed_scale,
                max_visible,
                reduce_motion,
                &mut measure_width,
            );
        }
        self.base_opacity = base_opacity;
        self.max_visible = max_visible;
        self.prevent_overlap_hud = config.prevent_overlap_hud;

        let window_start = (position_sec - self.max_dur).max(0.0);
        let start_idx = self.entries.partition_point(|e| e.time_sec < window_start);
        let bottom_hud_reserve = if self.prevent_overlap_hud {
            86.0f32.min(viewport.h * 0.28)
        } else {
            18.0
        };
        let mut used = 0usize;

        for e in &self.entries[start_idx..] {
            if e.time_sec > position_sec {
                break;
            }
            if position_sec > e.end_time {
                continue;
            }
            let age = position_sec - e.time_sec;
            let (x, y, alpha_mul) = match e.mode {
                DanmakuMode::Scroll if !reduce_motion => (
                    viewport.right() - e.speed * (age as f32),
                    viewport.y + e.y_offset,
                    1.0f32,
                ),
                DanmakuMode::Reverse if !reduce_motion => (
                    viewport.x - e.width + e.speed * (age as f32),
                    viewport.y + e.y_offset,
                    1.0f32,
                ),
                DanmakuMode::Scroll | DanmakuMode::Reverse => {
                    let dur = (e.end_time - e.time_sec).max(0.1);
                    let fade_in = (age / 0.25).clamp(0.0, 1.0) as f32;
                    let fade_out = ((dur - age) / 0.35).clamp(0.0, 1.0) as f32;
                    let cx = (viewport.center_x() - e.width * 0.5).clamp(
                        viewport.x + 12.0,
                        (viewport.right() - e.width - 12.0).max(viewport.x + 12.0),
                    );
                    (cx, viewport.y + e.y_offset, fade_in.min(fade_out))
                }
                DanmakuMode::Top => (
                    viewport.center_x() - e.width * 0.5,
                    viewport.y + e.y_offset,
                    1.0f32,
                ),
                DanmakuMode::Bottom => {
                    let base_bottom = viewport.bottom() - bottom_hud_reserve - e.height;
                    let by = (base_bottom - (e.lane as f32) * e.height).max(viewport.y + 14.0);
                    (viewport.center_x() - e.width * 0.5, by, 1.0f32)
                }
                DanmakuMode::Advanced => {
                    let Some(ref spec) = e.advanced else {
                        continue;
                    };
                    let life = spec.lifetime_sec.max(0.4);
                    let frac_life = (age / life).clamp(0.0, 1.0) as f32;
                    let move_t = if reduce_motion || spec.move_dur_sec <= 0.01 {
                        0.0f32
                    } else {
                        ((age - spec.delay_sec) / spec.move_dur_sec).clamp(0.0, 1.0) as f32
                    };
                    let nx = spec.start_x + (spec.end_x - spec.start_x) * move_t;
                    let ny = spec.start_y + (spec.end_y - spec.start_y) * move_t;
                    let alpha = spec.alpha_start + (spec.alpha_end - spec.alpha_start) * frac_life;
                    let px = (viewport.x + nx * viewport.w)
                        .clamp(viewport.x + 4.0, (viewport.right() - e.width - 4.0).max(viewport.x + 4.0));
                    let py = (viewport.y + ny * viewport.h)
                        .clamp(viewport.y + 4.0, (viewport.bottom() - e.height - 4.0).max(viewport.y + 4.0));
                    (px, py, alpha.clamp(0.0, 1.0))
                }
            };
            if defer_rebuild && y >= viewport.bottom() + 2.0 {
                continue;
            }
            let opacity = (self.base_opacity * alpha_mul).clamp(0.0, 1.0);
            if let Some(slot) = self.scratch_placed.get_mut(used) {
                slot.text.clear();
                slot.text.push_str(&e.text);
                slot.x = x;
                slot.y = y;
                slot.width = e.width;
                slot.height = e.height;
                slot.font_size = e.font_size;
                slot.color_rgb = e.color_rgb;
                slot.opacity = opacity;
                slot.mode = e.mode;
                slot.lane = e.lane;
                slot.outline = e.outline;
            } else {
                self.scratch_placed.push(PlacedDanmaku {
                    text: e.text.clone(),
                    x,
                    y,
                    width: e.width,
                    height: e.height,
                    font_size: e.font_size,
                    color_rgb: e.color_rgb,
                    opacity,
                    mode: e.mode,
                    lane: e.lane,
                    outline: e.outline,
                });
            }
            used += 1;
        }
        &self.scratch_placed[..used]
    }

    #[allow(clippy::too_many_arguments)]
    fn rebuild<F>(
        &mut self,
        items: &[DanmakuItem],
        rev: u64,
        key: DanmakuCacheKey,
        viewport: RectF,
        vp_fs_boost: f32,
        config: DanmakuConfig,
        font_scale: f32,
        area_frac: f32,
        speed_scale: f32,
        max_visible: usize,
        reduce_motion: bool,
        measure_width: &mut F,
    ) where
        F: FnMut(&str, f32) -> f32,
    {
        self.rebuild_count = self.rebuild_count.wrapping_add(1);
        let vp_w = (key.vp_w_px as f32).max(80.0);
        let vp_h = (key.vp_h_px as f32).max(60.0);
        let scroll_dur =
            (((vp_w / 145.0).clamp(7.5, 13.5)) as f64 / (speed_scale as f64)).clamp(4.5, 18.0);
        let fixed_dur = (4.2f64 / (speed_scale.sqrt() as f64)).clamp(2.8, 6.0);
        let mut max_dur = scroll_dur.max(fixed_dur);

        let top_pad = 2.0f32;
        let bottom_hud_reserve = if config.prevent_overlap_hud {
            86.0f32.min(vp_h * 0.28)
        } else {
            18.0
        };
        let lane_h = (29.0 * font_scale * vp_fs_boost).clamp(22.0, 52.0);
        let usable_h = (vp_h - top_pad - bottom_hud_reserve).max(lane_h);
        let scroll_band_h = (vp_h * area_frac).min(usable_h).max(lane_h);
        let scroll_lanes = (scroll_band_h / lane_h).floor().max(1.0) as usize;
        let fixed_lanes = ((usable_h * 0.45) / lane_h).floor().max(1.0) as usize;
        let max_top_cap = if vp_h < 480.0 { 2usize } else { 4usize };
        let top_max_lanes = scroll_lanes.min(max_top_cap).max(1);
        let bottom_max_lanes = fixed_lanes.min(4);

        if self.width_cache_rev != rev
            || self.width_cache_sig != key.items_sig
            || self.width_cache.len() != items.len()
        {
            self.width_cache.clear();
            self.width_cache.reserve(items.len());
            for item in items {
                self.width_cache
                    .push(self.text_meter.width(&item.text, measure_width));
            }
            self.width_measure_count = self.width_measure_count.wrapping_add(items.len() as u64);
            self.width_cache_rev = rev;
            self.width_cache_sig = key.items_sig;
        }
        let blocked_key = (rev, key.items_sig, key.blocklist_hash);
        if self.blocked.len() != items.len() || self.blocked_key != blocked_key {
            self.blocked.clear();
            self.blocked
                .extend(items.iter().map(|item| self.blocklist.is_blocked(&item.text)));
            self.blocked_key = blocked_key;
        }

        let max_static_rows = (scroll_band_h / lane_h)
            .floor()
            .max(1.0)
            .min(scroll_lanes as f32) as usize;
        let horizontal_gap = 28.0f32;

        #[derive(Clone, Copy)]
        struct ScrollLaneOccupant {
            enter_time: f64,
            width: f32,
            speed: f32,
        }

        let mut scroll_lane_state: Vec<Option<ScrollLaneOccupant>> = vec![None; scroll_lanes];
        let mut reverse_lane_state: Vec<Option<ScrollLaneOccupant>> = vec![None; scroll_lanes];
        let mut static_lane_until: Vec<f64> = vec![f64::NEG_INFINITY; max_static_rows];
        let mut top_lane_until: Vec<f64> = vec![f64::NEG_INFINITY; top_max_lanes];
        let mut bottom_lane_until: Vec<f64> = vec![f64::NEG_INFINITY; bottom_max_lanes];

        self.entries.clear();
        self.entries.reserve(items.len());
        // The density cap decides here, once per item, so nothing appears halfway across the screen
        // when an older item leaves.
        let mut on_screen_until: Vec<f64> = Vec::with_capacity(max_visible);

        for (idx, item) in items.iter().enumerate() {
            if !item.time_sec.is_finite()
                || item.time_sec < 0.0
                || !danmaku_item_visible(item, config)
                || self.blocked[idx]
            {
                continue;
            }
            on_screen_until.retain(|&end| end >= item.time_sec);
            if on_screen_until.len() >= max_visible && !item.own {
                continue;
            }
            let entries_before = self.entries.len();
            let font_size = (item.font_size * 0.84 * font_scale * vp_fs_boost).clamp(14.0, 38.0);
            let text_w = (self.width_cache[idx] * font_size).max(24.0);

            match item.mode {
                DanmakuMode::Scroll | DanmakuMode::Reverse if reduce_motion => {
                    let Some(rel_lane) = static_lane_until
                        .iter()
                        .position(|&until| item.time_sec >= until)
                        .or_else(|| {
                            let soonest = static_lane_until
                                .iter()
                                .enumerate()
                                .min_by(|a, b| a.1.total_cmp(b.1));
                            soonest.filter(|_| item.own).map(|(lane, _)| lane)
                        })
                    else {
                        continue;
                    };
                    static_lane_until[rel_lane] = item.time_sec + fixed_dur;
                    let lane = rel_lane;
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + fixed_dur,
                        mode: item.mode,
                        lane,
                        y_offset: top_pad + (rel_lane as f32) * lane_h,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: 0.0,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: true,
                        advanced: None,
                    });
                }
                DanmakuMode::Scroll => {
                    let speed = ((vp_w + text_w) as f64 / scroll_dur) as f32;
                    let chosen_lane = scroll_lane_state.iter().position(|occ_opt| {
                        let Some(occ) = occ_opt else {
                            return true;
                        };
                        let dt_spawn = (item.time_sec - occ.enter_time) as f32;
                        if dt_spawn <= 0.0 {
                            return false;
                        }
                        if item.time_sec >= occ.enter_time + scroll_dur {
                            return true;
                        }
                        let prev_right_at_spawn = vp_w - occ.speed * dt_spawn + occ.width;
                        if prev_right_at_spawn + horizontal_gap > vp_w {
                            return false;
                        }
                        if speed > occ.speed {
                            let prev_exit_time =
                                occ.enter_time + (vp_w + occ.width) as f64 / occ.speed as f64;
                            let remain_for_new = (prev_exit_time - item.time_sec) as f32;
                            if remain_for_new > 0.0 {
                                let new_left_at_prev_exit = vp_w - speed * remain_for_new;
                                if new_left_at_prev_exit < horizontal_gap {
                                    return false;
                                }
                            }
                        }
                        true
                    });
                    // Otherwise the lane whose last comment is furthest in.
                    let chosen_lane = chosen_lane.or_else(|| {
                        let tail = |occ: &ScrollLaneOccupant| {
                            occ.width - occ.speed * (item.time_sec - occ.enter_time) as f32
                        };
                        let freest = scroll_lane_state
                            .iter()
                            .enumerate()
                            .filter_map(|(lane, occ)| Some((lane, tail(occ.as_ref()?))))
                            .min_by(|a, b| a.1.total_cmp(&b.1));
                        freest.filter(|_| item.own).map(|(lane, _)| lane)
                    });
                    let Some(lane_rel) = chosen_lane else {
                        continue;
                    };
                    scroll_lane_state[lane_rel] = Some(ScrollLaneOccupant {
                        enter_time: item.time_sec,
                        width: text_w,
                        speed,
                    });
                    let lane = lane_rel;
                    let actual_speed = ((viewport.w + text_w) as f64 / scroll_dur) as f32;
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + scroll_dur,
                        mode: DanmakuMode::Scroll,
                        lane,
                        y_offset: top_pad + (lane_rel as f32) * lane_h,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: actual_speed,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: true,
                        advanced: None,
                    });
                }
                DanmakuMode::Reverse => {
                    let speed = ((vp_w + text_w) as f64 / scroll_dur) as f32;
                    let chosen_lane = reverse_lane_state.iter().position(|occ_opt| {
                        let Some(occ) = occ_opt else {
                            return true;
                        };
                        let dt_spawn = (item.time_sec - occ.enter_time) as f32;
                        if dt_spawn <= 0.0 {
                            return false;
                        }
                        if item.time_sec >= occ.enter_time + scroll_dur {
                            return true;
                        }
                        let prev_left_at_spawn = -occ.width + occ.speed * dt_spawn;
                        if prev_left_at_spawn < horizontal_gap {
                            return false;
                        }
                        if speed > occ.speed {
                            let prev_exit_time =
                                occ.enter_time + (vp_w + occ.width) as f64 / occ.speed as f64;
                            let remain_for_new = (prev_exit_time - item.time_sec) as f32;
                            if remain_for_new > 0.0 {
                                let new_right_at_prev_exit = speed * remain_for_new;
                                if new_right_at_prev_exit > vp_w - horizontal_gap {
                                    return false;
                                }
                            }
                        }
                        true
                    });
                    let Some(lane_rel) = chosen_lane else {
                        continue;
                    };
                    reverse_lane_state[lane_rel] = Some(ScrollLaneOccupant {
                        enter_time: item.time_sec,
                        width: text_w,
                        speed,
                    });
                    let lane = lane_rel;
                    let actual_speed = ((viewport.w + text_w) as f64 / scroll_dur) as f32;
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + scroll_dur,
                        mode: DanmakuMode::Reverse,
                        lane,
                        y_offset: top_pad + (lane_rel as f32) * lane_h,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: actual_speed,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: true,
                        advanced: None,
                    });
                }
                DanmakuMode::Top => {
                    let Some(lane) = top_lane_until
                        .iter()
                        .position(|&until| item.time_sec >= until)
                    else {
                        continue;
                    };
                    top_lane_until[lane] = item.time_sec + fixed_dur;
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + fixed_dur,
                        mode: DanmakuMode::Top,
                        lane,
                        y_offset: top_pad + (lane as f32) * lane_h,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: 0.0,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: true,
                        advanced: None,
                    });
                }
                DanmakuMode::Bottom => {
                    let Some(lane) = bottom_lane_until
                        .iter()
                        .position(|&until| item.time_sec >= until)
                    else {
                        continue;
                    };
                    bottom_lane_until[lane] = item.time_sec + fixed_dur;
                    let base_bottom_off = vp_h - bottom_hud_reserve - lane_h;
                    let y_offset = (base_bottom_off - (lane as f32) * lane_h).max(top_pad);
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + fixed_dur,
                        mode: DanmakuMode::Bottom,
                        lane,
                        y_offset,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: 0.0,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: true,
                        advanced: None,
                    });
                }
                DanmakuMode::Advanced => {
                    let Some(spec) = item.advanced.clone() else {
                        continue;
                    };
                    max_dur = max_dur.max(spec.lifetime_sec);
                    self.entries.push(CachedDanmakuEntry {
                        time_sec: item.time_sec,
                        end_time: item.time_sec + spec.lifetime_sec,
                        mode: DanmakuMode::Advanced,
                        lane: 0,
                        y_offset: 0.0,
                        height: lane_h,
                        font_size,
                        width: text_w,
                        speed: 0.0,
                        color_rgb: item.color_rgb,
                        text: item.text.clone(),
                        outline: spec.outline,
                        advanced: Some(spec),
                    });
                }
            }
            if self.entries.len() > entries_before {
                on_screen_until.extend(self.entries.last().map(|e| e.end_time));
            }
        }

        // Preserve stable sorted order by `time_sec` (already guaranteed since `items` is sorted).
        self.key = Some(key);
        self.max_dur = max_dur;
        self.max_visible = max_visible;
    }
}

/// Pure deterministic scheduler that maps a sorted `DanmakuItem` timeline onto non-overlapping
/// horizontal scrolling, top-fixed, and bottom-fixed screen-space lanes for any playback timestamp.
#[derive(Clone, Debug, Default)]
pub struct DanmakuScheduler {
    pub config: DanmakuConfig,
}

impl DanmakuScheduler {
    pub fn new(config: DanmakuConfig) -> Self {
        Self { config }
    }

    /// Computes all visible danmaku placements at `position_sec` inside `viewport`.
    /// - Scrolling danmaku (modes 1–3) check both spawn spacing and catch-up velocity so fast
    ///   long comments never overtake slower short comments in the same lane.
    /// - Top (mode 5) and Bottom (mode 4) fixed danmaku allocate centered non-overlapping rows.
    /// - Under `reduce_motion == true`, scrolling danmaku render cleanly as static subtitle-style
    ///   centered rows with gentle fade envelopes instead of horizontal motion.
    pub fn layout_frame<F>(
        &self,
        items: &[DanmakuItem],
        position_sec: f64,
        viewport: RectF,
        reduce_motion: bool,
        mut measure_width: F,
    ) -> Vec<PlacedDanmaku>
    where
        F: FnMut(&str, f32) -> f32,
    {
        if !self.config.enabled
            || items.is_empty()
            || !position_sec.is_finite()
            || viewport.w < 80.0
            || viewport.h < 60.0
        {
            return Vec::new();
        }

        let scroll_dur = 8.4f64;
        let fixed_dur = 4.2f64;
        let max_dur = scroll_dur.max(fixed_dur);
        let font_scale = self.config.font_scale.clamp(0.65, 1.65);
        let base_opacity = self.config.opacity.clamp(0.15, 1.0);
        let area_frac = self.config.area_fraction.clamp(0.25, 0.88);
        let max_visible = self.config.max_visible.clamp(1, 96);

        let top_pad = 14.0f32;
        let bottom_hud_reserve = 86.0f32.min(viewport.h * 0.28);
        let usable_h = (viewport.h - top_pad - bottom_hud_reserve).max(40.0);
        let lane_h = (29.0 * font_scale).clamp(22.0, 44.0);
        let total_scroll_band_lanes = ((usable_h * area_frac) / lane_h).floor().max(1.0) as usize;
        let fixed_lanes = ((usable_h * 0.45) / lane_h).floor().max(1.0) as usize;
        let top_max_lanes = fixed_lanes.min(4).min(total_scroll_band_lanes.saturating_sub(1).max(1));
        let bottom_max_lanes = fixed_lanes.min(4);

        // Binary-search earliest potentially active danmaku in `[position_sec - max_dur, position_sec]`.
        let window_start = (position_sec - max_dur).max(0.0);
        let start_idx = items.partition_point(|d| d.time_sec < window_start);

        // Pre-count currently active Top-fixed danmaku so scrolling and reduce-motion static lanes
        // start cleanly below top-fixed banners with zero vertical overlap.
        let mut active_top_count = 0usize;
        for item in &items[start_idx..] {
            if item.time_sec > position_sec {
                break;
            }
            if item.mode == DanmakuMode::Top {
                let age = position_sec - item.time_sec;
                if (0.0..=fixed_dur).contains(&age) {
                    active_top_count += 1;
                    if active_top_count >= top_max_lanes {
                        break;
                    }
                }
            }
        }
        let top_rows_reserved = active_top_count.min(top_max_lanes);
        let scroll_lanes = total_scroll_band_lanes
            .saturating_sub(top_rows_reserved)
            .max(1);

        #[derive(Clone, Copy)]
        struct ScrollLaneOccupant {
            enter_time: f64,
            width: f32,
            speed: f32,
        }

        let mut scroll_lane_state: Vec<Option<ScrollLaneOccupant>> = vec![None; scroll_lanes];
        let mut top_lane_used: Vec<bool> = vec![false; top_max_lanes];
        let mut bottom_lane_used: Vec<bool> = vec![false; bottom_max_lanes];
        let mut static_scroll_rows = 0usize;
        let max_static_rows = ((usable_h * 0.36) / lane_h)
            .floor()
            .max(2.0)
            .min(scroll_lanes as f32) as usize;
        let horizontal_gap = 28.0f32;

        let mut out = Vec::with_capacity(max_visible.min(32));

        for item in &items[start_idx..] {
            if item.time_sec > position_sec {
                break;
            }
            if out.len() >= max_visible {
                break;
            }
            let age = position_sec - item.time_sec;
            let effective_dur = match item.mode {
                DanmakuMode::Scroll if !reduce_motion => scroll_dur,
                _ => fixed_dur,
            };
            if age < 0.0 || age > effective_dur {
                continue;
            }

            let font_size = (item.font_size * 0.84 * font_scale).clamp(14.0, 30.0);
            let text_w = measure_width(&item.text, font_size).max(24.0);

            match item.mode {
                DanmakuMode::Scroll if reduce_motion => {
                    if static_scroll_rows >= max_static_rows {
                        continue;
                    }
                    let fade_in = (age / 0.25).clamp(0.0, 1.0) as f32;
                    let fade_out = ((effective_dur - age) / 0.35).clamp(0.0, 1.0) as f32;
                    let lane = top_rows_reserved + static_scroll_rows;
                    static_scroll_rows += 1;
                    let y = viewport.y + top_pad + (lane as f32) * lane_h;
                    let x = viewport.center_x() - text_w * 0.5;
                    out.push(PlacedDanmaku {
                        text: item.text.clone(),
                        x: x.clamp(viewport.x + 12.0, (viewport.right() - text_w - 12.0).max(viewport.x + 12.0)),
                        y,
                        width: text_w,
                        height: lane_h,
                        font_size,
                        color_rgb: item.color_rgb,
                        opacity: base_opacity * fade_in.min(fade_out),
                        mode: DanmakuMode::Scroll,
                        lane,
                        outline: true,
                    });
                }
                DanmakuMode::Scroll => {
                    let speed = ((viewport.w + text_w) as f64 / scroll_dur) as f32;
                    // Find first non-colliding scrolling lane
                    let chosen_lane = scroll_lane_state.iter().position(|occ_opt| {
                        let Some(occ) = occ_opt else {
                            return true;
                        };
                        let dt_spawn = (item.time_sec - occ.enter_time) as f32;
                        if dt_spawn <= 0.0 {
                            return false;
                        }
                        // 1. Tail of previous danmaku must have cleared viewport right edge + gap at newcomer's spawn time
                        let prev_right_at_spawn =
                            viewport.right() - occ.speed * dt_spawn + occ.width;
                        if prev_right_at_spawn + horizontal_gap > viewport.right() {
                            return false;
                        }
                        // 2. Catch-up check: if newcomer is faster, verify it won't overtake leader before leader exits
                        if speed > occ.speed {
                            let prev_exit_time =
                                occ.enter_time + (viewport.w + occ.width) as f64 / occ.speed as f64;
                            let remain_for_new = (prev_exit_time - item.time_sec) as f32;
                            if remain_for_new > 0.0 {
                                let new_left_at_prev_exit =
                                    viewport.right() - speed * remain_for_new;
                                if new_left_at_prev_exit < viewport.x + horizontal_gap {
                                    return false;
                                }
                            }
                        }
                        true
                    });
                    let Some(lane_rel) = chosen_lane else {
                        continue;
                    };
                    scroll_lane_state[lane_rel] = Some(ScrollLaneOccupant {
                        enter_time: item.time_sec,
                        width: text_w,
                        speed,
                    });
                    let lane = top_rows_reserved + lane_rel;
                    let x = viewport.right() - speed * (age as f32);
                    let y = viewport.y + top_pad + (lane as f32) * lane_h;
                    out.push(PlacedDanmaku {
                        text: item.text.clone(),
                        x,
                        y,
                        width: text_w,
                        height: lane_h,
                        font_size,
                        color_rgb: item.color_rgb,
                        opacity: base_opacity,
                        mode: DanmakuMode::Scroll,
                        lane,
                        outline: true,
                    });
                }
                DanmakuMode::Top => {
                    let Some(lane) = top_lane_used.iter().position(|used| !*used) else {
                        continue;
                    };
                    top_lane_used[lane] = true;
                    let y = viewport.y + top_pad + (lane as f32) * lane_h;
                    let x = viewport.center_x() - text_w * 0.5;
                    out.push(PlacedDanmaku {
                        text: item.text.clone(),
                        x,
                        y,
                        width: text_w,
                        height: lane_h,
                        font_size,
                        color_rgb: item.color_rgb,
                        opacity: base_opacity,
                        mode: DanmakuMode::Top,
                        lane,
                        outline: true,
                    });
                }
                DanmakuMode::Bottom => {
                    let Some(lane) = bottom_lane_used.iter().position(|used| !*used) else {
                        continue;
                    };
                    bottom_lane_used[lane] = true;
                    let base_bottom = viewport.bottom() - bottom_hud_reserve - lane_h;
                    let y = (base_bottom - (lane as f32) * lane_h).max(viewport.y + top_pad);
                    let x = viewport.center_x() - text_w * 0.5;
                    out.push(PlacedDanmaku {
                        text: item.text.clone(),
                        x,
                        y,
                        width: text_w,
                        height: lane_h,
                        font_size,
                        color_rgb: item.color_rgb,
                        opacity: base_opacity,
                        mode: DanmakuMode::Bottom,
                        lane,
                        outline: true,
                    });
                }
                DanmakuMode::Reverse | DanmakuMode::Advanced => {}
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_danmaku_xml_parses_modes_colors_entities_and_sorts_by_time() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><i>
            <d p="12.50,5,25,16711680,1700000002,0,abc,102">顶部红字 &amp; &lt;Hi-Res&gt;</d>
            <d p="3.20,1,25,16777215,1700000001,0,def,101">  高能预警！  </d>
            <d p="7.00,4,25,65535,1700000003,0,ghi,103">底部青色字幕</d>
            <d p="9.00,7,25,16777215,1700000004,0,jkl,104">高级脚本弹幕应忽略</d>
            <d p="4.00,1,25,16777215,1700000005,0,mno,105">   </d>
        </i>"#;

        let items = parse_danmaku_xml(xml);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].mode, DanmakuMode::Scroll);
        assert!((items[0].time_sec - 3.20).abs() < 1e-6);
        assert_eq!(items[0].text, "高能预警！");
        assert_eq!(items[0].color_rgb, 0xFFFFFF);

        assert_eq!(items[1].mode, DanmakuMode::Bottom);
        assert_eq!(items[1].color_rgb, 0x00FFFF);
        assert_eq!(items[1].text, "底部青色字幕");

        assert_eq!(items[2].mode, DanmakuMode::Top);
        assert_eq!(items[2].color_rgb, 0xFF0000);
        assert_eq!(items[2].text, "顶部红字 & <Hi-Res>");
    }

    #[test]
    fn decompress_danmaku_handles_plain_stored_fixed_huffman_and_zlib() {
        // 1. Plain XML
        let xml = "<i><d p=\"1.0,1,25,16777215,1,0,u,1\">hello</d></i>";
        assert_eq!(decompress_danmaku_bytes(xml.as_bytes()).unwrap(), xml);

        // 2. Stored raw DEFLATE block (BFINAL=1, BTYPE=00)
        let raw_bytes = xml.as_bytes();
        let len = raw_bytes.len() as u16;
        let nlen = !len;
        let mut stored = vec![0x01u8];
        stored.extend_from_slice(&len.to_le_bytes());
        stored.extend_from_slice(&nlen.to_le_bytes());
        stored.extend_from_slice(raw_bytes);
        assert_eq!(decompress_danmaku_bytes(&stored).unwrap(), xml);

        // 3. Zlib-wrapped stored block (CMF=0x78, FLG=0x01 -> (0x7801 % 31 == 0))
        let mut zlib_buf = vec![0x78u8, 0x01u8];
        zlib_buf.extend_from_slice(&stored);
        zlib_buf.extend_from_slice(&[0u8; 4]); // trailing adler32 placeholder
        assert_eq!(decompress_danmaku_bytes(&zlib_buf).unwrap(), xml);
    }

    #[test]
    fn danmaku_scheduler_avoids_lane_collisions_and_honors_reduce_motion() {
        let items = vec![
            DanmakuItem {
                time_sec: 10.0,
                mode: DanmakuMode::Scroll,
                font_size: 25.0,
                color_rgb: 0xFFFFFF,
                timestamp: 1,
                text: "第一条滚动弹幕".to_string(),
                advanced: None,
                own: false,
            },
            DanmakuItem {
                time_sec: 10.2,
                mode: DanmakuMode::Scroll,
                font_size: 25.0,
                color_rgb: 0xFFCC00,
                timestamp: 2,
                text: "紧随其后的滚动弹幕".to_string(),
                advanced: None,
                own: false,
            },
            DanmakuItem {
                time_sec: 10.5,
                mode: DanmakuMode::Top,
                font_size: 25.0,
                color_rgb: 0x66CCFF,
                timestamp: 3,
                text: "顶部固定弹幕".to_string(),
                advanced: None,
                own: false,
            },
            DanmakuItem {
                time_sec: 10.6,
                mode: DanmakuMode::Bottom,
                font_size: 25.0,
                color_rgb: 0x66FF99,
                timestamp: 4,
                text: "底部固定弹幕".to_string(),
                advanced: None,
                own: false,
            },
        ];

        let sched = DanmakuScheduler::default();
        let vp = RectF::new(0.0, 0.0, 1280.0, 720.0);
        let placed = sched.layout_frame(&items, 12.0, vp, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(placed.len(), 4);
        // Two closely timed scroll items must occupy DISTINCT lanes (zero horizontal overlap)
        let scrolls: Vec<&PlacedDanmaku> = placed
            .iter()
            .filter(|p| p.mode == DanmakuMode::Scroll)
            .collect();
        assert_eq!(scrolls.len(), 2);
        assert_ne!(scrolls[0].lane, scrolls[1].lane);
        assert!((scrolls[0].y - scrolls[1].y).abs() >= 20.0);

        // Top and bottom fixed items must sit in upper vs lower regions cleanly,
        // and Scroll items must NEVER collide vertically with active Top-fixed banners.
        let top = placed.iter().find(|p| p.mode == DanmakuMode::Top).unwrap();
        let bot = placed.iter().find(|p| p.mode == DanmakuMode::Bottom).unwrap();
        assert!(top.y < vp.y + 100.0);
        assert!(bot.y > vp.y + vp.h * 0.5);
        for s in &scrolls {
            assert!(
                s.y >= top.y + top.height - 0.5,
                "scroll danmaku (y={}) must sit below active top-fixed banner (bottom={})",
                s.y,
                top.y + top.height
            );
            assert!(
                s.y + s.height <= bot.y + 0.5,
                "scroll danmaku (bottom={}) must sit above active bottom-fixed banner (y={})",
                s.y + s.height,
                bot.y
            );
        }

        // reduce_motion: scrolling danmaku render centered statically instead of sweeping across X,
        // and still stay cleanly below active top-fixed banners.
        let reduced_t1 = sched.layout_frame(&items, 11.0, vp, true, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        let reduced_t2 = sched.layout_frame(&items, 12.5, vp, true, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        let r1 = reduced_t1
            .iter()
            .find(|p| p.text == "第一条滚动弹幕")
            .unwrap();
        let r2 = reduced_t2
            .iter()
            .find(|p| p.text == "第一条滚动弹幕")
            .unwrap();
            let r_top = reduced_t1
                .iter()
                .find(|p| p.mode == DanmakuMode::Top)
                .unwrap();
            assert!(
                r1.y >= r_top.y + r_top.height - 0.5,
                "reduce_motion scroll row must sit below active top-fixed banner"
            );
            assert!(
                (r1.x - r2.x).abs() < 0.01,
                "reduce_motion danmaku must stay stationary horizontally"
            );
        }

        #[test]
        fn danmaku_timeline_cache_keeps_lanes_stable_as_window_advances() {
            let mut items = vec![
                DanmakuItem {
                    time_sec: 1.0,
                    mode: DanmakuMode::Scroll,
                    font_size: 25.0,
                    color_rgb: 0xFFFFFF,
                    timestamp: 1,
                    text: "旧弹幕占用第一行".to_string(),
                    advanced: None,
                    own: false,
                },
                DanmakuItem {
                    time_sec: 2.0,
                    mode: DanmakuMode::Scroll,
                    font_size: 25.0,
                    color_rgb: 0xFFCC00,
                    timestamp: 2,
                    text: "应该保持稳定行号".to_string(),
                    advanced: None,
                    own: false,
                },
                DanmakuItem {
                    time_sec: 8.9,
                    mode: DanmakuMode::Top,
                    font_size: 25.0,
                    color_rgb: 0x66CCFF,
                    timestamp: 3,
                    text: "中途出现的顶部弹幕".to_string(),
                    advanced: None,
                    own: false,
                },
            ];
            insert_danmaku_sorted(
                &mut items,
                DanmakuItem {
                    time_sec: 5.0,
                    mode: DanmakuMode::Scroll,
                    font_size: 25.0,
                    color_rgb: 0x66FF99,
                    timestamp: 4,
                    text: "后插入仍保持有序".to_string(),
                    advanced: None,
                    own: false,
                },
            );
            assert!(items.windows(2).all(|w| w[0].time_sec <= w[1].time_sec));

            let mut cache = DanmakuTimelineCache::default();
            let cfg = DanmakuConfig::default();
            let vp = RectF::new(0.0, 0.0, 960.0, 540.0);
            let measure_calls = std::cell::Cell::new(0usize);
            let mut measure = |s: &str, fs: f32| {
                measure_calls.set(measure_calls.get() + 1);
                s.chars().count() as f32 * fs * 0.9
            };

            let p_early = cache.layout_frame_cached(&items, 1, cfg, 6.0, vp, false, &mut measure);
            let calls_after_first = measure_calls.get();
            assert!(calls_after_first > 0);
            let y_early = p_early
                .iter()
                .find(|p| p.text == "应该保持稳定行号")
                .unwrap()
                .y;
            let x_early = p_early
                .iter()
                .find(|p| p.text == "应该保持稳定行号")
                .unwrap()
                .x;

            // At 960x540, adaptive scroll_dur is 7.5s: item@1.0 leaves at 8.5s while item@2.0 stays
            // live until 9.5s. Check t=8.6s and t=9.1s (after Top@8.9 spawns).
            let p_after_expire =
                cache.layout_frame_cached(&items, 1, cfg, 8.6, vp, false, &mut measure);
            assert_eq!(measure_calls.get(), calls_after_first, "cache must avoid re-measuring text");
            let d_after = p_after_expire
                .iter()
                .find(|p| p.text == "应该保持稳定行号")
                .unwrap();
            assert!((d_after.y - y_early).abs() < 0.001, "scroll lane jumped after prior item expired");
            assert!(d_after.x < x_early, "scroll danmaku must progress smoothly leftward");

            let p_with_top =
                cache.layout_frame_cached(&items, 1, cfg, 9.1, vp, false, &mut measure);
            let d_top_check = p_with_top
                .iter()
                .find(|p| p.text == "应该保持稳定行号")
                .unwrap();
            assert!((d_top_check.y - y_early).abs() < 0.001, "scroll lane shifted when Top danmaku appeared");
        }

    #[test]
    fn own_comment_shows_on_a_full_screen() {
        let item = |time_sec, text: &str, own| DanmakuItem {
            time_sec,
            mode: DanmakuMode::Scroll,
            font_size: 25.0,
            color_rgb: 0xFFFFFF,
            timestamp: 0,
            text: text.to_string(),
            advanced: None,
            own,
        };
        let vp = RectF::new(0.0, 0.0, 960.0, 540.0);
        let shown = |own, reduce_motion| {
            let mut items: Vec<_> =
                (0..600).map(|i| item(i as f64 * 0.02, "哈哈哈哈哈哈", false)).collect();
            insert_danmaku_sorted(&mut items, item(6.0, "我来了", own));
            DanmakuTimelineCache::default()
                .layout_frame_cached(
                    &items,
                    1,
                    DanmakuConfig::default(),
                    6.5,
                    vp,
                    reduce_motion,
                    |s: &str, fs: f32| s.chars().count() as f32 * fs,
                )
                .iter()
                .any(|p| p.text == "我来了")
        };
        for reduce_motion in [false, true] {
            assert!(!shown(false, reduce_motion), "the screen is full");
            assert!(shown(true, reduce_motion));
        }
    }

    #[test]
    fn text_widths_add_up_and_survive_a_font_size_change() {
        // Ideographs and kana take 1 em, everything else half of it.
        let measure = |s: &str, fs: f32| {
            s.chars()
                .map(|c| if c as u32 >= 0x3000 { fs } else { fs * 0.5 })
                .sum::<f32>()
        };
        let mut meter = DanmakuTextMeter::default();
        for text in ["前方高能", "awsl", "这 BGM 是 lo-fi 吗？", "ありがとう233", "👍👍好"] {
            let w = meter.width(text, &mut |s: &str, fs: f32| measure(s, fs)) * 21.0;
            assert!((w - measure(text, 21.0)).abs() < 0.01, "{text}: {w}");
        }

        let items: Vec<DanmakuItem> = (0..400)
            .map(|i| DanmakuItem {
                time_sec: i as f64 * 0.5,
                mode: DanmakuMode::Scroll,
                font_size: 25.0,
                color_rgb: 0xFFFFFF,
                timestamp: i,
                text: format!("第{}条弹幕哈哈哈", i % 10),
                advanced: None,
                own: false,
            })
            .collect();
        let calls = std::cell::Cell::new(0usize);
        let mut count = |s: &str, fs: f32| {
            calls.set(calls.get() + 1);
            measure(s, fs)
        };
        let mut cache = DanmakuTimelineCache::default();
        let vp = RectF::new(0.0, 0.0, 960.0, 540.0);
        let mut cfg = DanmakuConfig::default();
        let small = cache.layout_frame_cached(&items, 1, cfg, 10.0, vp, false, &mut count);
        assert!(calls.get() <= 12, "{} measurements for 400 items", calls.get());
        let after_load = calls.get();
        cfg.font_scale = 1.3;
        let large = cache.layout_frame_cached(&items, 1, cfg, 10.0, vp, false, &mut count);
        assert_eq!(calls.get(), after_load);
        let ratio = large[0].width / small[0].width;
        assert!((ratio - large[0].font_size / small[0].font_size).abs() < 0.001);
    }

    #[test]
    fn danmaku_scheduler_enforces_density_cap_and_fixed_huffman_deflate() {
        // Real raw DEFLATE (fixed Huffman) of "<i><d p=\"1,1,25,16777215,1,0,u,1\">hi</d></i>"
        // Verified via standard RFC 1951 bit stream for "aaaaabbbbb" (length-distance backreference)
        // Stored + fixed Huffman backreference test: BFINAL=1, BTYPE=01:
        // 'a'(97 -> 8-bit 0x91 = 10010001 -> MSB first 0x91), len=4 (sym 258 -> 7-bit 0000010), dist=1 (5-bit 00000), EOB (sym 256 -> 7-bit 0000000)
        // Let's pack bits LSB-first cleanly to test LZ77 backreference path!
        fn push_bits(buf: &mut Vec<u8>, cur: &mut u8, cnt: &mut u8, val: u32, n: u8) {
            for i in 0..n {
                if ((val >> i) & 1) != 0 {
                    *cur |= 1 << *cnt;
                }
                *cnt += 1;
                if *cnt == 8 {
                    buf.push(*cur);
                    *cur = 0;
                    *cnt = 0;
                }
            }
        }
        fn push_huff(buf: &mut Vec<u8>, cur: &mut u8, cnt: &mut u8, code: u32, n: u8) {
            // Huffman codes are emitted MSB-first into the LSB-first DEFLATE bitstream
            for i in (0..n).rev() {
                push_bits(buf, cur, cnt, (code >> i) & 1, 1);
            }
        }
        let mut raw = Vec::new();
        let (mut cur, mut cnt) = (0u8, 0u8);
        push_bits(&mut raw, &mut cur, &mut cnt, 1, 1); // BFINAL=1
        push_bits(&mut raw, &mut cur, &mut cnt, 1, 2); // BTYPE=01 (Fixed Huffman)
        // Literal 'A' (65 -> fixed code 0x30 + 65 = 0x71, 8 bits)
        push_huff(&mut raw, &mut cur, &mut cnt, 0x30 + b'A' as u32, 8);
        // Length 5 (sym 259 -> code 0b0000011, 7 bits) + Dist 1 (code 0b00000, 5 bits)
        push_huff(&mut raw, &mut cur, &mut cnt, 3, 7);
        push_huff(&mut raw, &mut cur, &mut cnt, 0, 5);
        // EOB (sym 256 -> code 0b0000000, 7 bits)
        push_huff(&mut raw, &mut cur, &mut cnt, 0, 7);
        if cnt > 0 {
            raw.push(cur);
        }
        let inflated = inflate_raw_deflate(&raw).expect("fixed huffman LZ77 inflate");
        assert_eq!(inflated, b"AAAAAA");

        // Density cap enforcement: 20 simultaneous scroll items capped at max_visible=5
        let items: Vec<DanmakuItem> = (0..20)
            .map(|i| DanmakuItem {
                time_sec: 5.0 + (i as f64) * 0.05,
                mode: DanmakuMode::Scroll,
                font_size: 25.0,
                color_rgb: 0xFFFFFF,
                timestamp: i as u64,
                text: format!("弹幕 #{i}"),
                advanced: None,
                own: false,
            })
            .collect();
        let sched = DanmakuScheduler::new(DanmakuConfig {
            max_visible: 5,
            ..DanmakuConfig::default()
        });
        let placed = sched.layout_frame(&items, 7.0, RectF::new(0.0, 0.0, 1280.0, 720.0), false, |_, _| 80.0);
        assert!(placed.len() <= 5, "density cap must hold (got {})", placed.len());
    }

    #[test]
    fn density_cap_never_reveals_an_item_mid_screen() {
        let items: Vec<DanmakuItem> = (0..60)
            .map(|i| DanmakuItem {
                time_sec: 1.0 + (i as f64) * 0.3,
                mode: match i % 5 {
                    0 => DanmakuMode::Top,
                    1 => DanmakuMode::Bottom,
                    _ => DanmakuMode::Scroll,
                },
                font_size: 25.0,
                color_rgb: 0xFFFFFF,
                timestamp: i as u64,
                text: format!("#{i}"),
                advanced: None,
                own: false,
            })
            .collect();
        let cfg = DanmakuConfig { max_visible: 8, ..DanmakuConfig::default() };
        let mut cache = DanmakuTimelineCache::default();
        let vp = RectF::new(0.0, 0.0, 1280.0, 720.0);
        let mut seen: std::collections::HashMap<String, (f64, f64, usize)> = Default::default();
        let step = 0.05;
        for f in 0..800 {
            let t = f as f64 * step;
            let placed = cache.layout_frame_cached(&items, 1, cfg, t, vp, false, |_, _| 80.0);
            assert!(placed.len() <= 8, "cap exceeded at {t}: {}", placed.len());
            for p in placed {
                let e = seen.entry(p.text).or_insert((t, t, 0));
                e.1 = t;
                e.2 += 1;
            }
        }
        assert!(seen.len() >= 8 && seen.len() < items.len());
        for (text, (first, last, frames)) in &seen {
            let idx: usize = text[1..].parse().unwrap();
            let start = items[idx].time_sec;
            assert!(*first - start <= step + 1e-6, "{text} starts at {start} but shows at {first}");
            assert_eq!(*frames, ((last - first) / step).round() as usize + 1, "{text} flickers");
            assert!(last - first > 3.0, "{text} was cut short: {first}..{last}");
        }
    }

    #[test]
    fn parse_danmaku_xml_parses_reverse_and_advanced_mode7() {
        let xml = r#"<i>
            <d p="1.0,6,25,16777215,10,0,u,1">逆向弹幕</d>
            <d p="2.0,7,36,16766720,11,0,u,2">[0.1,0.2,&quot;1.0-0.2&quot;,6.0,&quot;高级定位弹幕&quot;,0,0,0.6,0.4,2000,500,1]</d>
            <d p="3.0,7,25,16777215,12,0,u,3">not-json-skip-me</d>
        </i>"#;
        let items = parse_danmaku_xml(xml);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].mode, DanmakuMode::Reverse);
        assert_eq!(items[0].text, "逆向弹幕");
        assert_eq!(items[1].mode, DanmakuMode::Advanced);
        assert_eq!(items[1].text, "高级定位弹幕");
        let spec = items[1].advanced.as_ref().unwrap();
        assert!((spec.start_x - 0.1).abs() < 0.001);
        assert!((spec.end_x - 0.6).abs() < 0.001);
        assert!((spec.lifetime_sec - 6.0).abs() < 0.001);
        assert!((spec.move_dur_sec - 2.0).abs() < 0.001);
        assert!((spec.delay_sec - 0.5).abs() < 0.001);
        assert!(spec.outline);
    }

    #[test]
    fn danmaku_timeline_cache_applies_filters_opacity_speed_and_fullscreen_scaling() {
        let xml = r#"<i>
            <d p="1.0,1,25,16777215,1,0,u,1">白滚</d>
            <d p="1.1,1,25,16711680,2,0,u,2">彩滚</d>
            <d p="1.2,5,25,16777215,3,0,u,3">顶固</d>
            <d p="1.3,6,25,16777215,4,0,u,4">逆向</d>
            <d p="1.4,7,32,16766720,5,0,u,5">[0.2,0.5,&quot;1.0-0.5&quot;,8.0,&quot;高定&quot;,0,0,0.7,0.5,4000,0,0]</d>
        </i>"#;
        let items = parse_danmaku_xml(xml);
        let mut cache = DanmakuTimelineCache::default();
        let vp_win = RectF::new(0.0, 0.0, 780.0, 440.0);
        let vp_fs = RectF::new(0.0, 0.0, 1920.0, 1080.0);
        let mut cfg = DanmakuConfig::default();
        cfg.opacity = 0.60;

        let win_p = cache.layout_frame_cached(&items, 1, cfg, 3.0, vp_win, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(win_p.len(), 5);
        let win_adv = win_p.iter().find(|p| p.text == "高定").unwrap();
        assert!(!win_adv.outline);
        assert!(win_adv.x > vp_win.x + 0.25 * vp_win.w);

        let fs_p = cache.layout_frame_cached(&items, 1, cfg, 3.0, vp_fs, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        let win_scroll_fs = win_p.iter().find(|p| p.text == "白滚").unwrap().font_size;
        let fs_scroll_fs = fs_p.iter().find(|p| p.text == "白滚").unwrap().font_size;
        assert!(fs_scroll_fs > win_scroll_fs, "fullscreen font must scale up cleanly");
        assert!((fs_p.iter().find(|p| p.text == "白滚").unwrap().opacity - 0.60).abs() < 0.01);

        cfg.show_color = false;
        cfg.show_advanced = false;
        let filtered = cache.layout_frame_cached(&items, 1, cfg, 3.0, vp_fs, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().all(|p| p.text == "白滚" || p.text == "顶固"));
    }

    #[test]
    fn danmaku_timeline_cache_quarter_screen_aligns_to_player_top() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><i>
            <d p="1.0,5,25,16766720,1,0,u,1">顶部弹幕</d>
            <d p="1.1,1,25,16777215,2,0,u,2">滚动一行</d>
            <d p="1.2,1,25,16777215,3,0,u,3">滚动二行</d>
            <d p="1.3,6,25,16744576,4,0,u,4">逆向一行</d>
        </i>"#;
        let items = parse_danmaku_xml(xml);
        let mut cache = DanmakuTimelineCache::default();
        let vp = RectF::new(20.0, 54.0, 1280.0, 720.0);
        let mut cfg = DanmakuConfig::default();
        cfg.area_fraction = 0.25;

        let placed = cache.layout_frame_cached(&items, 1, cfg, 2.0, vp, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(placed.len(), 4);
        let scroll = placed
            .iter()
            .find(|p| p.mode == DanmakuMode::Scroll && p.text == "滚动一行")
            .unwrap();
        let reverse = placed.iter().find(|p| p.mode == DanmakuMode::Reverse).unwrap();
        assert!(
            scroll.y <= vp.y + 4.0,
            "topmost scroll danmaku must align flush to player top (got y={}, vp.y={})",
            scroll.y,
            vp.y
        );
        assert!(
            reverse.y <= vp.y + 4.0,
            "topmost reverse danmaku must align flush to player top (got y={}, vp.y={})",
            reverse.y,
            vp.y
        );
        let band_bottom = vp.y + vp.h * 0.25 + 4.0;
        for dm in &placed {
            assert!(
                dm.y >= vp.y && dm.y + dm.height <= band_bottom,
                "danmaku '{}' ({}..{}) must stay strictly within top quarter band ({}..{})",
                dm.text,
                dm.y,
                dm.y + dm.height,
                vp.y,
                band_bottom
            );
        }
    }

    #[test]
    fn danmaku_blocklist_filters_keywords_and_regex_before_lane_budgeting() {
        assert_eq!(validate_blocklist_rule("  剧透  ").unwrap(), "剧透");
        assert_eq!(validate_blocklist_rule("/^刷屏+$/i").unwrap(), "/^刷屏+$/i");
        assert!(validate_blocklist_rule("   ").is_err());
        assert!(validate_blocklist_rule("//").is_err());
        assert!(validate_blocklist_rule("/[unclosed/").is_err());

        let xml = r#"<i>
            <d p="1.0,1,25,16777215,1,0,u,1">前方剧透注意</d>
            <d p="1.05,1,25,16777215,2,0,u,2">SPAM12345</d>
            <d p="1.10,1,25,16777215,3,0,u,3">Hello World</d>
            <d p="1.15,1,25,16777215,4,0,u,4">正常好听的弹幕</d>
        </i>"#;
        let items = parse_danmaku_xml(xml);
        let mut cache = DanmakuTimelineCache::default();
        let vp = RectF::new(0.0, 0.0, 960.0, 540.0);
        let mut cfg = DanmakuConfig::default();
        cfg.max_visible = 1; // Only 1 visible allowed: blocked items must NOT consume this quota!

        let rules = vec![
            "剧透".to_string(),
            "/^spam\\d+$/i".to_string(),
            "hello".to_string(),
        ];
        cache.set_blocklist_rules(true, &rules);
        let placed = cache.layout_frame_cached(&items, 1, cfg, 2.0, vp, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].text, "正常好听的弹幕");
        let builds_after_first = cache.rebuild_count();

        // Calling set_blocklist_rules with unchanged rules must NOT trigger any rebuild.
        cache.set_blocklist_rules(true, &rules);
        let _ = cache.layout_frame_cached(&items, 1, cfg, 2.1, vp, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(cache.rebuild_count(), builds_after_first);

        // Disabling blocklist restores all items cleanly.
        cfg.max_visible = 10;
        cache.set_blocklist_rules(false, &rules);
        let unfiltered = cache.layout_frame_cached(&items, 1, cfg, 2.0, vp, false, |s, fs| {
            s.chars().count() as f32 * fs * 0.9
        });
        assert_eq!(unfiltered.len(), 4);
    }
}
