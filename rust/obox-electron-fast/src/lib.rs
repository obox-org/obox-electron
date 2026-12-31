mod html_fast;
mod mem_trim;
mod static_guard;

use napi_derive::napi;
use std::path::Path;

#[napi(object)]
pub struct JsResolvedStaticFile {
    pub status: u32,
    pub real_path: Option<String>,
    pub content_type: String,
    pub is_html: bool,
    pub size: f64,
}

#[napi(object)]
pub struct JsFuzzyRankItem {
    pub index: u32,
    pub score: i32,
}

#[napi]
pub fn rewrite_vite_html_assets(html: String) -> String {
    html_fast::rewrite_vite_html_assets(&html)
}

#[napi]
pub fn inject_into_html_head(html: String, snippet: String) -> String {
    html_fast::inject_into_html_head(&html, &snippet)
}

#[napi]
pub fn resolve_confined_static_file(
    base_root: String,
    folder_name: String,
    rel_segments: Vec<String>,
) -> JsResolvedStaticFile {
    let res = static_guard::resolve_confined_static_file(
        Path::new(&base_root),
        &folder_name,
        &rel_segments,
    );
    JsResolvedStaticFile {
        status: res.status as u32,
        real_path: res.real_path,
        content_type: res.content_type,
        is_html: res.is_html,
        size: res.size as f64,
    }
}

#[napi]
pub fn compute_extensions_dir_signature(dir: String) -> String {
    static_guard::compute_extensions_dir_signature(Path::new(&dir))
}

#[napi]
pub fn trim_process_memory(pids: Option<Vec<u32>>) -> u32 {
    let list = pids.unwrap_or_default();
    mem_trim::trim_process_memory(&list)
}

/// Subsequence fuzzy scorer replacing JS command/search filtering loops.
#[napi]
pub fn fuzzy_rank_strings(query: String, candidates: Vec<String>, limit: Option<u32>) -> Vec<JsFuzzyRankItem> {
    let q_lower = query.trim().to_ascii_lowercase();
    let max_out = limit.unwrap_or(50) as usize;
    if q_lower.is_empty() {
        return (0..candidates.len().min(max_out))
            .map(|i| JsFuzzyRankItem { index: i as u32, score: 0 })
            .collect();
    }
    let q_bytes = q_lower.as_bytes();
    let mut scored = Vec::new();
    for (idx, cand) in candidates.iter().enumerate() {
        let c_lower = cand.to_ascii_lowercase();
        let c_bytes = c_lower.as_bytes();
        if let Some(pos) = c_lower.find(&q_lower) {
            let bonus = if pos == 0 { 100 } else { 60 - (pos.min(40) as i32) };
            scored.push(JsFuzzyRankItem {
                index: idx as u32,
                score: bonus + (q_bytes.len() as i32 * 4),
            });
            continue;
        }
        let mut qi = 0usize;
        let mut streak = 0i32;
        let mut score = 0i32;
        for &b in c_bytes {
            if qi < q_bytes.len() && b == q_bytes[qi] {
                qi += 1;
                streak += 1;
                score += 4 + streak * 2;
            } else {
                streak = 0;
            }
        }
        if qi == q_bytes.len() {
            scored.push(JsFuzzyRankItem { index: idx as u32, score });
        }
    }
    scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.index.cmp(&b.index)));
    scored.truncate(max_out);
    scored
}
