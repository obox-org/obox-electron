#!/usr/bin/env python3
"""
obox-electron — Multi-Platform CI & Local Build Orchestrator

Build modes:
  1. `--mode source` (Full Plan B Chromium/Electron C++/GN source build):
       - Syncs upstream Electron + Chromium + Node via `gclient` (depot_tools)
       - Applies all obox parsing/rendering/low-memory patches (`scripts/patch_electron.py apply`)
       - Configures GN (`gn/<platform>-<arch>.gn`, optional `sccache` compiler wrapper)
       - Builds `electron:electron_dist_zip` via `autoninja`
       - Compiles Rust `obox-electron-fast` N-API addon (`cargo build --release`)
       - Applies Electron Fuses hardening + locale pruning + bundles Rust addon
       - Emits official-mirror-compatible `electron-v<ver>-<platform>-<arch>.zip` + `SHASUMS256.txt`

  2. `--mode repack` (Fast CI distribution build for standard GitHub Actions runners):
       - Verifies all C++/GN source patches cleanly against upstream `electron/electron`
       - Downloads official upstream `electron-v<ver>-<platform>-<arch>.zip` and verifies
         its SHA-256 digest against upstream `SHASUMS256.txt`
       - Compiles real native Rust `obox-electron-fast` N-API addon for the target platform/arch
       - Applies Electron Fuses hardening, prunes unused locales, injects Rust addon, writes
         `obox-electron.json`, and emits `electron-v<ver>-<platform>-<arch>.zip` + `SHASUMS256.txt`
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
import urllib.request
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
    print(f"[build_electron] $ {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def download_file(url: str, dest: pathlib.Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    print(f"[build_electron] Downloading {url} -> {dest}", flush=True)
    req = urllib.request.Request(url, headers={"User-Agent": "obox-electron-ci"})
    with urllib.request.urlopen(req, timeout=180) as resp, dest.open("wb") as out:
        shutil.copyfileobj(resp, out, length=1024 * 1024)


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
    print(f"[build_electron] Built Rust addon -> {node_path}", flush=True)
    return node_path


def download_verified_upstream_zip(version: str, platform: str, arch: str, cache_dir: pathlib.Path) -> pathlib.Path:
    zip_name = f"electron-v{version}-{platform}-{arch}.zip"
    base_url = f"https://github.com/electron/electron/releases/download/v{version}"
    shasums_path = cache_dir / f"SHASUMS256-v{version}.txt"
    zip_path = cache_dir / zip_name

    if not shasums_path.is_file():
        download_file(f"{base_url}/SHASUMS256.txt", shasums_path)

    expected_sha: str | None = None
    for line in shasums_path.read_text(encoding="utf-8").splitlines():
        parts = line.strip().split()
        if len(parts) == 2 and parts[1].lstrip("*") == zip_name:
            expected_sha = parts[0].lower()
            break
    if not expected_sha:
        raise RuntimeError(f"Could not find {zip_name} in upstream SHASUMS256.txt for v{version}")

    if not zip_path.is_file() or sha256_file(zip_path).lower() != expected_sha:
        download_file(f"{base_url}/{zip_name}", zip_path)
        actual_sha = sha256_file(zip_path).lower()
        if actual_sha != expected_sha:
            zip_path.unlink(missing_ok=True)
            raise RuntimeError(
                f"Checksum mismatch for upstream {zip_name}: expected {expected_sha}, got {actual_sha}"
            )
    print(f"[build_electron] Verified upstream {zip_name} (sha256: {expected_sha[:16]}...)", flush=True)
    return zip_path


def stage_vendored_electron_source(electron_dir: pathlib.Path, upstream_tag: str) -> None:
    """Stages the in-repo patched `electron/` source tree into `<workspace>/src/electron`
    and initializes a clean git repository so `gclient sync` consumes our local `DEPS` and
    Electron build hooks (`v8-patch-fingerprint.py`, `apply_all_patches.py`) succeed."""
    vendored = REPO_ROOT / "electron"
    if not vendored.is_dir():
        raise FileNotFoundError(f"Vendored Electron source directory not found at {vendored}")
    if electron_dir.exists():
        shutil.rmtree(electron_dir)
    electron_dir.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(vendored, electron_dir, symlinks=True)
    # Sync latest gn/obox_common.gn into staged electron tree
    shutil.copy2(REPO_ROOT / "gn" / "obox_common.gn", electron_dir / "build" / "args" / "obox_common.gn")
    run(["git", "init", "-q"], cwd=electron_dir)
    run(["git", "config", "user.name", "obox-electron-builder"], cwd=electron_dir)
    run(["git", "config", "user.email", "builder@obox.dev"], cwd=electron_dir)
    run(["git", "add", "-A"], cwd=electron_dir)
    run(["git", "commit", "-q", "-m", f"obox-electron patched source ({upstream_tag})"], cwd=electron_dir)


def build_from_source(args: argparse.Namespace, cfg: dict) -> pathlib.Path:
    if not args.workspace:
        raise ValueError("--workspace is required when --mode=source")
    ws = args.workspace.resolve()
    src_dir = ws / "src"
    electron_dir = src_dir / "electron"
    gn_profile = REPO_ROOT / "gn" / PLATFORM_TO_GN[(args.platform, args.arch)]
    out_build_dir = src_dir / "out" / f"OboxRelease-{args.platform}-{args.arch}"

    if not args.skip_sync:
        ws.mkdir(parents=True, exist_ok=True)
        # Stage our vendored, pre-patched Electron source directly into src/electron
        stage_vendored_electron_source(electron_dir, cfg["upstreamTag"])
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

    # Ensure obox C++ & GN patches are present (idempotent if already applied in vendored tree)
    run([sys.executable, str(REPO_ROOT / "scripts" / "patch_electron.py"), "apply", "--src", str(src_dir)])

    # 2. Generate GN build configuration (with optional sccache compiler wrapper)
    out_build_dir.mkdir(parents=True, exist_ok=True)
    gn_content = gn_profile.read_text(encoding="utf-8")
    if args.sccache:
        sccache_bin = shutil.which("sccache")
        if sccache_bin:
            escaped = sccache_bin.replace("\\", "/")
            gn_content += f'\ncc_wrapper = "{escaped}"\n'
            print(f"[build_electron] Enabled GN cc_wrapper = {escaped}", flush=True)
    (out_build_dir / "args.gn").write_text(gn_content, encoding="utf-8")
    run(["gn", "gen", str(out_build_dir)], cwd=src_dir)

    # 3. Compile Electron distribution zip
    ninja_cmd = ["autoninja", "-C", str(out_build_dir), "electron:electron_dist_zip"]
    if args.jobs > 0:
        ninja_cmd.extend(["-j", str(args.jobs)])
    run(ninja_cmd, cwd=src_dir)

    raw_dist_zip = out_build_dir / "dist.zip"
    if not raw_dist_zip.is_file():
        raise FileNotFoundError(f"Expected Electron dist.zip not found at {raw_dist_zip}")
    return raw_dist_zip


def main(argv: list[str] | None = None) -> int:
    cfg = json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    parser = argparse.ArgumentParser(description="Build custom obox-electron (source or repack mode)")
    parser.add_argument(
        "--mode",
        choices=("source", "repack"),
        default="source",
        help="source: full Chromium/Electron C++/GN compile; repack: upstream Electron + Rust addon + Fuses + locale pruning",
    )
    parser.add_argument("--workspace", type=pathlib.Path, default=None, help="Directory holding Chromium/Electron gclient checkout (source mode)")
    parser.add_argument("--platform", choices=("win32", "darwin", "linux"), required=True)
    parser.add_argument("--arch", choices=("x64", "arm64"), required=True)
    parser.add_argument("--out-dir", type=pathlib.Path, default=REPO_ROOT / "release")
    parser.add_argument("--skip-sync", action="store_true", help="Skip gclient sync (source mode)")
    parser.add_argument("--skip-rust", action="store_true", help="Skip Rust obox-electron-fast build")
    parser.add_argument("--sccache", action="store_true", help="Enable sccache GN cc_wrapper if available (source mode)")
    parser.add_argument("--jobs", type=int, default=0, help="Override ninja -j parallelism (source mode)")
    args = parser.parse_args(argv)

    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    if args.mode == "source":
        raw_dist_zip = build_from_source(args, cfg)
    else:
        run([sys.executable, str(REPO_ROOT / "scripts" / "patch_electron.py"), "verify-upstream"])
        raw_dist_zip = download_verified_upstream_zip(
            cfg["electronVersion"], args.platform, args.arch, out_dir / ".upstream-cache"
        )

    # Build Rust fast-path native addon
    rust_addon = None
    if not args.skip_rust:
        rust_addon = build_rust_fast_addon(args.platform, args.arch, out_dir / "rust")

    # Extract, apply Electron Fuses + locale pruning + bundle Rust addon, and repack official zip name
    staged_dir = out_dir / f"staged-{args.platform}-{args.arch}"
    if staged_dir.exists():
        shutil.rmtree(staged_dir)
    staged_dir.mkdir(parents=True, exist_ok=True)
    unzip_bin = shutil.which("unzip") if os.name != "nt" else None
    if unzip_bin:
        run([unzip_bin, "-q", str(raw_dist_zip), "-d", str(staged_dir)])
    else:
        with zipfile.ZipFile(raw_dist_zip, "r") as zf:
            zf.extractall(staged_dir)

    # Preserve executable permissions on Unix binaries after zipfile extraction
    if args.platform in ("linux", "darwin"):
        for rel_bin in ("electron", "chrome-sandbox", "chrome_crashpad_handler"):
            bp = staged_dir / rel_bin
            if bp.is_file():
                bp.chmod(bp.stat().st_mode | 0o111)

    zip_name = f"electron-v{cfg['electronVersion']}-{args.platform}-{args.arch}.zip"
    final_zip = out_dir / zip_name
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
    shutil.rmtree(staged_dir, ignore_errors=True)
    print(f"[build_electron] Done ({args.mode})! Custom Electron artifact ready at {final_zip}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
