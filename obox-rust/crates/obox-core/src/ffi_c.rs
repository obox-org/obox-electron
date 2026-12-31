//! Zero-overhead C-ABI (`extern "C"`) FFI layer linked directly into Electron's
//! C++ `shell/` targets (`shell/common/obox_rust_ffi.h`, `shell/common/asar/asar_util.cc`,
//! `shell/browser/electron_browser_main_parts.cc`).

use crate::cpu::{self, unlikely};
use crate::{electron_js_replace, mem_trim, simd_scan};
use std::slice;

/// Returns active SIMD tier enum: 0=scalar-swar, 1=sse2, 2=sse4.2, 3=avx2, 4=neon.
#[no_mangle]
pub extern "C" fn obox_rust_active_simd_level() -> u8 {
    cpu::active_simd_level() as u8
}

/// Switches SIMD tier at runtime from C++ (0=scalar, 1=sse2, 2=sse4.2, 3=avx2, 4=neon, 255=auto).
#[no_mangle]
pub extern "C" fn obox_rust_set_simd_mode(level: u8) -> u8 {
    let name = match level {
        0 => "scalar",
        1 => "sse2",
        2 => "sse42",
        3 => "avx2",
        4 => "neon",
        _ => "auto",
    };
    cpu::set_simd_mode(name) as u8
}

/// Toggles inline assembly kernels at runtime from C++.
#[no_mangle]
pub extern "C" fn obox_rust_set_asm_enabled(enabled: bool) -> bool {
    cpu::set_asm_enabled(enabled)
}

/// SIMD/ASM byte scanner callable directly from Electron C++ (`-1` if not found).
#[no_mangle]
pub unsafe extern "C" fn obox_rust_find_byte(
    data: *const u8,
    len: usize,
    needle: u8,
) -> i64 {
    if unlikely(data.is_null() || len == 0) {
        return -1;
    }
    let slice = slice::from_raw_parts(data, len);
    match simd_scan::find_byte(slice, needle) {
        Some(pos) => pos as i64,
        None => -1,
    }
}

/// Vectorized ASCII check callable directly from Electron C++.
#[no_mangle]
pub unsafe extern "C" fn obox_rust_is_valid_ascii(data: *const u8, len: usize) -> bool {
    if unlikely(data.is_null() || len == 0) {
        return true;
    }
    simd_scan::is_valid_ascii(slice::from_raw_parts(data, len))
}

/// High-speed 64-bit word-at-a-time hash callable directly from Electron C++.
#[no_mangle]
pub unsafe extern "C" fn obox_rust_fast_hash64(data: *const u8, len: usize) -> u64 {
    if unlikely(data.is_null() || len == 0) {
        return 0;
    }
    simd_scan::fast_hash64(slice::from_raw_parts(data, len))
}

/// Direct C++ fast-path replacement for Pass 1 of Electron's
/// `asar::FindArchivePrefixLength` in `shell/common/asar/asar_util.cc`.
///
/// Return values:
/// - `-1` (`kNotInArchive`): guaranteed NO valid `.asar` archive boundary in path (SIMD fast reject)
/// - `-2` (`kNeedsNormalization`): path has `.asar` candidate AND contains `.`, `..`, or empty `//` segment
/// - `>= 0`: byte length of the deepest valid `.asar` candidate prefix (ready for `IsArchivePrefix`)
#[no_mangle]
pub unsafe extern "C" fn obox_rust_scan_asar_lexical(
    data: *const u8,
    len: usize,
    is_windows: bool,
    require_normalized: bool,
) -> i32 {
    if unlikely(data.is_null() || len < 5) {
        return -1;
    }
    let bytes = slice::from_raw_parts(data, len);
    let prefix_len = electron_js_replace::find_asar_prefix_offset_bytes(bytes, is_windows);
    if prefix_len < 0 {
        return -1;
    }
    if require_normalized {
        // Check for `.` / `..` / empty `//` components only on the rare paths that contain `.asar`!
        let mut i = 0usize;
        let mut seg_start = 0usize;
        while i <= len {
            let at_sep = if i == len {
                true
            } else if is_windows {
                bytes[i] == b'/' || bytes[i] == b'\\'
            } else {
                bytes[i] == b'/'
            };
            if at_sep {
                let seg = &bytes[seg_start..i];
                if (seg.is_empty() && seg_start != 0 && i != len)
                    || seg == b"."
                    || seg == b".."
                {
                    return -2;
                }
                seg_start = i + 1;
            }
            i += 1;
        }
    }
    prefix_len
}

/// Cross-platform OS working-set & allocator memory trimmer callable directly from
/// Electron C++ browser process (`shell/browser/electron_browser_main_parts.cc`).
#[no_mangle]
pub unsafe extern "C" fn obox_rust_trim_process_memory(
    pids: *const u32,
    count: usize,
) -> u32 {
    if pids.is_null() || count == 0 {
        return mem_trim::trim_process_memory(&[]);
    }
    mem_trim::trim_process_memory(slice::from_raw_parts(pids, count))
}

/// Promotes calling thread to Apple Silicon P-Core interactive QoS on macOS (no-op elsewhere).
#[no_mangle]
pub extern "C" fn obox_rust_macos_promote_pcore_qos() -> bool {
    crate::macos_opt::set_qos_user_interactive()
}
