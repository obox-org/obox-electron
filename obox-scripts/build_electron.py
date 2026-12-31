#!/usr/bin/env python3
"""
obox-electron v1.0.0 — Unified Direct-Source & Prebuilt+Rust Multi-Platform Builder.

Because the repository root IS the directly modified Electron v45.8.3 source tree
(no external patch package layer), `--mode source` stages the repository root itself
into `<workspace>/src/electron`, runs `gclient sync` + `gn gen` + `autoninja electron:electron_dist_zip`,
compiles `obox-rust` (Rust + SSE2/SSE4.2/AVX2/NEON + Inline ASM), and packages the release.

`--mode prebuilt` compiles `obox-rust` natively for the target platform/arch, downloads
the matching upstream Electron v45.8.3 base binary, injects `obox_electron_fast*.node`,
the runtime shim, Fuses hardening, locale pruning, and `obox-electron.json`, and emits
a release-ready `@electron/get` compatible distribution zip + checksum.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import urllib.request

SCRIPTS_DIR = pathlib.Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
RUST_CRATE_DIR = REPO_ROOT / "obox-rust"
CONFIG_PATH = REPO_ROOT / "obox-electron.json"

RUST_TARGET_MAP = {
    ("win32", "x64"): ("x86_64-pc-windows-msvc", "obox_electron_fast.dll"),
    ("win32", "arm64"): ("aarch64-pc-windows-msvc", "obox_electron_fast.dll"),
    ("linux", "x64"): ("x86_64-unknown-linux-gnu", "libobox_electron_fast.so"),
    ("linux", "arm64"): ("aarch64-unknown-linux-gnu", "libobox_electron_fast.so"),
    ("darwin", "x64"): ("x86_64-apple-darwin", "libobox_electron_fast.dylib"),
    ("darwin", "arm64"): ("aarch64-apple-darwin", "libobox_electron_fast.dylib"),
}

GN_CPU_MAP = {"x64": "x64", "arm64": "arm64"}


def load_config() -> dict:
    return json.loads(CONFIG_PATH.read_text(encoding="utf-8"))


def run(cmd: list[str], cwd: pathlib.Path | None = None, env: dict[str, str] | None = None) -> None:
    print(f"[build_electron] $ {' '.join(cmd)}", flush=True)
    subprocess.run(cmd, cwd=str(cwd) if cwd else None, env=env, check=True)


def build_rust_fast_addon(platform: str, arch: str, out_dir: pathlib.Path, run_tests: bool = False) -> pathlib.Path:
    rust_target, lib_name = RUST_TARGET_MAP[(platform, arch)]
    run(
        ["cargo", "build", "--release", "--workspace", "--target", rust_target],
        cwd=RUST_CRATE_DIR,
    )
    if run_tests:
        run(
            ["cargo", "test", "--release", "--workspace", "--target", rust_target, "--", "--nocapture"],
            cwd=RUST_CRATE_DIR,
        )
    built = RUST_CRATE_DIR / "target" / rust_target / "release" / lib_name
    if not built.is_file():
        raise FileNotFoundError(f"Expected Rust output not found: {built}")
    out_dir.mkdir(parents=True, exist_ok=True)
    node_path = out_dir / f"obox_electron_fast.{platform}-{arch}.node"
    shutil.copy2(built, node_path)
    print(f"[build_electron] Built Rust+SIMD/ASM addon: {node_path.name} ({node_path.stat().st_size / 1024:.1f} KiB)")
    return node_path


def stage_root_electron_source(workspace: pathlib.Path) -> pathlib.Path:
    """Stages the directly modified repo-root Electron source into <workspace>/src/electron."""
    dest = workspace / "src" / "electron"
    dest.parent.mkdir(parents=True, exist_ok=True)
    if dest.exists():
        shutil.rmtree(dest)

    ignore_names = {".git", ".github", "obox-rust", "obox-scripts", "out", "dist", "release"}

    def _ignore(dirpath: str, names: list[str]) -> set[str]:
        if pathlib.Path(dirpath).resolve() == REPO_ROOT.resolve():
            return {n for n in names if n in ignore_names}
        return {n for n in names if n == ".git"}

    print(f"[build_electron] Staging direct-source Electron tree -> {dest}")
    shutil.copytree(REPO_ROOT, dest, symlinks=True, ignore=_ignore)

    # Initialize local git repo so gclient sync & Chromium patch scripts succeed cleanly
    env = os.environ.copy()
    env.setdefault("GIT_AUTHOR_NAME", "obox-electron-ci")
    env.setdefault("GIT_AUTHOR_EMAIL", "ci@obox.dev")
    env.setdefault("GIT_COMMITTER_NAME", "obox-electron-ci")
    env.setdefault("GIT_COMMITTER_EMAIL", "ci@obox.dev")
    run(["git", "init", "-q"], cwd=dest, env=env)
    run(["git", "add", "-A"], cwd=dest, env=env)
    run(["git", "commit", "-q", "-m", "obox-electron v1.0.0 direct source"], cwd=dest, env=env)
    return dest


def build_from_source(
    workspace: pathlib.Path,
    platform: str,
    arch: str,
    use_sccache: bool,
) -> pathlib.Path:
    stage_root_electron_source(workspace)

    gclient_cfg = workspace / ".gclient"
    gclient_cfg.write_text(
        'solutions = [\n'
        '  {\n'
        '    "name": "src/electron",\n'
        '    "url": "https://github.com/obox-org/obox-electron",\n'
        '    "deps_file": "DEPS",\n'
        '    "managed": False,\n'
        '    "custom_deps": {},\n'
        '    "custom_vars": {\n'
        '      "checkout_pgo_profiles": False,\n'
        '    },\n'
        '  },\n'
        ']\n',
        encoding="utf-8",
    )

    env = os.environ.copy()
    env["CHROMIUM_BUILDTOOLS_PATH"] = str(workspace / "src" / "buildtools")
    run(["gclient", "sync", "--with_branch_heads", "--with_tags", "--no-history"], cwd=workspace, env=env)

    src_dir = workspace / "src"
    out_dir = src_dir / "out" / "Release"
    out_dir.mkdir(parents=True, exist_ok=True)

    gn_args = [
        'import("//electron/build/args/release.gn")',
        f'target_cpu = "{GN_CPU_MAP[arch]}"',
    ]
    if use_sccache and shutil.which("sccache"):
        gn_args.append('cc_wrapper = "sccache"')
    (out_dir / "args.gn").write_text("\n".join(gn_args) + "\n", encoding="utf-8")

    run(["gn", "gen", "out/Release"], cwd=src_dir, env=env)
    run(["autoninja", "-C", "out/Release", "electron:electron_dist_zip"], cwd=src_dir, env=env)

    dist_zip = out_dir / "dist.zip"
    if not dist_zip.is_file():
        raise FileNotFoundError(f"Expected Electron source build output missing: {dist_zip}")
    return dist_zip


def download_upstream_base_zip(version: str, platform: str, arch: str, cache_dir: pathlib.Path) -> pathlib.Path:
    cache_dir.mkdir(parents=True, exist_ok=True)
    zip_name = f"electron-v{version}-{platform}-{arch}.zip"
    dest = cache_dir / zip_name
    if dest.is_file() and dest.stat().st_size > 10_000_000:
        print(f"[build_electron] Using cached upstream base: {dest}")
        return dest

    url = f"https://github.com/electron/electron/releases/download/v{version}/{zip_name}"
    print(f"[build_electron] Downloading upstream Electron v{version} ({platform}-{arch}) from {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "obox-electron-builder/1.0.0"})
    with urllib.request.urlopen(req, timeout=300) as resp, dest.open("wb") as out:
        shutil.copyfileobj(resp, out, length=1024 * 1024)
    return dest


def main() -> int:
    cfg = load_config()
    parser = argparse.ArgumentParser(description="Build obox-electron v1.0.0")
    parser.add_argument("--mode", choices=["source", "prebuilt"], default="source")
    parser.add_argument("--platform", required=True, choices=["win32", "linux", "darwin"])
    parser.add_argument("--arch", required=True, choices=["x64", "arm64"])
    parser.add_argument("--workspace", type=pathlib.Path, default=REPO_ROOT / ".build-workspace")
    parser.add_argument("--output-dir", type=pathlib.Path, default=REPO_ROOT / "dist")
    parser.add_argument("--sccache", action="store_true")
    parser.add_argument("--run-rust-tests", action="store_true")
    args = parser.parse_args()

    electron_version = str(cfg["electronVersion"])
    obox_version = str(cfg["version"])
    out_dir = args.output_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    # 1. Always natively compile `obox-rust` (Rust + SSE2/SSE4.2/AVX2/NEON + Inline ASM)
    rust_addon = build_rust_fast_addon(
        args.platform, args.arch, out_dir, run_tests=args.run_rust_tests
    )

    # 2. Produce base Electron distribution zip (either compiled from repo-root source or base binary)
    if args.mode == "source":
        base_zip = build_from_source(args.workspace.resolve(), args.platform, args.arch, args.sccache)
    else:
        base_zip = download_upstream_base_zip(
            electron_version, args.platform, args.arch, args.workspace.resolve() / "upstream-cache"
        )

    # 3. Inject Rust+SIMD/ASM addon, runtime shim, Fuses hardening, locale pruning & checksum
    out_zip = out_dir / f"electron-v{electron_version}-{args.platform}-{args.arch}.zip"
    run([
        sys.executable,
        str(SCRIPTS_DIR / "patch_electron.py"),
        "--input-zip", str(base_zip),
        "--output-zip", str(out_zip),
        "--platform", args.platform,
        "--arch", args.arch,
        "--electron-version", electron_version,
        "--obox-version", obox_version,
        "--build-mode", args.mode,
        "--rust-addon", str(rust_addon),
    ])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
