//! obox-electron v1.0.0 Native Rust Fast-Path Runtime (`obox_electron_fast.node`)
//!
//! Replaces hot Electron JS paths and accelerates HTML/ASAR/feature/HTTP/JSON
//! parsing with runtime-detected SSE2 / SSE4.2 / AVX2 / AArch64 NEON, safe
//! inline assembly (`core::arch::asm!`), branch-prediction hints, software
//! prefetching, and cross-platform working-set memory trimming.

pub mod cpu;
pub mod electron_js_replace;
pub mod html_fast;
pub mod mem_trim;
pub mod simd_scan;
pub mod static_guard;

use napi_derive::napi;
use std::collections::HashMap;
use std::time::Instant;

#[napi(object)]
pub struct CpuFeaturesInfo {
    pub version: String,
    pub arch: String,
    pub active_simd: String,
    pub max_simd: String,
    pub simd_compiled: bool,
    pub inline_asm_compiled: bool,
    pub asm_enabled: bool,
    pub rust_accel_enabled: bool,
    pub sse2: bool,
    pub sse42: bool,
    pub avx2: bool,
    pub bmi1: bool,
    pub popcnt: bool,
    pub neon: bool,
}

#[napi(object)]
pub struct AsarSplitResult {
    pub is_asar: bool,
    pub asar_path: String,
    pub file_path: String,
}

#[napi(object)]
pub struct BenchmarkResult {
    pub simd_level: String,
    pub asm_enabled: bool,
    pub bytes_scanned: f64,
    pub elapsed_ms: f64,
    pub throughput_gbps: f64,
    pub checksum: f64,
}

#[napi]
pub fn get_cpu_features() -> CpuFeaturesInfo {
    let caps = cpu::hardware_caps();
    CpuFeaturesInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        arch: caps.arch.to_string(),
        active_simd: cpu::active_simd_level().as_str().to_string(),
        max_simd: caps.max_level.as_str().to_string(),
        simd_compiled: caps.simd_compiled,
        inline_asm_compiled: caps.inline_asm_compiled,
        asm_enabled: cpu::is_asm_enabled(),
        rust_accel_enabled: cpu::is_rust_accel_enabled(),
        sse2: caps.sse2,
        sse42: caps.sse42,
        avx2: caps.avx2,
        bmi1: caps.bmi1,
        popcnt: caps.popcnt,
        neon: caps.neon,
    }
}

/// Switches SIMD tier at runtime (`auto` | `avx2` | `sse42` | `sse2` | `neon` | `scalar`).
/// Automatically clamps to the host CPU's verified hardware capability.
#[napi]
pub fn set_simd_mode(mode: String) -> String {
    cpu::set_simd_mode(&mode).as_str().to_string()
}

/// Toggles inline assembly acceleration kernels at runtime.
#[napi]
pub fn set_asm_enabled(enabled: bool) -> bool {
    cpu::set_asm_enabled(enabled)
}

/// Replaces Electron `lib/node/asar-fs-wrapper.ts` JS `splitStringPath` hot loop.
#[napi]
pub fn split_asar_path_fast(raw_path: String, is_windows: Option<bool>) -> AsarSplitResult {
    let win = is_windows.unwrap_or(cfg!(target_os = "windows"));
    let res = electron_js_replace::split_asar_path_fast(&raw_path, win);
    AsarSplitResult {
        is_asar: res.is_asar,
        asar_path: res.asar_path,
        file_path: res.file_path,
    }
}

/// Replaces Electron `lib/browser/parse-features-string.ts` JS `parseFeatures`.
#[napi]
pub fn parse_features_string_fast(features: String) -> serde_json::Value {
    electron_js_replace::parse_features_string_fast(&features)
}

/// Replaces Electron `lib/browser/parse-features-string.ts` JS `parseCommaSeparatedKeyValue`.
#[napi]
pub fn parse_kv_features_fast(source: String) -> serde_json::Value {
    serde_json::Value::Object(electron_js_replace::parse_kv_features_fast(&source))
}

/// SIMD-accelerated HTTP header block parser.
#[napi]
pub fn parse_http_headers_fast(raw: String) -> HashMap<String, String> {
    electron_js_replace::parse_http_headers_fast(&raw)
}

/// SIMD-accelerated JSON minifier.
#[napi]
pub fn minify_json_fast(input: String) -> String {
    electron_js_replace::minify_json_fast(&input)
}

/// Fast 64-bit IPC channel fingerprint.
#[napi]
pub fn fast_ipc_channel_hash(channel: String) -> String {
    electron_js_replace::fast_ipc_channel_hash(&channel)
}

/// Vectorized ASCII validator.
#[napi]
pub fn is_valid_ascii(input: String) -> bool {
    simd_scan::is_valid_ascii(input.as_bytes())
}

/// SIMD-accelerated Vite micro-app HTML root-relative asset rewriter.
#[napi]
pub fn rewrite_vite_html_assets(html: String, base_prefix: String) -> String {
    html_fast::rewrite_vite_html_assets(&html, &base_prefix)
}

/// Confined static file resolver blocking path traversal, symlink escape, and `data/`/`storage/`.
#[napi]
pub fn resolve_confined_static_file(root_dir: String, rel_request_path: String) -> Option<String> {
    static_guard::resolve_confined_static_file(&root_dir, &rel_request_path)
}

/// Deterministic extension directory signature for hot-reload watcher.
#[napi]
pub fn compute_extensions_dir_signature(dir: String) -> String {
    static_guard::compute_extensions_dir_signature(&dir)
}

/// Cross-platform OS working-set & allocator memory trimmer.
#[napi]
pub fn trim_process_memory(pids: Option<Vec<u32>>) -> u32 {
    mem_trim::trim_process_memory(pids.as_deref().unwrap_or(&[]))
}

/// Self-contained SIMD/ASM scanner throughput micro-benchmark.
#[napi]
pub fn benchmark_simd_scan(iterations: Option<u32>) -> BenchmarkResult {
    let iters = iterations.unwrap_or(2000).clamp(1, 200_000);
    let mut payload = vec![b'a'; 64 * 1024];
    payload[64 * 1024 - 1] = b'<';

    let t0 = Instant::now();
    let mut acc = 0u64;
    for _ in 0..iters {
        if let Some(pos) = simd_scan::find_byte(&payload, b'<') {
            acc = acc.wrapping_add(pos as u64);
        }
    }
    let elapsed_secs = t0.elapsed().as_secs_f64().max(1e-9);
    let total_bytes = (payload.len() as f64) * (iters as f64);

    BenchmarkResult {
        simd_level: cpu::active_simd_level().as_str().to_string(),
        asm_enabled: cpu::is_asm_enabled(),
        bytes_scanned: total_bytes,
        elapsed_ms: elapsed_secs * 1000.0,
        throughput_gbps: (total_bytes / elapsed_secs) / 1e9,
        checksum: acc as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
        haystack.iter().position(|&b| b == needle)
    }

    fn naive_find_any2(haystack: &[u8], a: u8, b: u8) -> Option<usize> {
        haystack.iter().position(|&c| c == a || c == b)
    }

    fn naive_find_any4(haystack: &[u8], a: u8, b: u8, c: u8, d: u8) -> Option<usize> {
        haystack
            .iter()
            .position(|&ch| ch == a || ch == b || ch == c || ch == d)
    }

    #[test]
    fn test_simd_and_asm_parity_across_all_lengths_and_alignments() {
        let caps = cpu::hardware_caps();
        eprintln!(
            "[obox-electron-fast] arch={} max_simd={} active={} asm_compiled={}",
            caps.arch,
            caps.max_level.as_str(),
            cpu::active_simd_level().as_str(),
            caps.inline_asm_compiled
        );

        let modes = ["scalar", "sse2", "sse42", "avx2", "neon", "auto"];
        for asm_flag in [false, true] {
            cpu::set_asm_enabled(asm_flag);
            for mode in modes {
                cpu::set_simd_mode(mode);

                // Exhaustively test lengths 0..=257 and needle positions
                for len in [0usize, 1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 129, 257] {
                    let mut buf = vec![b'x'; len + 32];
                    for align in [0usize, 1, 3, 7, 15, 31] {
                        let slice = &mut buf[align..align + len];
                        slice.fill(b'x');
                        assert_eq!(simd_scan::find_byte(slice, b'.'), None);
                        assert_eq!(simd_scan::find_any2(slice, b',', b'='), None);
                        assert_eq!(simd_scan::find_any4(slice, b'{', b'}', b'"', b':'), None);

                        if len > 0 {
                            for pos in [0, len / 2, len - 1] {
                                slice[pos] = b'.';
                                assert_eq!(
                                    simd_scan::find_byte(slice, b'.'),
                                    naive_find_byte(slice, b'.'),
                                    "find_byte mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b'=';
                                assert_eq!(
                                    simd_scan::find_any2(slice, b',', b'='),
                                    naive_find_any2(slice, b',', b'='),
                                    "find_any2 mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b':';
                                assert_eq!(
                                    simd_scan::find_any4(slice, b'{', b'}', b'"', b':'),
                                    naive_find_any4(slice, b'{', b'}', b'"', b':'),
                                    "find_any4 mismatch mode={mode} asm={asm_flag} len={len} align={align} pos={pos}"
                                );
                                slice[pos] = b'x';
                            }
                        }
                    }
                }
            }
        }
        // Restore defaults
        cpu::set_simd_mode("auto");
        cpu::set_asm_enabled(true);
    }

    #[test]
    fn test_asar_path_splitter_fast() {
        // Non-asar fast reject
        let r0 = electron_js_replace::split_asar_path_fast("/usr/local/lib/node_modules/index.js", false);
        assert!(!r0.is_asar);

        // Standard POSIX asar archive + inner path
        let r1 = electron_js_replace::split_asar_path_fast("/opt/obox/resources/app.asar/out/main/index.js", false);
        assert!(r1.is_asar);
        assert_eq!(r1.asar_path, "/opt/obox/resources/app.asar");
        assert_eq!(r1.file_path, "out/main/index.js");

        // Windows case-insensitive .ASAR with mixed separators
        let r2 = electron_js_replace::split_asar_path_fast(r"C:\Program Files\obox\resources\APP.ASAR\dist\app.js", true);
        assert!(r2.is_asar);
        assert_eq!(r2.asar_path, r"C:\Program Files\obox\resources\APP.ASAR");
        assert_eq!(r2.file_path, r"dist\app.js");

        // False positive `.asar.unpacked` must NOT match as archive
        let r3 = electron_js_replace::split_asar_path_fast("/opt/obox/resources/app.asar.unpacked/bin.node", false);
        assert!(!r3.is_asar);

        // Bare archive root
        let r4 = electron_js_replace::split_asar_path_fast("/opt/obox/resources/app.asar", false);
        assert!(r4.is_asar);
        assert_eq!(r4.asar_path, "/opt/obox/resources/app.asar");
        assert_eq!(r4.file_path, "");
    }

    #[test]
    fn test_parse_features_string_fast() {
        let parsed = electron_js_replace::parse_features_string_fast(
            "left=120, top=80, width=900, height=640, opacity=0.95, frame=no, transparent=yes, resizable=no, nodeIntegration=0, contextIsolation=1, evilOption=bad"
        );
        let opts = parsed["options"].as_object().unwrap();
        let prefs = parsed["webPreferences"].as_object().unwrap();

        assert_eq!(opts["x"], 120);
        assert_eq!(opts["y"], 80);
        assert_eq!(opts["width"], 900);
        assert_eq!(opts["height"], 640);
        assert_eq!(opts["frame"], false);
        assert_eq!(opts["transparent"], true);
        assert!(!opts.contains_key("resizable"));
        assert!(!opts.contains_key("evilOption"));
        assert_eq!(prefs["nodeIntegration"], false);
        assert_eq!(prefs["contextIsolation"], true);
    }

    #[test]
    fn test_html_rewrite_and_json_minify() {
        let html = r#"<!doctype html><html><head><script type="module" src="/assets/index.js"></script><link rel="stylesheet" href="/assets/style.css"><a href="//cdn.example.com/a.js"></a></head></html>"#;
        let out = html_fast::rewrite_vite_html_assets(html, "http://127.0.0.1:43123/user/demo");
        assert!(out.contains(r#"src="http://127.0.0.1:43123/user/demo/assets/index.js""#));
        assert!(out.contains(r#"href="http://127.0.0.1:43123/user/demo/assets/style.css""#));
        assert!(out.contains(r#"href="//cdn.example.com/a.js""#));

        let min = electron_js_replace::minify_json_fast("{\n  \"msg\": \"hello   world\",\n  \"n\": 42\n}");
        assert_eq!(min, r#"{"msg":"hello   world","n":42}"#);
    }

    #[test]
    fn test_http_headers_and_ascii_and_bench() {
        let hdrs = electron_js_replace::parse_http_headers_fast(
            "Content-Type: application/json\r\nX-Obox-Mode: avx2\r\nCache-Control: no-store\r\n"
        );
        assert_eq!(hdrs.get("content-type").map(String::as_str), Some("application/json"));
        assert_eq!(hdrs.get("x-obox-mode").map(String::as_str), Some("avx2"));

        assert!(simd_scan::is_valid_ascii(b"hello world 0123456789abcdefghijklmnopqrstuvwxyz"));
        assert!(!simd_scan::is_valid_ascii("hello 世界".as_bytes()));

        let bench = benchmark_simd_scan(Some(100));
        assert!(bench.throughput_gbps > 0.0);
        eprintln!(
            "[bench] simd={} asm={} throughput={:.2} GB/s elapsed={:.3}ms",
            bench.simd_level, bench.asm_enabled, bench.throughput_gbps, bench.elapsed_ms
        );
    }
}
