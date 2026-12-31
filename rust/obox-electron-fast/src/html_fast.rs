/// Single-pass zero-regex HTML asset rewriter for Vite-compiled micro-frontends.
/// Rewrites root-relative `src="/..."` and `href="/..."` (excluding `//...` and `/ext-web/...`)
/// into `./...` without allocating intermediate regex capture groups.
pub fn rewrite_vite_html_assets(html: &str) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 64);
    let mut i = 0usize;

    while i < len {
        // Check for word-boundary `src=` or `href=` (case-insensitive)
        let prev_is_word = i > 0
            && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'-');

        if !prev_is_word {
            let matched_attr_len = if i + 4 <= len && bytes[i..i + 4].eq_ignore_ascii_case(b"src=") {
                Some(4)
            } else if i + 5 <= len && bytes[i..i + 5].eq_ignore_ascii_case(b"href=") {
                Some(5)
            } else {
                None
            };

            if let Some(attr_len) = matched_attr_len {
                let quote_pos = i + attr_len;
                if quote_pos + 1 < len {
                    let quote = bytes[quote_pos];
                    if (quote == b'"' || quote == b'\'') && bytes[quote_pos + 1] == b'/' {
                        let rest = &bytes[quote_pos + 1..];
                        let is_protocol_rel = rest.len() >= 2 && rest[1] == b'/';
                        let is_ext_web = rest.len() >= 9 && rest[..9].eq_ignore_ascii_case(b"/ext-web/");
                        if !is_protocol_rel && !is_ext_web {
                            out.push_str(&html[i..quote_pos + 1]);
                            out.push('.');
                            out.push('/');
                            i = quote_pos + 2;
                            continue;
                        }
                    }
                }
            }
        }

        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Injects a `<script>` or `<style>` snippet right after `<head...>` (or prepends if absent)
/// in a single ASCII-case-insensitive scan.
pub fn inject_into_html_head(html: &str, snippet: &str) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i + 5 <= len {
        if bytes[i] == b'<' && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"head") {
            let next_b = if i + 5 < len { bytes[i + 5] } else { 0 };
            if next_b == b'>' || next_b.is_ascii_whitespace() {
                if let Some(rel_close) = bytes[i + 5..].iter().position(|&b| b == b'>') {
                    let insert_at = i + 5 + rel_close + 1;
                    let mut out = String::with_capacity(len + snippet.len() + 2);
                    out.push_str(&html[..insert_at]);
                    out.push('\n');
                    out.push_str(snippet);
                    out.push_str(&html[insert_at..]);
                    return out;
                }
            }
        }
        i += 1;
    }
    let mut out = String::with_capacity(len + snippet.len() + 1);
    out.push_str(snippet);
    out.push('\n');
    out.push_str(html);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_root_assets_but_preserves_protocol_and_ext_web() {
        let input = r#"<head><script src="/assets/app.js"></script><link href="//cdn.example/a.css"><a href="/ext-web/123/x"></a></head>"#;
        let out = rewrite_vite_html_assets(input);
        assert!(out.contains(r#"src="./assets/app.js""#));
        assert!(out.contains(r#"href="//cdn.example/a.css""#));
        assert!(out.contains(r#"href="/ext-web/123/x""#));
    }

    #[test]
    fn injects_after_head_tag() {
        let out = inject_into_html_head(
            r#"<html><HEAD lang="en"><title>x</title></HEAD></html>"#,
            "<script>1</script>",
        );
        assert!(out.contains("<HEAD lang=\"en\">\n<script>1</script><title>x</title>"));
    }
}
