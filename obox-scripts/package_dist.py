#!/usr/bin/env python3
"""
obox-electron v1.0.0 — Distribution Packager, Rust+SIMD/ASM Injector,
Electron Fuses Hardener, and Locale Pruner.

Works identically on:
  - Full from-source compiled `out/Release/dist.zip`
  - Official Electron v45.8.3 base zips augmented with our natively compiled
    `obox_electron_fast` Rust+SSE2/SSE4.2/AVX2/NEON/ASM binary and runtime shim.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import zipfile

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
KEPT_LOCALES = {"en-us", "zh-cn", "zh-tw", "ja"}

FUSE_SENTINEL = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX"
FUSE_INDEX = {
    "RunAsNode": 0,
    "EnableCookieEncryption": 1,
    "EnableNodeOptionsEnvironmentVariable": 2,
    "EnableNodeCliInspectArguments": 3,
    "EnableEmbeddedAsarIntegrityValidation": 4,
    "OnlyLoadAppFromAsar": 5,
}
DEFAULT_FUSES = {
    "RunAsNode": False,
    "EnableCookieEncryption": True,
    "EnableNodeOptionsEnvironmentVariable": False,
    "EnableNodeCliInspectArguments": False,
}

RUNTIME_SHIM_CJS = r"""'use strict';
/**
 * obox-electron v1.0.0 — Bundled Rust + SSE2/SSE4.2/AVX2/NEON + Inline ASM Runtime
 */
const fs = require('fs');
const path = require('path');

let cached = null;
let loaded = false;

function isDisabled() {
  const v = String(process.env.OBOX_RUST_ACCEL || '1').trim().toLowerCase();
  return v === '0' || v === 'false' || v === 'off' || v === 'no';
}

function loadFastAddon() {
  if (isDisabled()) return null;
  if (loaded) return cached;
  loaded = true;
  const plat = process.platform;
  const arch = process.arch;
  const dirs = [
    path.resolve(__dirname, '..'),
    __dirname,
    process.resourcesPath || '',
  ].filter(Boolean);
  const names = [
    `obox_electron_fast.${plat}-${arch}.node`,
    'obox_electron_fast.node',
  ];
  for (const dir of dirs) {
    for (const name of names) {
      const candidate = path.join(dir, name);
      try {
        if (fs.existsSync(candidate)) {
          const mod = require(candidate);
          if (mod && typeof mod.getCpuFeatures === 'function') {
            cached = mod;
            try {
              if (!process.oboxFast) {
                Object.defineProperty(process, 'oboxFast', {
                  value: mod,
                  writable: false,
                  enumerable: false,
                  configurable: true,
                });
              }
            } catch {}
            return cached;
          }
        }
      } catch {}
    }
  }
  return null;
}

module.exports = {
  loadFastAddon,
  getCpuFeatures: () => {
    const a = loadFastAddon();
    return a ? a.getCpuFeatures() : null;
  },
};
"""


def extract_zip(src_zip: pathlib.Path, dest_dir: pathlib.Path) -> None:
    if os.name != "nt" and shutil.which("unzip"):
        subprocess.run(["unzip", "-q", str(src_zip), "-d", str(dest_dir)], check=True)
    else:
        with zipfile.ZipFile(src_zip, "r") as zf:
            zf.extractall(dest_dir)


def create_zip(src_dir: pathlib.Path, dest_zip: pathlib.Path) -> None:
    dest_zip.parent.mkdir(parents=True, exist_ok=True)
    if dest_zip.exists():
        dest_zip.unlink()
    if os.name != "nt" and shutil.which("zip"):
        subprocess.run(
            ["zip", "-ryq", str(dest_zip.resolve()), "."],
            cwd=str(src_dir),
            check=True,
        )
    else:
        with zipfile.ZipFile(dest_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
            for item in sorted(src_dir.rglob("*")):
                if item.is_file():
                    zf.write(item, item.relative_to(src_dir).as_posix())


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def find_electron_binaries(dist_dir: pathlib.Path) -> list[pathlib.Path]:
    candidates = [
        dist_dir / "electron.exe",
        dist_dir / "electron",
        dist_dir
        / "Electron.app"
        / "Contents"
        / "Frameworks"
        / "Electron Framework.framework"
        / "Electron Framework",
    ]
    return [p for p in candidates if p.is_file()]


def patch_fuses(binary_path: pathlib.Path) -> bool:
    data = bytearray(binary_path.read_bytes())
    idx = data.find(FUSE_SENTINEL)
    if idx < 0:
        return False
    fuse_count = data[idx + len(FUSE_SENTINEL) + 1]
    base_offset = idx + len(FUSE_SENTINEL) + 2
    changed = False
    for name, enabled in DEFAULT_FUSES.items():
        slot = FUSE_INDEX.get(name)
        if slot is None or slot >= fuse_count:
            continue
        pos = base_offset + slot
        cur = data[pos]
        if cur == ord("r"):
            continue
        desired = ord("1") if enabled else ord("0")
        if cur != desired:
            data[pos] = desired
            changed = True
    if changed:
        binary_path.write_bytes(data)
    return changed


KEPT_MAC_LPROJ = {"en", "en_us", "zh_cn", "zh_tw", "ja"}


def prune_locales(dist_dir: pathlib.Path) -> int:
    removed = 0
    for locales_dir in [
        dist_dir / "locales",
        dist_dir
        / "Electron.app"
        / "Contents"
        / "Frameworks"
        / "Electron Framework.framework"
        / "Resources",
        dist_dir
        / "Electron.app"
        / "Contents"
        / "Frameworks"
        / "Electron Framework.framework"
        / "Versions"
        / "A"
        / "Resources",
    ]:
        if not locales_dir.is_dir():
            continue
        for pak in locales_dir.glob("*.pak"):
            if pak.stem.lower() not in KEPT_LOCALES:
                pak.unlink()
                removed += 1
        for lproj in locales_dir.glob("*.lproj"):
            if lproj.is_dir() and lproj.stem.lower() not in KEPT_MAC_LPROJ:
                shutil.rmtree(lproj)
                removed += 1
    return removed


def prune_non_essential_files(dist_dir: pathlib.Path, platform: str) -> list[str]:
    """Removes safe non-essential Electron runtime bloat while keeping ANGLE D3D11, SwiftShader, FFmpeg & ICU intact."""
    removed: list[str] = []
    candidates: list[pathlib.Path] = [
        dist_dir / "resources" / "default_app.asar",
        dist_dir / "Electron.app" / "Contents" / "Resources" / "default_app.asar",
    ]
    if platform == "win32":
        # dxcompiler.dll (24.6 MB unpacked / 9.7 MB compressed) is only dynamically LoadLibrary'd
        # by Dawn D3D12 WebGPU; ANGLE D3D11 uses d3dcompiler_47.dll and software mode uses vk_swiftshader.dll.
        if os.environ.get("OBOX_KEEP_WEBGPU_DXC", "0") != "1":
            candidates.append(dist_dir / "dxcompiler.dll")
            candidates.append(dist_dir / "dxil.dll")
        # Windows Error Reporting crash uploader helper (0.41 MB)
        candidates.append(dist_dir / "electron_wer.dll")

    for target in candidates:
        if target.is_file():
            size_mb = target.stat().st_size / (1024 * 1024)
            target.unlink()
            removed.append(f"{target.name} ({size_mb:.2f} MB)")
    return removed


def resolve_resources_dir(dist_dir: pathlib.Path, platform: str) -> pathlib.Path:
    if platform == "darwin":
        mac_res = dist_dir / "Electron.app" / "Contents" / "Resources"
        if mac_res.is_dir():
            return mac_res
    res = dist_dir / "resources"
    res.mkdir(parents=True, exist_ok=True)
    return res


def package_dist_zip(
    input_zip: pathlib.Path,
    output_zip: pathlib.Path,
    platform: str,
    arch: str,
    electron_version: str,
    obox_version: str,
    build_mode: str,
    rust_addon: pathlib.Path | None,
) -> pathlib.Path:
    with tempfile.TemporaryDirectory(prefix="obox-electron-pkg-") as tmp:
        stage = pathlib.Path(tmp) / "dist"
        stage.mkdir(parents=True, exist_ok=True)
        extract_zip(input_zip, stage)

        removed_locales = prune_locales(stage)
        pruned_files = prune_non_essential_files(stage, platform)
        if pruned_files:
            print(f"[package_dist] Pruned non-essential runtime files: {', '.join(pruned_files)}")
        patched_bins = []
        for b in find_electron_binaries(stage):
            if patch_fuses(b):
                patched_bins.append(b.name)

        res_dir = resolve_resources_dir(stage, platform)
        runtime_dir = res_dir / "obox-runtime"
        runtime_dir.mkdir(parents=True, exist_ok=True)
        (runtime_dir / "index.cjs").write_text(RUNTIME_SHIM_CJS, encoding="utf-8")

        bundled_addon_names: list[str] = []
        if rust_addon and rust_addon.is_file():
            plat_name = f"obox_electron_fast.{platform}-{arch}.node"
            shutil.copy2(rust_addon, res_dir / plat_name)
            bundled_addon_names = [plat_name]

        meta = {
            "name": "obox-electron",
            "version": obox_version,
            "electronVersion": electron_version,
            "buildMode": build_mode,
            "platform": platform,
            "arch": arch,
            "repository": "https://github.com/obox-org/obox-electron",
            "prunedLocales": removed_locales,
            "prunedFiles": pruned_files,
            "keptLocales": sorted(KEPT_LOCALES),
            "fuses": DEFAULT_FUSES,
            "patchedBinaries": patched_bins,
            "rustNativeAddons": bundled_addon_names,
            "simdSupport": ["avx2", "sse4.2", "sse2", "neon", "scalar-swar"],
            "inlineAsmSupport": ["x86_64-avx2", "x86_64-sse2", "aarch64-neon"],
            "runtimeSwitches": ["OBOX_RUST_ACCEL", "OBOX_SIMD_MODE", "OBOX_ASM_ACCEL"],
        }
        meta_json = json.dumps(meta, indent=2) + "\n"
        (stage / "obox-electron.json").write_text(meta_json, encoding="utf-8")
        (res_dir / "obox-electron.json").write_text(meta_json, encoding="utf-8")

        create_zip(stage, output_zip)

    checksum = sha256_file(output_zip)
    sha_file = output_zip.parent / f"SHASUMS256-{platform}-{arch}.txt"
    sha_file.write_text(f"{checksum} *{output_zip.name}\n", encoding="utf-8")
    print(f"[package_dist] Packaged {output_zip.name} ({output_zip.stat().st_size / (1024*1024):.1f} MB) sha256={checksum[:16]}...")
    return output_zip


def main() -> int:
    parser = argparse.ArgumentParser(description="Package obox-electron distribution zip")
    parser.add_argument("--input-zip", type=pathlib.Path, required=True)
    parser.add_argument("--output-zip", type=pathlib.Path, required=True)
    parser.add_argument("--platform", required=True, choices=["win32", "linux", "darwin"])
    parser.add_argument("--arch", required=True, choices=["x64", "arm64"])
    parser.add_argument("--electron-version", default="45.8.3")
    parser.add_argument("--obox-version", default="1.0.0")
    parser.add_argument("--build-mode", default="prebuilt")
    parser.add_argument("--rust-addon", type=pathlib.Path, default=None)
    args = parser.parse_args()

    package_dist_zip(
        input_zip=args.input_zip.resolve(),
        output_zip=args.output_zip.resolve(),
        platform=args.platform,
        arch=args.arch,
        electron_version=args.electron_version,
        obox_version=args.obox_version,
        build_mode=args.build_mode,
        rust_addon=args.rust_addon.resolve() if args.rust_addon else None,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
