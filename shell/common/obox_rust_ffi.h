// Copyright (c) 2026 obox-org.
// Direct C-ABI bridge between Electron C++ (`shell/`) and Rust `obox-core`
// (`libobox_core.a` / `obox_core.lib`) providing runtime-detected AVX2/SSE2/NEON
// + 4x-unrolled inline assembly + branch-predicted hot paths with safe C++ fallback.

#ifndef ELECTRON_SHELL_COMMON_OBOX_RUST_FFI_H_
#define ELECTRON_SHELL_COMMON_OBOX_RUST_FFI_H_

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Active SIMD tier values returned by `obox_rust_active_simd_level()`:
//   0 = scalar-swar, 1 = sse2, 2 = sse4.2, 3 = avx2, 4 = neon
uint8_t obox_rust_active_simd_level(void);
uint8_t obox_rust_set_simd_mode(uint8_t level);
bool obox_rust_set_asm_enabled(bool enabled);

// Vectorized byte scanner (-1 if not found).
int64_t obox_rust_find_byte(const uint8_t* data, size_t len, uint8_t needle);

// Vectorized ASCII validator.
bool obox_rust_is_valid_ascii(const uint8_t* data, size_t len);

// High-speed 64-bit word-at-a-time hash.
uint64_t obox_rust_fast_hash64(const uint8_t* data, size_t len);

// Direct Rust SIMD/ASM replacement for Pass 1 of `asar::FindArchivePrefixLength`:
//   -1 = kNotInArchive (guaranteed no `.asar` archive boundary)
//   -2 = kNeedsNormalization (contains `.asar` candidate plus `.` / `..` / `//`)
//  >=0 = candidate `.asar` prefix end byte offset
int32_t obox_rust_scan_asar_lexical(const uint8_t* data,
                                    size_t len,
                                    bool is_windows,
                                    bool require_normalized);

// Cross-platform OS working-set & allocator memory trimmer.
uint32_t obox_rust_trim_process_memory(const uint32_t* pids, size_t count);

// Promotes calling thread to Apple Silicon P-Core QoS on macOS (no-op elsewhere).
bool obox_rust_macos_promote_pcore_qos(void);

#ifdef __cplusplus
}  // extern "C"
#endif

#endif  // ELECTRON_SHELL_COMMON_OBOX_RUST_FFI_H_
