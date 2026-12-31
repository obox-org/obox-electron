# obox-electron `v1.0.0`

**Direct-source optimized Electron (`v45.8.3`) fork** powered by an integrated **Rust + SSE2/SSE4.2/AVX2/NEON + Inline Assembly + Branch-Predicted** native engine (`obox-rust`), built specifically for [obox](https://github.com/obox-org/obox).

No external patch packages — this repository **is** the Electron source tree with direct in-tree C++, GN, JS/TS, and Rust optimizations.

## Core Optimizations

1. **Direct Electron Source Modifications (Zero Patch Package Layer)**:
   - **C++ ASAR & FS Acceleration (`shell/common/asar/asar_util.cc`)**: Replaced node-allocated `std::map` directory cache with Abseil SwissTable (`absl::flat_hash_map`, SSE2/NEON SIMD control-byte probing) and C++20 `[[likely]]`/`[[unlikely]]` branch prediction hints.
   - **Parsing & Rendering Acceleration (`shell/browser/feature_list.cc`, `shell/app/electron_main_delegate.cc`, `shell/renderer/electron_renderer_client.cc`)**: Enables `SkiaGraphite`, `CanvasOopRasterization`, `ZeroCopyTabCapture`, `V8VmFuture`, `--concurrent-sparkplug`, `--concurrent-recompilation`, `--lazy-feedback-allocation`, `--flush-bytecode`, and disables unused browser subsystems (`BackForwardCache`, `Translate`, `MediaRouter`, `OptimizationHints`).
   - **GN Build Profile (`build/args/obox_common.gn`, `build/args/release.gn`)**: Enables Chromium Rust decoders (`enable_rust`, `enable_rust_png`, `enable_rust_json`), ThinLTO, V8 pointer compression, Skia Graphite, and strips PDF/printing/Widevine/SafeBrowsing bloat.

2. **Electron JS Runtime Replaced with Rust (`lib/` + `obox-rust/`)**:
   - `lib/common/obox-rust-bridge.ts` — Lazy N-API bridge attaching `process.oboxFast`.
   - `lib/node/asar-fs-wrapper.ts` — Replaces JS RegExp `/\.asar/i` executed on every `fs.*` syscall with SIMD/ASM `splitAsarPathFast` zero-allocation fast rejection.
   - `lib/browser/parse-features-string.ts` — Replaces JS `.split(',').map(...)` in `parseFeatures` & `parseCommaSeparatedKeyValue` with single-pass Rust SIMD `parseFeaturesStringFast`.
   - `lib/browser/init.ts` — Early main-process bootstrap of `process.oboxFast`.
   - Additional native fast paths: `rewriteViteHtmlAssets`, `resolveConfinedStaticFile`, `computeExtensionsDirSignature`, `parseHttpHeadersFast`, `minifyJsonFast`, `fastIpcChannelHash`, and cross-platform `trimProcessMemory` (`SetProcessWorkingSetSizeEx` / `malloc_trim` / `malloc_zone_pressure_relief`).

3. **Runtime-Detected SIMD + Safe Inline Assembly + Universal Fallback (`obox-rust/`)**:
   - **x86_64**: Runtime CPUID detection (`avx2` → `sse4.2` → `sse2` → `scalar-swar`) + `core::arch::asm!` AVX2 32B/iter (`vpcmpeqb` + `vpmovmskb` + `vzeroupper`) & SSE2 16B/iter loops + `_mm_prefetch` L1 prefetching.
   - **AArch64 (Apple Silicon / Linux ARM64 / Windows ARM64)**: Runtime NEON detection + `core::arch::asm!` NEON 16B/iter (`cmeq` + `umaxv` + `umov`) & `prfm pldl1keep` prefetching.
   - **Universal Fallback**: 64-bit SWAR (8B/iter word-at-a-time) works on every architecture.
   - **Branch Prediction & Cache Alignment**: Stable `#[cold]` `likely()`/`unlikely()` hints + `#[repr(align(64))]` cache-line aligned atomic dispatch state.
   - **Compile-Time & Runtime Switches**:
     - Cargo features: `--features simd,inline-asm` (default) or `--no-default-features` (pure scalar).
     - Env switches: `OBOX_RUST_ACCEL=0|1`, `OBOX_SIMD_MODE=auto|avx2|sse42|sse2|neon|scalar`, `OBOX_ASM_ACCEL=0|1`.

## Using Prebuilt `obox-electron` `v1.0.0`

```bash
export ELECTRON_MIRROR="https://github.com/obox-org/obox-electron/releases/download/"
export ELECTRON_CUSTOM_DIR="v1.0.0"
npm install electron@45.8.3
```

Or in `electron-builder.yml`:

```yaml
electronVersion: '45.8.3'
electronDownload:
  mirror: https://github.com/obox-org/obox-electron/releases/download/
  customDir: v1.0.0
```
