//! Direct Rust replacements for hot JavaScript functions inside Electron's
//! built-in `lib/` runtime:
//!
//! 1. `lib/node/asar-fs-wrapper.ts` -> `split_asar_path_fast`
//!    Replaces JS RegExp `/\.asar/i` + multi-pass string slicing executed on EVERY
//!    Node `fs.*` syscall with SIMD/ASM zero-allocation rejection & single-pass split.
//! 2. `lib/browser/parse-features-string.ts` -> `parse_features_string_fast`
//!    Replaces `source.split(',').map(kv => kv.split('=').map(s => s.trim()))` with
//!    single-pass SIMD delimiter scanning & zero intermediate JS arrays.
//! 3. `lib/browser/api/protocol.ts` / HTTP bridge -> `parse_http_headers_fast`,
//!    `minify_json_fast`, and `fast_ipc_channel_hash`.

use crate::cpu::{likely, unlikely};
use crate::simd_scan::{fast_hash64, find_any2, find_asar_extension_ci, find_byte};
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsarSplitOutput {
    pub is_asar: bool,
    pub asar_path: String,
    pub file_path: String,
}

#[inline(always)]
fn is_sep(b: u8, is_windows: bool) -> bool {
    if is_windows {
        b == b'/' || b == b'\\'
    } else {
        b == b'/'
    }
}

/// Fast SIMD-accelerated `.asar` path splitter replacing JS `splitStringPath`
/// in Electron's `lib/node/asar-fs-wrapper.ts`.
///
/// Common case (95%+ of `fs` syscalls do NOT touch an `.asar` archive):
/// `find_asar_extension_ci` scans 32 bytes/cycle (AVX2) or 16 bytes/cycle (SSE2/NEON)
/// and returns immediately with ZERO heap allocations!
pub fn split_asar_path_fast(raw_path: &str, is_windows: bool) -> AsarSplitOutput {
    let bytes = raw_path.as_bytes();
    // Fast-path rejection: no `.asar` token anywhere in path.
    let first_dot = match find_asar_extension_ci(bytes, 0) {
        Some(pos) => pos,
        None => {
            return AsarSplitOutput {
                is_asar: false,
                asar_path: String::new(),
                file_path: String::new(),
            };
        }
    };

    // Walk all `.asar` occurrences and find the deepest valid archive boundary
    // (either end-of-path or immediately followed by a path separator).
    let mut best_end: Option<usize> = None;
    let mut cursor = first_dot;
    while let Some(dot) = find_asar_extension_ci(bytes, cursor) {
        let after = dot + 5;
        // Ensure the filename isn't just bare `.asar` (must have a name or prefix before `.asar` or start of segment)
        let valid_boundary = after == bytes.len() || is_sep(bytes[after], is_windows);
        // Reject dotfile named literally `.asar` with no stem before it
        let has_stem = dot > 0 && !is_sep(bytes[dot - 1], is_windows);
        if likely(valid_boundary && has_stem) {
            best_end = Some(after);
        }
        cursor = dot + 1;
    }

    let prefix_end = match best_end {
        Some(e) => e,
        None => {
            return AsarSplitOutput {
                is_asar: false,
                asar_path: String::new(),
                file_path: String::new(),
            };
        }
    };

    let mut start = prefix_end;
    let mut end = bytes.len();
    while start < end && is_sep(bytes[start], is_windows) {
        start += 1;
    }
    while end > start && is_sep(bytes[end - 1], is_windows) {
        end -= 1;
    }

    AsarSplitOutput {
        is_asar: true,
        asar_path: raw_path[..prefix_end].to_string(),
        file_path: if start < end {
            raw_path[start..end].to_string()
        } else {
            String::new()
        },
    }
}

#[inline(always)]
fn trim_ascii_bytes(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

#[inline]
fn is_int_feature_key(key: &str) -> bool {
    matches!(
        key,
        "top"
            | "left"
            | "innerWidth"
            | "innerHeight"
            | "x"
            | "y"
            | "width"
            | "height"
            | "minWidth"
            | "maxWidth"
            | "minHeight"
            | "maxHeight"
    )
}

#[inline]
fn is_allowed_web_pref(key: &str) -> bool {
    matches!(
        key,
        "zoomFactor" | "nodeIntegration" | "javascript" | "contextIsolation" | "webviewTag"
    )
}

#[inline]
fn is_allowed_window_option(key: &str) -> bool {
    matches!(
        key,
        "top"
            | "left"
            | "innerWidth"
            | "innerHeight"
            | "x"
            | "y"
            | "width"
            | "height"
            | "minWidth"
            | "minHeight"
            | "maxWidth"
            | "maxHeight"
            | "opacity"
            | "show"
            | "center"
            | "useContentSize"
            | "frame"
            | "transparent"
            | "hasShadow"
            | "movable"
            | "closable"
            | "focusable"
            | "minimizable"
            | "maximizable"
            | "fullscreenable"
            | "alwaysOnTop"
            | "skipTaskbar"
            | "modal"
            | "acceptFirstMouse"
            | "autoHideMenuBar"
            | "enableLargerThanScreen"
            | "paintWhenInitiallyHidden"
            | "roundedCorners"
            | "thickFrame"
            | "disableAutoHideCursor"
            | "hiddenInMissionControl"
            | "title"
            | "backgroundColor"
            | "tabbingIdentifier"
            | "titleBarStyle"
            | "vibrancy"
            | "visualEffectState"
            | "backgroundMaterial"
    )
}

fn coerce_feature_value(key: &str, value: Option<&str>) -> JsonValue {
    if key == "opacity" {
        if let Some(v) = value {
            if let Ok(f) = v.parse::<f64>() {
                if let Some(num) = serde_json::Number::from_f64(f) {
                    return JsonValue::Number(num);
                }
            }
        }
        return JsonValue::Null;
    }

    if is_int_feature_key(key) {
        if let Some(v) = value {
            // Match JS parseInt(v, 10) prefix parsing
            let trimmed = v.trim_start();
            let mut end = 0usize;
            let bytes = trimmed.as_bytes();
            if !bytes.is_empty() && (bytes[0] == b'-' || bytes[0] == b'+') {
                end = 1;
            }
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if let Ok(n) = trimmed[..end].parse::<i64>() {
                return JsonValue::Number(n.into());
            }
        }
        return JsonValue::Null;
    }

    match value {
        None | Some("true") | Some("1") | Some("yes") => JsonValue::Bool(true),
        Some("false") | Some("0") | Some("no") => JsonValue::Bool(false),
        Some(other) => JsonValue::String(other.to_string()),
    }
}

/// Replaces `parseCommaSeparatedKeyValue` in `lib/browser/parse-features-string.ts`.
pub fn parse_kv_features_fast(source: &str) -> JsonMap<String, JsonValue> {
    let mut out = JsonMap::new();
    let bytes = source.as_bytes();
    let len = bytes.len();
    if unlikely(len == 0) {
        return out;
    }

    let mut pos = 0usize;
    while pos <= len {
        let pair_end = match find_byte(&bytes[pos..], b',') {
            Some(rel) => pos + rel,
            None => len,
        };
        let segment = &bytes[pos..pair_end];
        if likely(!segment.is_empty()) {
            let (raw_key, raw_val) = match find_byte(segment, b'=') {
                Some(eq) => (trim_ascii_bytes(&segment[..eq]), Some(trim_ascii_bytes(&segment[eq + 1..]))),
                None => (trim_ascii_bytes(segment), None),
            };
            if likely(!raw_key.is_empty()) {
                if let Ok(key_str) = std::str::from_utf8(raw_key) {
                    let val_str = raw_val.and_then(|v| std::str::from_utf8(v).ok());
                    out.insert(key_str.to_string(), coerce_feature_value(key_str, val_str));
                }
            }
        }
        if pair_end == len {
            break;
        }
        pos = pair_end + 1;
    }

    out
}

/// Replaces `parseFeatures` in `lib/browser/parse-features-string.ts`.
pub fn parse_features_string_fast(features: &str) -> JsonValue {
    let mut parsed = parse_kv_features_fast(features);
    let mut web_preferences = JsonMap::new();
    let mut options = JsonMap::new();

    if let Some(left) = parsed.get("left").cloned() {
        parsed.insert("x".to_string(), left);
    }
    if let Some(top) = parsed.get("top").cloned() {
        parsed.insert("y".to_string(), top);
    }
    parsed.remove("resizable");

    for (k, v) in parsed {
        if is_allowed_web_pref(&k) {
            web_preferences.insert(k, v);
        } else if is_allowed_window_option(&k) {
            options.insert(k, v);
        }
    }

    let mut root = JsonMap::with_capacity(2);
    root.insert("options".to_string(), JsonValue::Object(options));
    root.insert("webPreferences".to_string(), JsonValue::Object(web_preferences));
    JsonValue::Object(root)
}

/// SIMD-accelerated HTTP header block parser (`Name: Value\r\n`).
pub fn parse_http_headers_fast(raw: &str) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;

    while pos < len {
        let line_end = match find_byte(&bytes[pos..], b'\n') {
            Some(rel) => pos + rel,
            None => len,
        };
        let mut line = &bytes[pos..line_end];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        if likely(!line.is_empty()) {
            if let Some(colon) = find_byte(line, b':') {
                let k = trim_ascii_bytes(&line[..colon]);
                let v = trim_ascii_bytes(&line[colon + 1..]);
                if likely(!k.is_empty()) {
                    if let (Ok(ks), Ok(vs)) = (std::str::from_utf8(k), std::str::from_utf8(v)) {
                        headers.insert(ks.to_ascii_lowercase(), vs.to_string());
                    }
                }
            }
        }
        if line_end == len {
            break;
        }
        pos = line_end + 1;
    }

    headers
}

/// SIMD-accelerated JSON minifier (strips non-string whitespace in one pass,
/// reducing IPC payload serialization & memory footprint).
pub fn minify_json_fast(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = Vec::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if unlikely(b == b'"') {
            // Inside string literal: jump straight to next `"` or `\` using SIMD `find_any2`!
            let str_start = i;
            i += 1;
            while i < len {
                match find_any2(&bytes[i..], b'"', b'\\') {
                    Some(rel) => {
                        let hit = i + rel;
                        if unlikely(bytes[hit] == b'\\') {
                            i = (hit + 2).min(len);
                        } else {
                            i = hit + 1;
                            break;
                        }
                    }
                    None => {
                        i = len;
                        break;
                    }
                }
            }
            out.extend_from_slice(&bytes[str_start..i]);
        } else if b == b' ' || b == b'\n' || b == b'\r' || b == b'\t' {
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }

    // SAFETY: input was valid UTF-8 and we only removed ASCII whitespace bytes outside strings.
    unsafe { String::from_utf8_unchecked(out) }
}

/// Fast 64-bit IPC channel fingerprint (returned as hex string for JS/N-API safety).
pub fn fast_ipc_channel_hash(channel: &str) -> String {
    format!("{:016x}", fast_hash64(channel.as_bytes()))
}

/// Zero-copy `&[u8]` JSON minifier returning raw UTF-8 bytes directly (avoids V8 UTF-16 transcoding).
pub fn minify_json_bytes(bytes: &[u8]) -> Vec<u8> {
    let len = bytes.len();
    let mut out = Vec::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if unlikely(b == b'"') {
            let str_start = i;
            i += 1;
            while i < len {
                match find_any2(&bytes[i..], b'"', b'\\') {
                    Some(rel) => {
                        let hit = i + rel;
                        if unlikely(bytes[hit] == b'\\') {
                            i = (hit + 2).min(len);
                        } else {
                            i = hit + 1;
                            break;
                        }
                    }
                    None => {
                        i = len;
                        break;
                    }
                }
            }
            out.extend_from_slice(&bytes[str_start..i]);
        } else if b == b' ' || b == b'\n' || b == b'\r' || b == b'\t' {
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }
    out
}

/// Zero-allocation ASAR archive boundary offset detector on raw path bytes.
/// Returns `-1` if no valid `.asar` archive boundary exists, otherwise returns
/// the byte length of the archive prefix (matching Electron's C++ `FindArchivePrefixLength`).
#[inline]
pub fn find_asar_prefix_offset_bytes(bytes: &[u8], is_windows: bool) -> i32 {
    let first_dot = match find_asar_extension_ci(bytes, 0) {
        Some(pos) => pos,
        None => return -1,
    };
    let mut best_end: i32 = -1;
    let mut cursor = first_dot;
    while let Some(dot) = find_asar_extension_ci(bytes, cursor) {
        let after = dot + 5;
        let valid_boundary = after == bytes.len() || is_sep(bytes[after], is_windows);
        let has_stem = dot > 0 && !is_sep(bytes[dot - 1], is_windows);
        if likely(valid_boundary && has_stem) {
            best_end = after as i32;
        }
        cursor = dot + 1;
    }
    best_end
}

/// Batch SIMD/ASM ASAR archive boundary scanner over `\n`-delimited path buffers.
/// Amortizes the N-API call boundary across hundreds/thousands of paths.
pub fn find_asar_offsets_batch_bytes(joined: &[u8], is_windows: bool) -> Vec<i32> {
    let mut results = Vec::new();
    let len = joined.len();
    let mut pos = 0usize;
    while pos < len {
        let end = match find_byte(&joined[pos..], b'\n') {
            Some(rel) => pos + rel,
            None => len,
        };
        results.push(find_asar_prefix_offset_bytes(&joined[pos..end], is_windows));
        pos = end + 1;
    }
    results
}
