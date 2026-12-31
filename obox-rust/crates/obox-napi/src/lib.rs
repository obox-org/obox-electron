//! obox-electron-fast v1.0.0 — N-API wrapper over `obox-core`.

use napi::bindgen_prelude::{Buffer, Int32Array};
use napi_derive::napi;
use obox_core::{cpu, electron_js_replace, html_fast, macos_opt, mem_trim, simd_scan, static_guard};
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

#[napi]
pub fn set_simd_mode(mode: String) -> String {
    cpu::set_simd_mode(&mode).as_str().to_string()
}

#[napi]
pub fn set_asm_enabled(enabled: bool) -> bool {
    cpu::set_asm_enabled(enabled)
}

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

#[napi]
pub fn find_asar_prefix_offset_buf(path_buf: Buffer, is_windows: Option<bool>) -> i32 {
    let win = is_windows.unwrap_or(cfg!(target_os = "windows"));
    electron_js_replace::find_asar_prefix_offset_bytes(&path_buf, win)
}

#[napi]
pub fn find_asar_offsets_batch(joined_buf: Buffer, is_windows: Option<bool>) -> Int32Array {
    let win = is_windows.unwrap_or(cfg!(target_os = "windows"));
    Int32Array::new(electron_js_replace::find_asar_offsets_batch_bytes(&joined_buf, win))
}

#[napi(object)]
pub struct MacOsHardwareProfileInfo {
    pub is_macos: bool,
    pub is_apple_silicon: bool,
    pub cache_line_bytes: u32,
    pub page_size_bytes: u32,
    pub p_core_count: u32,
    pub e_core_count: u32,
    pub recommended_raster_threads: u32,
}

#[napi]
pub fn get_macos_hardware_profile() -> MacOsHardwareProfileInfo {
    let p = macos_opt::hardware_profile();
    MacOsHardwareProfileInfo {
        is_macos: p.is_macos,
        is_apple_silicon: p.is_apple_silicon,
        cache_line_bytes: p.cache_line_bytes,
        page_size_bytes: p.page_size_bytes,
        p_core_count: p.p_core_count,
        e_core_count: p.e_core_count,
        recommended_raster_threads: p.recommended_raster_threads,
    }
}

#[napi]
pub fn promote_pcore_qos() -> bool {
    macos_opt::set_qos_user_interactive()
}

#[napi]
pub fn parse_features_string_fast(features: String) -> serde_json::Value {
    electron_js_replace::parse_features_string_fast(&features)
}

#[napi]
pub fn parse_kv_features_fast(source: String) -> serde_json::Value {
    serde_json::Value::Object(electron_js_replace::parse_kv_features_fast(&source))
}

#[napi]
pub fn parse_http_headers_fast(raw: String) -> HashMap<String, String> {
    electron_js_replace::parse_http_headers_fast(&raw)
}

#[napi]
pub fn minify_json_fast(input: String) -> String {
    electron_js_replace::minify_json_fast(&input)
}

#[napi]
pub fn minify_json_buffer(input: Buffer) -> Buffer {
    Buffer::from(electron_js_replace::minify_json_bytes(&input))
}

#[napi]
pub fn fast_ipc_channel_hash(channel: String) -> String {
    electron_js_replace::fast_ipc_channel_hash(&channel)
}

#[napi]
pub fn is_valid_ascii(input: String) -> bool {
    simd_scan::is_valid_ascii(input.as_bytes())
}

#[napi]
pub fn is_valid_ascii_buffer(input: Buffer) -> bool {
    simd_scan::is_valid_ascii(&input)
}

#[napi]
pub fn rewrite_vite_html_assets(html: String, base_prefix: String) -> String {
    html_fast::rewrite_vite_html_assets(&html, &base_prefix)
}

#[napi]
pub fn rewrite_vite_html_buffer(html: Buffer, base_prefix: String) -> Buffer {
    Buffer::from(html_fast::rewrite_vite_html_bytes(&html, &base_prefix))
}

#[napi]
pub fn resolve_confined_static_file(root_dir: String, rel_request_path: String) -> Option<String> {
    static_guard::resolve_confined_static_file(&root_dir, &rel_request_path)
}

#[napi]
pub fn compute_extensions_dir_signature(dir: String) -> String {
    static_guard::compute_extensions_dir_signature(&dir)
}

#[napi]
pub fn trim_process_memory(pids: Option<Vec<u32>>) -> u32 {
    mem_trim::trim_process_memory(pids.as_deref().unwrap_or(&[]))
}

#[napi]
pub fn benchmark_simd_scan(iterations: Option<u32>) -> BenchmarkResult {
    let iters = iterations.unwrap_or(4000).clamp(1, 200_000);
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
