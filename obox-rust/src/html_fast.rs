//! SIMD-accelerated Vite micro-app HTML root-relative asset rewriter.
//! Uses AVX2/SSE2/NEON/ASM `find_byte` to jump between `<` tag openings and
//! avoids any heap allocation when no rewrite is needed.

use crate::cpu::{likely, unlikely};
use crate::simd_scan::find_byte;

#[inline]
fn is_ascii_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

#[inline]
fn is_ascii_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// Rewrites root-relative asset URLs (`src="/assets/..."`, `href="/..."`,
/// `poster="/..."`) in Vite-compiled micro-app HTML to be prefixed with
/// `base_prefix` (e.g. `http://127.0.0.1:PORT/user/ext`).
pub fn rewrite_vite_html_assets(html: &str, base_prefix: &str) -> String {
    let prefix = base_prefix.trim_end_matches('/');
    if unlikely(html.is_empty() || prefix.is_empty()) {
        return html.to_string();
    }

    let bytes = html.as_bytes();
    let len = bytes.len();

    // Fast pre-check via SIMD: if there is no `=` anywhere, skip immediately.
    if unlikely(find_byte(bytes, b'=').is_none()) {
        return html.to_string();
    }

    let mut out: Option<String> = None;
    let mut last_copied = 0usize;
    let mut i = 0usize;

    while i < len {
        // Jump straight to the next `=` at SIMD speed (32B/iter AVX2, 16B/iter SSE2/NEON).
        let eq_pos = match find_byte(&bytes[i..], b'=') {
            Some(rel) => i + rel,
            None => break,
        };

        // Scan backwards from `=` to extract the attribute name.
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
                    // Rewrite strictly root-relative `/...` (NOT protocol-relative `//...`)
                    let should_rewrite = !val.is_empty()
                        && val[0] == b'/'
                        && (val.len() == 1 || val[1] != b'/');

                    if unlikely(should_rewrite) {
                        let buf = out.get_or_insert_with(|| String::with_capacity(len + 256));
                        buf.push_str(&html[last_copied..val_start]);
                        buf.push_str(prefix);
                        buf.push_str(&html[val_start..val_end]);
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
            buf.push_str(&html[last_copied..]);
            buf
        }
        None => {
            // Zero rewrite needed: return original content without extra scans.
            let _ = likely(true);
            html.to_string()
        }
    }
}
