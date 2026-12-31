use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone)]
pub struct ResolvedStaticFile {
    pub status: u16,
    pub real_path: Option<String>,
    pub content_type: String,
    pub is_html: bool,
    pub size: u64,
}

pub fn mime_for_path(path: &Path) -> (&'static str, bool) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html") | Some("htm") => ("text/html; charset=utf-8", true),
        Some("js") | Some("mjs") | Some("cjs") => ("application/javascript; charset=utf-8", false),
        Some("css") => ("text/css; charset=utf-8", false),
        Some("json") | Some("map") => ("application/json; charset=utf-8", false),
        Some("svg") => ("image/svg+xml", false),
        Some("png") => ("image/png", false),
        Some("jpg") | Some("jpeg") => ("image/jpeg", false),
        Some("gif") => ("image/gif", false),
        Some("webp") => ("image/webp", false),
        Some("ico") => ("image/x-icon", false),
        Some("woff") => ("font/woff", false),
        Some("woff2") => ("font/woff2", false),
        Some("ttf") => ("font/ttf", false),
        Some("otf") => ("font/otf", false),
        Some("wasm") => ("application/wasm", false),
        Some("txt") => ("text/plain; charset=utf-8", false),
        _ => ("application/octet-stream", false),
    }
}

/// Strictly confines a static extension asset request under `<base_root>/<folder_name>/...`,
/// blocking traversal (`..`), null bytes, symlinks escaping `extDir`, and persistent `data/` & `storage/`.
pub fn resolve_confined_static_file(
    base_root: &Path,
    folder_name: &str,
    rel_segments: &[String],
) -> ResolvedStaticFile {
    let forbidden = || ResolvedStaticFile {
        status: 403,
        real_path: None,
        content_type: "text/plain; charset=utf-8".to_string(),
        is_html: false,
        size: 0,
    };
    let not_found = || ResolvedStaticFile {
        status: 404,
        real_path: None,
        content_type: "text/plain; charset=utf-8".to_string(),
        is_html: false,
        size: 0,
    };

    if folder_name.is_empty()
        || folder_name.contains("..")
        || folder_name.contains('/')
        || folder_name.contains('\\')
        || folder_name.contains('\0')
    {
        return forbidden();
    }

    let segs: Vec<String> = if rel_segments.is_empty() {
        vec!["index.html".to_string()]
    } else {
        rel_segments
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect()
    };
    if segs.is_empty() {
        return forbidden();
    }

    let first = segs[0].to_ascii_lowercase();
    if first == "data"
        || first == "storage"
        || segs
            .iter()
            .any(|s| s == ".." || s == "." || s.contains('\0') || s.contains('\\'))
    {
        return forbidden();
    }

    let real_ext_dir = match fs::canonicalize(base_root.join(folder_name)) {
        Ok(p) => p,
        Err(_) => return not_found(),
    };
    let real_base = match fs::canonicalize(base_root) {
        Ok(p) => p,
        Err(_) => return not_found(),
    };
    if real_ext_dir == real_base || !real_ext_dir.starts_with(&real_base) {
        return forbidden();
    }

    let mut candidate = real_ext_dir.clone();
    for seg in &segs {
        candidate.push(seg);
    }

    let mut meta = match fs::metadata(&candidate) {
        Ok(m) => m,
        Err(_) => return not_found(),
    };
    if meta.is_dir() {
        candidate.push("index.html");
        meta = match fs::metadata(&candidate) {
            Ok(m) if m.is_file() => m,
            _ => return not_found(),
        };
    }
    if !meta.is_file() {
        return not_found();
    }

    let real_file = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(_) => return not_found(),
    };
    if !real_file.starts_with(&real_ext_dir) {
        return forbidden();
    }

    let (mime, is_html) = mime_for_path(&real_file);
    let mut path_str = real_file.to_string_lossy().to_string();
    #[cfg(windows)]
    if let Some(stripped) = path_str.strip_prefix(r"\\?\") {
        path_str = stripped.to_string();
    }

    ResolvedStaticFile {
        status: 200,
        real_path: Some(path_str),
        content_type: mime.to_string(),
        is_html,
        size: meta.len(),
    }
}

/// Computes a deterministic mtime/size signature for an extensions directory in native Rust,
/// replacing synchronous JS `readdirSync` + `statSync` loops.
pub fn compute_extensions_dir_signature(dir: &Path) -> String {
    let rd = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return String::new(),
    };
    let mut parts = Vec::new();
    for entry in rd.flatten() {
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let manifest_path = entry.path().join("manifest.json");
        match fs::metadata(&manifest_path) {
            Ok(st) => {
                let mtime_ms = st
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                parts.push(format!("{name}:{mtime_ms}:{}", st.len()));
            }
            Err(_) => parts.push(format!("{name}:none")),
        }
    }
    parts.sort();
    parts.join("|")
}
