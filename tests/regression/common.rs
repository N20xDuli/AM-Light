//! Shared test-only source-scanning helpers used across integration regression modules.

use std::path::{Path, PathBuf};

pub fn walk_rs_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk_rs_files_recursive(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

pub fn strip_inline_test_module(full: &str) -> &str {
    let mut offset = 0usize;
    while let Some(pos) = full[offset..].find("#[cfg(test)]") {
        let abs = offset + pos;
        let line_start = full[..abs].rfind('\n').map(|i| i + 1).unwrap_or(0);
        if full[line_start..abs].trim().is_empty() {
            let after = full[abs + "#[cfg(test)]".len()..].trim_start();
            if let Some(rest) = after.strip_prefix("mod ") {
                let mod_name = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                let tail = rest[mod_name.len()..].trim_start();
                if mod_name.contains("test") && tail.starts_with('{') {
                    return &full[..line_start];
                }
            }
        }
        offset = abs + "#[cfg(test)]".len();
        if offset >= full.len() {
            break;
        }
    }
    full
}

pub fn read_module_sources_concat(module_stem: &str) -> String {
    let mut out = String::new();
    let single = PathBuf::from(format!("src/{module_stem}.rs"));
    let dir = PathBuf::from(format!("src/{module_stem}"));
    let mut paths = Vec::new();
    if single.is_file() {
        paths.push(single);
    }
    if dir.is_dir() {
        walk_rs_files_recursive(&dir, &mut paths);
    }
    assert!(
        !paths.is_empty(),
        "expected src/{module_stem}.rs or src/{module_stem}/**/*.rs"
    );
    for p in paths {
        if p.file_name().and_then(|n| n.to_str()) == Some("tests.rs") {
            continue;
        }
        let full = std::fs::read_to_string(&p).expect("read rs source");
        let prod = strip_inline_test_module(&full);
        out.push_str(prod);
        out.push('\n');
    }
    out
}
