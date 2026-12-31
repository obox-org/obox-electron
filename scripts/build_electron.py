#!/usr/bin/env python3
"""
obox-electron — Full Plan B Source Build Orchestrator

Automates:
  1. Checking out Electron + Chromium + Node via `gclient` (depot_tools)
  2. Applying obox parsing/rendering/low-memory C++ & GN patches (`scripts/patch_electron.py`)
  3. Generating GN build files (`gn/<platform>-<arch>.gn`)
  4. Compiling `electron:electron_dist_zip` via `autoninja`
  5. Building Rust `obox-electron-fast` N-API addon (`cargo build --release`)
  6. Repacking official-mirror-compatible `electron-v<ver>-<platform>-<arch>.zip` + `SHASUMS256.txt`
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import zipfile

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
CONFIG_PATH = REPO_ROOT / "electron-config.json"

PLATFORM_TO_GN = {
    ("win32", "x64"): "win-x64.gn",
    ("win32", "arm64"): "win-arm64.gn",
    ("darwin", "arm64"): "mac-arm64.gn",
    ("darwin", "x64"): "mac-x64.gn",
    ("linux", "x64"): "linux-x64.gn",
    ("linux", "arm64"): "linux-arm64.gn",
}

PLATFORM_TO_RUST_TARGET = {
    ("win32", "x64"): ("x86_64-pc-windows-msvc", "obox_electron_fast.dll", "obox-electron-fast.win32-x64-msvc.node"),
    ("win32", "arm64"): ("aarch64-pc-windows-msvc", "obox_electron_fast.dll", "obox-electron-fast.win32-arm64-msvc.node"),
    ("darwin", "arm64"): ("aarch64-apple-darwin", "libobox_electron_fast.dylib", "obox-electron-fast.darwin-arm64.node"),
    ("darwin", "x64"): ("x86_64-apple-darwin", "libobox_electron_fast.dylib", "obox-electron-fast.darwin-x64.node"),
    ("linux", "x64"): ("x86_64-unknown-linux-gnu", "libobox_electron_fast.so", "obox-electron-fast.linux-x64-gnu.node"),
    ("linux", "arm64"): ("aarch64-unknown-linux-gnu", "libobox_electron_fast.so", "obox-electron-fast.linux-arm64-gnu.node"),
}


def run(cmd: list[str], cwd: pathlib.Path | None = None, env: dict[str, str] | None = None) -> None:
    print(f"[build_electron] $ {' '.join(cmd)}")
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def build_rust_fast_addon(platform: str, arch: str, out_dir: pathlib.Path) -> pathlib.Path | None:
    cargo = shutil.which("cargo")
    if not cargo:
        print("[build_electron] cargo not found; skipping Rust fast-path addon build.")
        return None
    target, lib_name, node_name = PLATFORM_TO_RUST_TARGET[(platform, arch)]
    rust_ws = REPO_ROOT / "rust"
    run([cargo, "build", "--release", "--target", target, "-p", "obox-electron-fast"], cwd=rust_ws)
    built = rust_ws / "target" / target / "release" / lib_name
    if not built.is_file():
        raise FileNotFoundError(f"Expected compiled Rust library not found: {built}")
    out_dir.mkdir(parents=True, exist_ok=True)
    node_path = out_dir / node_name
    shutil.copy2(built, node_path)
    print(f"[build_electron] Built Rust addon -> {node_path}")
    return node_path


def main(argv: list[str] | None = None) -> int:
    cfg = json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    parser = argparse.ArgumentParser(description="Build custom obox-electron from source (Plan B)")
    parser.add_argument("--workspace", type=pathlib.Path, required=True, help="Directory holding Chromium/Electron gclient checkout")
    parser.add_argument("--platform", choices=("win32", "darwin", "linux"), required=True)
    parser.add_argument("--arch", choices=("x64", "arm64"), required=True)
    parser.add_argument("--out-dir", type=pathlib.Path, default=REPO_ROOT / "release")
    parser.add_argument("--skip-sync", action="store_true", help="Skip gclient sync")
    parser.add_argument("--skip-rust", action="store_true", help="Skip Rust obox-electron-fast build")
    parser.add_argument("--jobs", type=int, default=0, help="Override ninja -j parallelism")
    args = parser.parse_args(argv)

    ws = args.workspace.resolve()
    src_dir = ws / "src"
    electron_dir = src_dir / "electron"
    gn_profile = REPO_ROOT / "gn" / PLATFORM_TO_GN[(args.platform, args.arch)]
    out_build_dir = src_dir / "out" / f"OboxRelease-{args.platform}-{args.arch}"

    if not args.skip_sync:
        ws.mkdir(parents=True, exist_ok=True)
        gclient_file = ws / ".gclient"
        gclient_file.write_text(
            f"""solutions = [
  {{
    "name": "src/electron",
    "url": "https://github.com/electron/electron.git@{cfg['upstreamTag']}",
    "deps_file": "DEPS",
    "managed": False,
    "custom_deps": {{}},
    "custom_vars": {{}},
  }},
]
""",
            encoding="utf-8",
        )
        run(["gclient", "sync", "--with_branch_heads", "--with_tags", "--no-history"], cwd=ws)

    if not electron_dir.is_dir():
        raise FileNotFoundError(f"Electron checkout not found at {electron_dir}")

    # 1. Apply obox C++ & GN patches
    run([sys.executable, str(REPO_ROOT / "scripts" / "patch_electron.py"), "apply", "--src", str(src_dir)])

    # 2. Generate GN build configuration
    out_build_dir.mkdir(parents=True, exist_ok=True)
    (out_build_dir / "args.gn").write_text(gn_profile.read_text(encoding="utf-8"), encoding="utf-8")
    run(["gn", "gen", str(out_build_dir)], cwd=src_dir)

    # 3. Compile Electron distribution zip
    ninja_cmd = ["autoninja", "-C", str(out_build_dir), "electron:electron_dist_zip"]
    if args.jobs > 0:
        ninja_cmd.extend(["-j", str(args.jobs)])
    run(ninja_cmd, cwd=src_dir)

    raw_dist_zip = out_build_dir / "dist.zip"
    if not raw_dist_zip.is_file():
        raise FileNotFoundError(f"Expected Electron dist.zip not found at {raw_dist_zip}")

    # 4. Build Rust fast-path native addon
    rust_addon = None
    if not args.skip_rust:
        rust_addon = build_rust_fast_addon(args.platform, args.arch, args.out_dir / "rust")

    # 5. Extract, apply Electron Fuses + locale pruning + bundle Rust addon, and repack official zip name
    staged_dir = args.out_dir / f"staged-{args.platform}-{args.arch}"
    if staged_dir.exists():
        shutil.rmtree(staged_dir)
    staged_dir.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(raw_dist_zip, "r") as zf:
        zf.extractall(staged_dir)

    zip_name = f"electron-v{cfg['electronVersion']}-{args.platform}-{args.arch}.zip"
    final_zip = args.out_dir / zip_name
    prune_cmd = [
        sys.executable,
        str(REPO_ROOT / "scripts" / "patch_electron.py"),
        "prune-dist",
        "--dist",
        str(staged_dir),
        "--out-zip",
        str(final_zip),
    ]
    if rust_addon:
        prune_cmd.extend(["--rust-addon", str(rust_addon)])
    run(prune_cmd)
    print(f"[build_electron] Done! Custom Electron artifact ready at {final_zip}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
