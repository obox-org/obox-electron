# obox-electron `v1.0.0`

**Direct-source optimized Electron (`v45.8.3`) fork** powered by an integrated **Rust + SSE2/SSE4.2/AVX2/NEON + 4x-Unrolled Inline Assembly + C-ABI FFI + Branch-Predicted** native engine (`obox-rust`), built specifically for [obox](https://github.com/obox-org/obox).

No external patch packages — this repository **is** the Electron source tree with direct in-tree C++, GN, JS/TS, and Rust optimizations.

> **Real Hardware Benchmarks**: See [**`BENCHMARKS.md`**](./BENCHMARKS.md) and raw CI JSON artifacts in [`benchmarks/`](./benchmarks/) for empirical measurements across Linux x64 (`Intel Xeon 8573C`), Windows x64 (`AMD EPYC 9V45`), and Linux ARM64 (`AArch64`).

## Highlights (Empirically Verified)

- **C++ (`-O3`) → Rust C-ABI (`libobox_core.a`)**: **6.14x** (x64) / **6.50x** (ARM64) faster ASAR Pass 1 (`5M` paths); **1.88x** (x64, `82.35 GB/s`) / **14.12x** (ARM64, `41.37 GB/s`) faster `256 MB` raw scan.
- **4x-Unrolled SIMD + Inline Assembly (`64 KB` scan)**:
  - **x86_64 AVX2 128B/iter ASM**: **`77.87 GB/s`** (`Xeon 8573C`, **67.7x** vs JS) / **`171.01 GB/s`** (`EPYC 9V45`, **60.6x** vs JS).
  - **ARM64 NEON 64B/iter ASM (`ldp`+`prfm`+`cmeq`+`orr`+`umaxv`)**: **`40.38 GB/s`** (**25.6x** vs JS, **2.04x** vs NEON intrinsics).
- **Electron JS & Host Workloads**: **33x–37x** faster ASCII validation, **2.63x–4.44x** faster JSON minification, **2.09x–2.65x** faster Vite HTML rewrite, **1.30x–1.41x** faster ASAR `Int32Array` batch scan, **1.12x–1.43x** faster `parseFeatures`.
- **Memory Footprint Reduction**: **15x–89x** lower V8 heap delta (`6.24 MB → 0.07 MB` on x64, `5.14 MB → 0.07 MB` on ARM64) + immediate OS working-set reclamation via `trimProcessMemory()` (`136.89 MB` trimmed on Windows, `2.65 MB` on Linux ARM64, `malloc_zone_pressure_relief` on macOS).

## Core Architecture

1. **Direct Electron C++ & GN Source Modifications (Zero Patch Layer)**:
   - **`shell/common/asar/asar_util.cc` + `shell/common/obox_rust_ffi.h`**: Links `libobox_core.a` directly via C-ABI (`obox_rust_scan_asar_lexical`) under `#if defined(OBOX_USE_RUST_CORE)`, replaces `std::map` `DirectoryCache` with Abseil SwissTable (`absl::flat_hash_map`), and adds C++20 `[[likely]]`/`[[unlikely]]`.
   - **Parsing, Rendering & macOS Metal/UMA (`shell/browser/feature_list.cc`, `shell/app/electron_main_delegate.cc`, `shell/renderer/electron_renderer_client.cc`)**: Enables `SkiaGraphite`, `CanvasOopRasterization`, `ZeroCopyTabCapture`, `V8VmFuture`, `--use-angle=metal` + `--enable-metal` (macOS UMA zero-copy `IOSurface`), `--concurrent-sparkplug`, `--concurrent-recompilation`, `--lazy-feedback-allocation`, `--flush-bytecode`, and disables unused browser subsystems.
   - **GN Build Profile (`build/args/obox_common.gn`, `build/args/release.gn`)**: Enables Chromium Rust decoders (`enable_rust`, `enable_rust_png`, `enable_rust_json`), ThinLTO, V8 pointer compression, Skia Graphite, macOS `skia_use_metal`, and strips PDF/printing/Widevine/SafeBrowsing bloat.
2. **2-Crate Rust Engine (`obox-rust/`)**:
   - `obox-rust/crates/obox-core` (`staticlib` + `rlib`): Zero N-API deps for direct Electron C++ linking. Runtime CPUID/feature detection (`avx2` → `sse4.2` → `sse2` → `neon` → 64-bit `scalar-swar`), 4x-unrolled AVX2 (`128B/iter`), SSE2 (`64B/iter`), and AArch64 NEON (`64B/iter` `ldp`+`prfm`) inline assembly, stable `#[cold]` branch prediction, `128B` Apple Silicon / `64B` x86 cache-line alignment, and macOS P-Core QoS + `sysctl` topology (`macos_opt.rs`).
   - `obox-rust/crates/obox-napi` (`cdylib`): Thin zero-copy N-API wrapper (`Buffer` & `Int32Array`) producing `obox_electron_fast.<platform>-<arch>.node`.
3. **Compile-Time & Runtime Safety Switches (All Platforms Supported)**:
   - Cargo features: `--features simd,inline-asm` (default) or `--no-default-features` (universal 64-bit SWAR scalar fallback).
   - Runtime env switches: `OBOX_RUST_ACCEL=0|1`, `OBOX_SIMD_MODE=auto|avx2|sse42|sse2|neon|scalar`, `OBOX_ASM_ACCEL=0|1`.

## Direct Drop-In Usage (`package.json` — Zero Patches)

Reference `obox-electron` `v1.0.0` directly in `package.json` (no patch scripts or manual mirror env vars required):

```json
{
  "devDependencies": {
    "electron": "https://github.com/obox-org/obox-electron/releases/download/v1.0.0/obox-electron-1.0.0.tgz"
  }
}
```

Then run `npm install` — `obox-electron` automatically downloads and SHA-256 verifies the matching prebuilt binary for your OS/CPU (`win32`/`darwin`/`linux` × `x64`/`arm64`) directly from `obox-org/obox-electron` `v1.0.0`.

Or in `electron-builder.yml`:

```yaml
electronVersion: '45.8.3'
electronDownload:
  mirror: https://github.com/obox-org/obox-electron/releases/download/
  customDir: v1.0.0
```
