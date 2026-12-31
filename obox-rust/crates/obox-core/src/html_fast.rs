//! SIMD-accelerated Vite micro-app HTML root-relative asset rewriter.
//! Provides both `String` and zero-copy `&[u8]` -> `Vec<u8>` Buffer APIs so
//! Node/Electron HTTP servers never transcode HTML through V8 UTF-16 strings.

use crate::cpu::unlikely;
use crate::simd_scan::find_byte;

#[inline(always)]
fn is_ascii_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

#[inline(always)]
fn is_ascii_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

pub fn rewrite_vite_html_bytes(bytes: &[u8], base_prefix: &str) -> Vec<u8> {
    let prefix = base_prefix.trim_end_matches('/').as_bytes();
    let len = bytes.len();
    if unlikely(len == 0 || prefix.is_empty()) {
        return bytes.to_vec();
    }

    if unlikely(find_byte(bytes, b'=').is_none()) {
        return bytes.to_vec();
    }

    let mut out: Option<Vec<u8>> = None;
    let mut last_copied = 0usize;
    let mut i = 0usize;

    while i < len {
        let eq_pos = match find_byte(&bytes[i..], b'=') {
            Some(rel) => i + rel,
            None => break,
        };

        let mut name_end = eq_pos;
        while name_end > 0 && is_ascii_space(bytes[name_end - 1]) {
            name_end -= 1;
        }
        let mut name_start = name_end;
        while name_start > 0 && is_ascii_ident_char(bytes[name_start - 1]) {
            name_start -= 1;
        }
        let attr_name = &bytes[name_start..name_end];
        let is_target_attr = attr_name.eq_ignore_ascii_case(b"src")
            || attr_name.eq_ignore_ascii_case(b"href")
            || attr_name.eq_ignore_ascii_case(b"poster");

        if unlikely(is_target_attr) {
            let mut v = eq_pos + 1;
            while v < len && is_ascii_space(bytes[v]) {
                v += 1;
            }
            if v < len && (bytes[v] == b'"' || bytes[v] == b'\'') {
                let quote = bytes[v];
                let val_start = v + 1;
                if let Some(rel_end) = find_byte(&bytes[val_start..], quote) {
                    let val_end = val_start + rel_end;
                    let val = &bytes[val_start..val_end];
                    let should_rewrite = !val.is_empty()
                        && val[0] == b'/'
                        && (val.len() == 1 || val[1] != b'/');

                    if unlikely(should_rewrite) {
                        let buf = out.get_or_insert_with(|| Vec::with_capacity(len + 256));
                        buf.extend_from_slice(&bytes[last_copied..val_start]);
                        buf.extend_from_slice(prefix);
                        buf.extend_from_slice(&bytes[val_start..val_end]);
                        last_copied = val_end;
                    }
                    i = val_end + 1;
                    continue;
                }
            }
        }
        i = eq_pos + 1;
    }

    match out {
        Some(mut buf) => {
            buf.extend_from_slice(&bytes[last_copied..]);
            buf
        }
        None => bytes.to_vec(),
    }
}

pub fn rewrite_vite_html_assets(html: &str, base_prefix: &str) -> String {
    let rewritten = rewrite_vite_html_bytes(html.as_bytes(), base_prefix);
    // SAFETY: both input and ASCII prefix are valid UTF-8 and we only splice at ASCII boundaries.
    unsafe { String::from_utf8_unchecked(rewritten) }
}
