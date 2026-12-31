//! High-speed confined static file resolution & extension directory signature
//! hashing for Electron's loopback micro-app asset server.

use crate::cpu::{likely, unlikely};
use crate::simd_scan::find_any2;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const BLOCKED_TOP_DIRS: [&str; 2] = ["data", "storage"];

/// Strips Windows extended-length path prefix (`\\?\`) for consistent comparisons.
fn strip_win_verbatim(p: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

/// Resolves `rel_request_path` strictly inside `root_dir`, rejecting path
/// traversal (`..`), NUL bytes, symlink escapes, and private `data/` / `storage/`.
pub fn resolve_confined_static_file(root_dir: &str, rel_request_path: &str) -> Option<String> {
    if unlikely(root_dir.is_empty() || rel_request_path.is_empty()) {
        return None;
    }
    // SIMD check for NUL or backslash injection
    if unlikely(find_any2(rel_request_path.as_bytes(), b'\0', b'\\').is_some()) {
        if rel_request_path.as_bytes().contains(&b'\0') {
            return None;
        }
    }

    let cleaned = rel_request_path
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string();
    if unlikely(cleaned.is_empty()) {
        return None;
    }

    let mut rel = PathBuf::new();
    let mut first_seg: Option<String> = None;
    for comp in Path::new(&cleaned).components() {
        match comp {
            Component::Normal(os_seg) => {
                let seg = os_seg.to_str()?;
                if first_seg.is_none() {
                    let lower = seg.to_ascii_lowercase();
                    if unlikely(BLOCKED_TOP_DIRS.contains(&lower.as_str())) {
                        return None;
                    }
                    first_seg = Some(lower);
                }
                rel.push(seg);
            }
            Component::CurDir => continue,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    if unlikely(rel.as_os_str().is_empty()) {
        return None;
    }

    let canonical_root = strip_win_verbatim(&fs::canonicalize(root_dir).ok()?);
    let candidate = canonical_root.join(&rel);
    let canonical_target = strip_win_verbatim(&fs::canonicalize(&candidate).ok()?);

    if unlikely(!canonical_target.starts_with(&canonical_root)) {
        return None;
    }
    let meta = fs::metadata(&canonical_target).ok()?;
    if likely(meta.is_file()) {
        Some(canonical_target.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Computes a deterministic directory signature for extension hot-reload watching.
pub fn compute_extensions_dir_signature(dir: &str) -> String {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return String::new(),
    };

    let mut parts: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let manifest_path = entry.path().join("manifest.json");
        match fs::metadata(&manifest_path) {
            Ok(meta) => {
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                parts.push(format!("{}:{}:{}", name, mtime_ms, meta.len()));
            }
            Err(_) => {
                parts.push(format!("{}:none", name));
            }
        }
    }

    parts.sort_unstable();
    parts.join("|")
}
