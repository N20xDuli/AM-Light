//! Repeatable translation check: finds every Chinese string literal of the UI layer and fails
//! when one has no translation. Test-only; run it with
//! `cargo test --release --lib i18n_literal_audit -- --nocapture`.

use crate::i18n::{translate_ui_text_for, ui_label_for, ResolvedLang};
use std::path::{Path, PathBuf};

/// Files and folders whose literals are drawn, shown in a banner, or returned as a status text.
const UI_SCOPE: &[&str] = &[
    "app_ui/", "backends/", "custom_sources/", "d2d_renderer/", "native_player/bitperfect.rs",
    "plugins/", "win_app/", "am_exclusive.rs", "audio_viz.rs", "binaural_dsp.rs", "comments.rs",
    "compact_lyrics.rs", "custom_bg.rs", "desktop_lyrics.rs", "downloads.rs", "drm_fix.rs",
    "lib.rs", "listen_together.rs", "lyrics_view.rs", "perf_policy.rs", "playlist_export.rs",
    "popover.rs", "supporters.rs", "theme.rs", "updater.rs", "visualizers.rs", "whats_new.rs",
];

/// Whole files whose Chinese literals need no table entry.
const SKIPPED_FILES: &[(&str, &str)] = &[
    ("app_ui/language_fonts.rs", "language names and sample sentences, shown in their own language"),
    ("app_ui/settings_window/index.rs", "search keywords; the labels are the setting names themselves"),
    ("native_player/bitperfect.rs", "picks one of five languages next to each text"),
    ("plugins/lyrics_canvas.rs", "scripts sent to the lyrics canvas, not drawn by the app"),
    ("plugins/lyrics_webview.rs", "web page source, not drawn by the app"),
];

/// Single literals that may stay untranslated: `(file, texts separated by `|`, reason)`. A text ending in `…`
/// matches the start of the literal.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("app_ui/page_bili_home.rs", "广告|推广|会员购|创作中心|投稿|下载客户端|游戏中心|赞助|漫展|周边|创作者|B币",
        "words the page filters out, never drawn"),
    ("app_ui/actions/handlers.rs", "由 AM Light 导入", "description of the playlist created in the Apple Music library"),
    ("app_ui/context_menu.rs", "耳机|耳機|头戴|顯示", "parts of device names that pick the glyph, never drawn"),
    ("app_ui/detail_parts.rs", "藝人|專輯|時長|時間|曲", "a row that has all five languages in place"),
    ("app_ui/detail_parts.rs", "{y}年{m}月{d}日", "each language writes its own date here"),
    ("app_ui/detail_parts.rs", "国g", "sample for measuring the line height, never drawn"),
    ("app_ui/page_bili_social.rs", "国", "sample for measuring the line height, never drawn"),
    ("app_ui/navigation.rs", "我喜欢", "name of the KuGou playlist to fetch; only its songs are used"),
    ("custom_sources/js_runtime.rs", "\n(function(global) {…|\n(async function() {…", "script source"),
    ("d2d_renderer/core.rs", "D2D1CreateFactory 失败…|D3D11CreateDevice 失败…|D3D11Device 为空|IDXGIDevice cast 失败…|CreateDevice 失败…|CreateDeviceContext 失败…|GetAdapter 失败…|GetParent IDXGIFactory2 失败…|CreateSwapChainForHwnd 失败…|DWriteCreateFactory 失败…|WICImagingFactory 失败…|CreateSolidColorBrush 失败…|CreateStrokeStyle 失败…|SwapChain GetBuffer(0) 失败…|CreateBitmapFromDxgiSurface 失败…",
        "names the failed system call for bug reports; the sentence around it is translated"),
    ("drm_fix.rs", "[CmdletBinding()]…", "script source"),
    ("listen_together.rs", "我的耳机分你一半…", "message sent to a NetEase friend, not shown here"),
    ("plugins/ui_layout.rs", "CreateFileW({}) 失败…|CreateEventW(io) 失败…|CreateEventW(stop) 失败…|启动 layout.json 监听线程失败…",
        "written to the log only"),
    ("updater.rs", "AM Light v{ver} 更新概要 / What's New:…", "the author's release notes, published in Chinese"),
    ("visualizers.rs", "低域|中域|高域", "Japanese text of a label that has all five languages in place"),
];

/// Calls that only compare, search, log or assert; their literals never reach the screen.
const NOT_SHOWN: &[&str] = &[
    "contains", "starts_with", "ends_with", "strip_prefix", "strip_suffix", "trim_start_matches",
    "trim_end_matches", "matches!", "replace", "assert", "panic!", "expect", "eprintln", "println",
    "find", "split_once", "rsplit_once", "split", "logger", "log_", "==",
];

pub(crate) struct Literal {
    pub file: String,
    pub line: usize,
    pub text: String,
    /// The innermost calls around the literal, nearest first.
    ctx: Vec<String>,
}

pub(crate) struct Report {
    pub shown: Vec<Literal>,
    /// Indices into `shown`.
    pub missing: Vec<usize>,
    pub allowed: usize,
    pub unused_allowances: Vec<String>,
}

pub(crate) fn scan(src_root: &Path) -> Report {
    let mut files = Vec::new();
    collect_rs_files(src_root, &mut files);
    files.sort();
    let mut shown = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(src_root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let in_scope = UI_SCOPE.iter().any(|p| rel.starts_with(p));
        if !in_scope || rel.ends_with("tests.rs") || rel.contains("/tests/") || SKIPPED_FILES.iter().any(|&(f, _)| f == rel) {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("readable source file");
        shown.extend(
            chinese_literals(&source, &rel)
                .into_iter()
                .filter(|l| !l.ctx.iter().any(|c| NOT_SHOWN.iter().any(|n| c.contains(n)))),
        );
    }
    let mut used = vec![false; ALLOWED.len()];
    let mut missing = Vec::new();
    let mut allowed = 0usize;
    for (i, lit) in shown.iter().enumerate() {
        if is_translated(&lit.text) {
            continue;
        }
        let hit = ALLOWED
            .iter()
            .position(|&(f, texts, _)| f == lit.file && texts.split('|').any(|t| matches_allowance(t, &lit.text)));
        if let Some(at) = hit {
            used[at] = true;
            allowed += 1;
        } else {
            missing.push(i);
        }
    }
    let unused_allowances = ALLOWED
        .iter()
        .zip(&used)
        .filter(|&(_, &u)| !u)
        .map(|(&(f, part, _), _)| format!("{f}: {part}"))
        .collect();
    Report { shown, missing, allowed, unused_allowances }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

fn matches_allowance(allowed: &str, text: &str) -> bool {
    match allowed.strip_suffix('…') {
        Some(start) => text.starts_with(start),
        None => text == allowed,
    }
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// A format string counts as translated when it is with its values filled in. English and Korean
/// use no Chinese characters, so any that remain were not translated.
fn is_translated(text: &str) -> bool {
    if text.contains('\0') {
        let lang = ResolvedLang::En;
        return text.split('\0').all(|p| !has_cjk(&crate::i18n::dialog_part_for(p, lang)));
    }
    ["7", "Abc"].iter().any(|value| {
        let filled = fill_placeholders(text, value);
        [ResolvedLang::En, ResolvedLang::Ko].iter().all(|&lang| {
            !has_cjk(&translate_ui_text_for(&filled, lang)) || !has_cjk(&ui_label_for(&filled, lang))
        })
    })
}

fn fill_placeholders(s: &str, value: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' | '}' if it.peek() == Some(&c) => {
                it.next();
                out.push(c);
            }
            '{' => {
                for d in it.by_ref() {
                    if d == '}' {
                        break;
                    }
                }
                out.push_str(value);
            }
            _ => out.push(c),
        }
    }
    out
}

/// A small Rust lexer: skips comments, char literals and `#[cfg(test)]` items, and records the
/// calls each string sits in.
fn chinese_literals(src: &str, file: &str) -> Vec<Literal> {
    let b: Vec<char> = src.chars().collect();
    let at = |i: usize| b.get(i).copied();
    let (mut i, mut line) = (0usize, 1usize);
    let mut out: Vec<Literal> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut compared = false;
    let mut depth = 0usize;
    let mut test_attr = false;
    let mut test_depth: Option<usize> = None;
    while i < b.len() {
        let c = b[i];
        match c {
            '\n' => {
                line += 1;
                i += 1;
                continue;
            }
            '/' if at(i + 1) == Some('/') => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if at(i + 1) == Some('*') => {
                while i < b.len() && !(b[i] == '*' && at(i + 1) == Some('/')) {
                    line += usize::from(b[i] == '\n');
                    i += 1;
                }
                i += 2;
                continue;
            }
            '#' if ["#[cfg(test)", "#[cfg(all(test"].iter().any(|a| b[i..].iter().copied().take(a.len()).eq(a.chars())) => {
                test_attr = true;
                while i < b.len() && b[i] != ']' {
                    i += 1;
                }
                i += 1;
                continue;
            }
            '\'' => {
                if at(i + 1) == Some('\\') {
                    i += 3;
                    while i < b.len() && b[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                } else if at(i + 2) == Some('\'') {
                    i += 3;
                } else {
                    i += 1; // lifetime
                }
                continue;
            }
            _ => {}
        }
        let hashes = b[i + 1..].iter().take_while(|&&h| h == '#').count();
        let raw = c == 'r' && word.is_empty() && at(i + 1 + hashes) == Some('"');
        if c == '"' || raw {
            let start = line;
            let mut text = String::new();
            if raw {
                i += hashes + 2;
                while i < b.len()
                    && !(b[i] == '"' && b[i + 1..].iter().take(hashes).all(|&h| h == '#'))
                {
                    line += usize::from(b[i] == '\n');
                    text.push(b[i]);
                    i += 1;
                }
                i += hashes + 1;
            } else {
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\\' {
                        i += 1;
                        match b[i] {
                            'n' => text.push('\n'),
                            't' => text.push('\t'),
                            '0' => text.push('\0'),
                            'u' => {
                                let hex: String =
                                    b[i + 2..].iter().take_while(|&&h| h != '}').collect();
                                i += hex.len() + 2;
                                text.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                            }
                            '\n' | '\r' => {
                                line += usize::from(b[i] == '\n');
                                while at(i + 1).is_some_and(char::is_whitespace) {
                                    i += 1;
                                    line += usize::from(b[i] == '\n');
                                }
                            }
                            other => text.push(other),
                        }
                    } else {
                        line += usize::from(b[i] == '\n');
                        text.push(b[i]);
                    }
                    i += 1;
                }
                i += 1;
            }
            if test_depth.is_none() && has_cjk(&text) {
                let mut ctx: Vec<String> = stack.iter().rev().take(3).cloned().collect();
                if compared {
                    ctx.push("==".into());
                }
                out.push(Literal { file: file.to_string(), line: start, text, ctx });
            }
            word.clear();
            compared = false;
            continue;
        }
        if c.is_alphanumeric() || matches!(c, '_' | '!' | '.') || (c == ':' && (at(i + 1) == Some(':') || word.ends_with(':'))) {
            // `!=` compares; `name!` is a macro.
            if c == '!' && at(i + 1) == Some('=') {
                compared = true;
                word.clear();
                i += 2;
                continue;
            }
            word.push(c);
            compared = false;
            i += 1;
            continue;
        }
        match c {
            '(' | '[' => stack.push(std::mem::take(&mut word)),
            ')' | ']' => {
                stack.pop();
            }
            '{' => {
                depth += 1;
                if std::mem::take(&mut test_attr) && test_depth.is_none() {
                    test_depth = Some(depth);
                }
                stack.push("{".into());
            }
            '}' => {
                if test_depth == Some(depth) {
                    test_depth = None;
                }
                depth = depth.saturating_sub(1);
                stack.pop();
            }
            ';' => test_attr = false,
            '=' if at(i + 1) == Some('=') => {
                compared = true;
                word.clear();
                i += 2;
                continue;
            }
            // A literal left of `=>` is a match pattern, not output.
            '=' if at(i + 1) == Some('>') => {
                for l in out.iter_mut().rev().take_while(|l| l.line == line) {
                    l.ctx.push("==".into());
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            word.clear();
            compared = false;
        }
        i += 1;
    }
    out
}

#[test]
fn every_chinese_ui_literal_has_a_translation() {
    let report = scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    println!(
        "UI literals: {}, not translated: {}, allowed: {}",
        report.shown.len(),
        report.missing.len(),
        report.allowed
    );
    assert!(report.shown.len() > 3000, "the scan no longer finds the UI literals");
    let missing: Vec<String> = report
        .missing
        .iter()
        .map(|&i| &report.shown[i])
        .map(|l| format!("{}:{}  {}", l.file, l.line, l.text))
        .collect();
    assert!(
        missing.is_empty(),
        "add these to src/i18n_extra.rs, or to ALLOWED with a reason:\n{}",
        missing.join("\n")
    );
    assert!(
        report.unused_allowances.is_empty(),
        "remove the allowances that match nothing: {:?}",
        report.unused_allowances
    );
}

#[test]
fn extra_rows_are_complete_and_keep_every_placeholder() {
    let mut seen = std::collections::HashSet::new();
    for (key, vals, label) in crate::i18n_extra::all_rows() {
        assert!(seen.insert(key), "duplicate row: {key}");
        let slots = key.matches("{}").count() + key.matches("{n}").count() + key.matches("{t}").count();
        for (val, lang) in vals.iter().zip(["zh-TW", "en", "ja", "ko"]) {
            assert!(!val.trim().is_empty(), "{lang} is empty for {key}");
            let filled = if val.contains("{1}") {
                (1..=slots).all(|n| val.contains(&format!("{{{n}}}")))
            } else {
                val.matches("{}").count() == slots
            };
            assert!(filled, "{lang} loses a placeholder of {key}: {val}");
            if matches!(lang, "en" | "ko") {
                assert!(!has_cjk(val), "{lang} still has Chinese for {key}: {val}");
            }
        }
        // Everything `draw_text` gets passes through the general rows, titles included.
        let plain: String = key.replace("{}", "").replace("{n}", "").replace("{t}", "");
        assert!(
            label || plain.chars().count() > 1,
            "{key} is too general for a row that applies to every text"
        );
    }
}
