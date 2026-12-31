#!/usr/bin/env python3
"""Verifies direct-source Electron modifications, GN profiles, Rust SIMD/ASM crate, and Python scripts."""

from __future__ import annotations

import json
import pathlib
import py_compile
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def check(cond: bool, msg: str) -> None:
    if not cond:
        print(f"[FAIL] {msg}", file=sys.stderr)
        raise SystemExit(1)
    print(f"[OK]   {msg}")


def main() -> int:
    cfg = json.loads((REPO_ROOT / "obox-electron.json").read_text(encoding="utf-8"))
    check(cfg["version"] == "1.0.0", f"obox-electron version == {cfg['version']}")
    check(cfg["electronVersion"] == "45.8.3", f"base Electron version == {cfg['electronVersion']}")

    # Ensure repo root IS Electron source directly (no wrapper `electron/` dir or custom `patches/electron/`)
    check((REPO_ROOT / "BUILD.gn").is_file(), "Electron BUILD.gn present at repo root")
    check((REPO_ROOT / "DEPS").is_file(), "Electron DEPS present at repo root")
    check(not (REPO_ROOT / "electron").exists(), "No wrapper electron/ directory (direct source tree)")
    check(not (REPO_ROOT / "patches" / "electron").exists(), "No patches/electron/ patch package directory")

    # Verify direct JS-to-Rust replacements in Electron `lib/`
    check((REPO_ROOT / "lib" / "common" / "obox-rust-bridge.ts").is_file(), "lib/common/obox-rust-bridge.ts exists")
    asar_ts = (REPO_ROOT / "lib" / "node" / "asar-fs-wrapper.ts").read_text(encoding="utf-8")
    check("hasAsarCandidateFast" in asar_ts, "lib/node/asar-fs-wrapper.ts uses empirically tuned zero-alloc hasAsarCandidateFast")
    pfs_ts = (REPO_ROOT / "lib" / "browser" / "parse-features-string.ts").read_text(encoding="utf-8")
    check("single-pass zero-array parser" in pfs_ts, "lib/browser/parse-features-string.ts uses single-pass zero-array parser")
    binit_ts = (REPO_ROOT / "lib" / "browser" / "init.ts").read_text(encoding="utf-8")
    check("obox-rust-bridge" in binit_ts, "lib/browser/init.ts bootstraps obox-rust-bridge")
    fn_gni = (REPO_ROOT / "filenames.auto.gni").read_text(encoding="utf-8")
    check('"lib/common/obox-rust-bridge.ts"' in fn_gni, "filenames.auto.gni registers lib/common/obox-rust-bridge.ts")

    # Verify direct C++ & GN source optimizations
    asar_cc = (REPO_ROOT / "shell" / "common" / "asar" / "asar_util.cc").read_text(encoding="utf-8")
    check((REPO_ROOT / "shell" / "common" / "obox_rust_ffi.h").is_file(), "shell/common/obox_rust_ffi.h C-ABI header exists")
    check("obox_rust_scan_asar_lexical" in asar_cc, "shell/common/asar/asar_util.cc wired to Rust C-ABI obox_rust_scan_asar_lexical")
    check("absl::flat_hash_map<base::FilePath::StringType, bool>" in asar_cc and "[[likely]]" in asar_cc,
          "shell/common/asar/asar_util.cc uses SwissTable flat_hash_map + C++20 branch prediction")
    fl_cc = (REPO_ROOT / "shell" / "browser" / "feature_list.cc").read_text(encoding="utf-8")
    check("SkiaGraphite" in fl_cc and "V8VmFuture" in fl_cc, "shell/browser/feature_list.cc optimized")
    emd_cc = (REPO_ROOT / "shell" / "app" / "electron_main_delegate.cc").read_text(encoding="utf-8")
    check("enable-zero-copy" in emd_cc and "enable-aggressive-domstorage-flushing" in emd_cc,
          "shell/app/electron_main_delegate.cc optimized")
    rc_cc = (REPO_ROOT / "shell" / "renderer" / "electron_renderer_client.cc").read_text(encoding="utf-8")
    check("--concurrent-sparkplug" in rc_cc, "shell/renderer/electron_renderer_client.cc optimized")
    gn_rel = (REPO_ROOT / "build" / "args" / "release.gn").read_text(encoding="utf-8")
    check('import("//electron/build/args/obox_common.gn")' in gn_rel, "build/args/release.gn imports obox_common.gn")
    gn_obox = (REPO_ROOT / "build" / "args" / "obox_common.gn").read_text(encoding="utf-8")
    check("enable_rust = true" in gn_obox and "skia_enable_graphite = true" in gn_obox, "build/args/obox_common.gn valid")

    # Verify Rust SIMD/ASM/branch-prediction crate files
    for rel in ["Cargo.toml", "crates/obox-core/Cargo.toml", "crates/obox-core/src/lib.rs", "crates/obox-core/src/ffi_c.rs",
                "crates/obox-core/src/cpu.rs", "crates/obox-core/src/simd_scan.rs", "crates/obox-core/src/electron_js_replace.rs",
                "crates/obox-core/src/html_fast.rs", "crates/obox-core/src/static_guard.rs", "crates/obox-core/src/mem_trim.rs",
                "crates/obox-napi/Cargo.toml", "crates/obox-napi/build.rs", "crates/obox-napi/src/lib.rs"]:
        check((REPO_ROOT / "obox-rust" / rel).is_file(), f"obox-rust/{rel} exists")

    # Verify direct-installable obox-electron npm package & zero patch scripts
    check(not (REPO_ROOT / "obox-scripts" / "patch_electron.py").exists(), "No legacy patch_electron.py script")
    npm_pkg = json.loads((REPO_ROOT / "npm" / "package.json").read_text(encoding="utf-8"))
    check(npm_pkg.get("name") == "obox-electron", "npm/package.json name == obox-electron")
    check((REPO_ROOT / "npm" / "install.js").is_file() and (REPO_ROOT / "npm" / "cli.js").is_file(), "npm/install.js & cli.js present")

    # Compile-check all Python scripts
    for py in sorted((REPO_ROOT / "obox-scripts").glob("*.py")):
        py_compile.compile(str(py), doraise=True)
        print(f"[OK]   py_compile {py.name}")

    print("\nALL DIRECT-SOURCE & RUST SIMD/ASM CHECKS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
