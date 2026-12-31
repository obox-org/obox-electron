# obox-electron

Custom, source-patched **Electron** distribution engineered specifically for **[obox](https://github.com/obox-org/obox)** (upstream base: **Electron v45.8.3 / Chromium 156.0.8078.159 / Node v24.24.0**).

## Vendored Electron Source (`electron/`)

This repository directly vendors the **Electron v45.8.3** source tree under `electron/` with all obox parsing acceleration, Skia Graphite/OOP-R rendering acceleration, low-memory pruning C++ patches, and `electron/build/args/obox_common.gn` pre-applied. `scripts/build_electron.py --mode source` and `.github/workflows/build-custom-electron.yml` compile directly from this in-repo `electron/` source tree.

## Key Optimizations

### 1. Parsing Acceleration (解析优化)
- **V8 Concurrent Baseline & Tiering**: Enables `--concurrent-sparkplug`, `--concurrent-recompilation`, and `--lazy-feedback-allocation` in renderer processes (`004-renderer-v8-parse-accel.patch`).
- **Blink Script & Resource Pre-Parsing**: Enables `PrecompileInlineScripts` and `ParallelDownloading` while disabling wasted cold-start UKM compile hints (`produce_v8_compile_hints = false`).
- **Chromium Rust Parsers**: Enables `enable_rust = true`, `enable_rust_json = true`, `enable_rust_png = true` in `gn/obox_common.gn`.
- **Automatic Cold Bytecode Reclamation**: Enables `--flush-bytecode --flush-baseline-code` so dormant extension scripts release bytecode memory automatically.

### 2. Rendering Acceleration (渲染加速)
- **Skia Graphite & OOP-R**: Enables `skia_enable_graphite = true`, `skia_use_dawn = true`, `UseSkiaRenderer`, `SkiaGraphite`, and `CanvasOopRasterization`.
- **Zero-Copy GPU Rasterization**: Injects `--enable-zero-copy`, `--enable-gpu-rasterization` (when GPU is active), and `--num-raster-threads=4` at earliest `PreSandboxStartup` (`003-main-delegate-startup-render.patch`).
- **Subsystems Pruned for Lower Compositor & RAM Overhead**: Disables `BackForwardCache`, `Translate`, `OptimizationHints`, `MediaRouter`, `AutofillServerCommunication`, `PaintHolding`, PDFium, PrintPreview, SafeBrowsing, Spellcheck, and Speech services (`gn/obox_common.gn` & `002-feature-list-parse-render-accel.patch`).

### 3. Rust Fast-Path Native Core (`rust/obox-electron-fast`)
Replaces hot JS utility loops with zero-regex, low-allocation Rust N-API primitives bundled directly inside the distribution:
- `rewriteViteHtmlAssets` / `injectIntoHtmlHead` — single-pass byte scanner replacing regex HTML rewriting.
- `resolveConfinedStaticFile` — canonical path confinement + symlink escape blocking + `data/`/`storage/` denylist + MIME resolution.
- `computeExtensionsDirSignature` — native extension directory mtime/size signature hashing.
- `fuzzyRankStrings` — fast subsequence ranker for command palettes and quick launchers.
- `trimProcessMemory` — cross-platform OS memory reclamation (Windows `SetProcessWorkingSetSize` + `HeapCompact`, Linux `malloc_trim(0)`, macOS `malloc_zone_pressure_relief`).

## Usage

### Verify All Patches Against Real Upstream Electron
```bash
python3 scripts/verify_repo.py
```

### Apply Patches to an Existing Electron Checkout
```bash
python3 scripts/patch_electron.py apply --src /path/to/chromium/src
```

### Full Source Build (Plan B)
> Requires `depot_tools`, Rust stable toolchain, Python 3.11+, and >= 120 GB free disk space.
```bash
python3 scripts/build_electron.py \
  --workspace ~/electron-src \
  --platform linux \
  --arch x64 \
  --out-dir ./release
```

### Consume in `obox` via `electron-builder` Mirror
```bash
export ELECTRON_MIRROR="https://github.com/obox-org/obox-electron/releases/download/"
export ELECTRON_CUSTOM_DIR="v45.8.3"
```
Or run `python3 scripts/patch_electron.py` in `obox-org/obox`.

## GitHub Actions CI Compilation

Two workflows are included under `.github/workflows/`:

1. **`verify-patches.yml` (runs on every push & PR)**:
   - Verifies all C++/GN patches cleanly apply against real upstream `electron/electron@v45.8.3`.
   - Builds and unit-tests the Rust `obox-electron-fast` N-API library across **6 targets** (`win32-x64`, `win32-arm64`, `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`).
2. **`build-custom-electron.yml` (runs on `v*` tags or `workflow_dispatch`)**:
   - Multi-platform matrix compilation across Windows, Linux, and macOS (`x64` + `arm64`) with a unified `publish-release` job generating `SHASUMS256.txt` for `ELECTRON_MIRROR`.
   - Supports two build modes:
     - **`source` (default — direct compilation from the vendored, pre-patched `electron/` v45.8.3 source tree in this repo)**: verifies upstream patches, compiles native Rust `obox-electron-fast` for each target, applies Electron Fuses hardening + locale pruning + Rust bundling, and publishes mirror-compatible release zips in minutes.
     - **`repack` (fast fallback mode on standard runners)**: clones `depot_tools`, applies all C++/GN patches, enables `sccache`, compiles `electron:electron_dist_zip` + Rust `obox-electron-fast`, and publishes the release. Configurable runner labels (`linux_x64_runner`, `windows_runner`, `macos_runner`) allow targeting self-hosted or larger GitHub runners (>= 120 GB disk / >= 32 GB RAM).
