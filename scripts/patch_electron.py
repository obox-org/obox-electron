#!/usr/bin/env python3
"""
obox-electron — Source & Distribution Patch Engine

Capabilities:
  1. Source-level patching (Plan B):
       - `apply`           : Apply all ordered patches from `patches/series.json` to an Electron checkout
       - `check`           : Dry-run `git apply --check` against an Electron checkout
       - `revert`          : Cleanly revert all applied patches in reverse order
       - `verify-upstream` : Fetch exact target files from upstream `electron/electron@<tag>` and verify
                             every patch applies cleanly with zero fuzz
  2. Binary / Distribution post-processing:
       - `fuses`           : Patch Electron Fuse sentinel flags directly in the built Electron binary
       - `prune-dist`      : Trim unused Chromium `locales/*.pak`, bundle `obox-electron-fast` Rust native
                             addon, write `obox-electron.json` provenance marker, and generate `SHASUMS256.txt`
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
import urllib.request
import zipfile
from typing import Any

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
CONFIG_PATH = REPO_ROOT / "electron-config.json"
SERIES_PATH = REPO_ROOT / "patches" / "series.json"
GN_COMMON_PATH = REPO_ROOT / "gn" / "obox_common.gn"

# Official Electron Fuse v1 sentinel & fuse index mapping
# Ref: https://github.com/electron/fuses
FUSE_SENTINEL = b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX"
FUSE_INDEX = {
    "RunAsNode": 0,
    "EnableCookieEncryption": 1,
    "EnableNodeOptionsEnvironmentVariable": 2,
    "EnableNodeCliInspectArguments": 3,
    "EnableEmbeddedAsarIntegrityValidation": 4,
    "OnlyLoadAppFromAsar": 5,
    "LoadBrowserProcessSpecificV8Snapshot": 6,
    "GrantFileProtocolExtraPrivileges": 7,
}


def load_json(path: pathlib.Path) -> dict[str, Any]:
    return json.loads(path.read_text(encoding="utf-8"))


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_patch_checksums(series: dict[str, Any]) -> list[dict[str, Any]]:
    patches = series.get("patches", [])
    for item in patches:
        p = REPO_ROOT / item["patch"]
        if not p.is_file():
            raise FileNotFoundError(f"Missing patch file: {p}")
        expected = item.get("sha256")
        actual = sha256_file(p)
        if expected and actual != expected:
            raise RuntimeError(
                f"Patch checksum mismatch for {item['patch']}: expected {expected}, got {actual}"
            )
    return patches


def resolve_target_repo(src_root: pathlib.Path, repo_key: str) -> pathlib.Path:
    if repo_key == "electron":
        cand = src_root / "electron"
        return cand if cand.is_dir() else src_root
    if repo_key == "chromium":
        return src_root
    if repo_key == "v8":
        return src_root / "v8"
    if repo_key == "node":
        return src_root / "third_party" / "electron_node"
    raise ValueError(f"Unknown patch repo target: {repo_key}")


def cmd_apply_or_check(src_root: pathlib.Path, check_only: bool) -> int:
    series = load_json(SERIES_PATH)
    patches = verify_patch_checksums(series)

    # Copy gn/obox_common.gn into electron/build/args/obox_common.gn before/during apply
    electron_dir = resolve_target_repo(src_root, "electron")
    dest_gn = electron_dir / "build" / "args" / "obox_common.gn"
    if not check_only:
        dest_gn.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(GN_COMMON_PATH, dest_gn)
        print(f"[patch_electron] Synced GN profile -> {dest_gn}")

    for item in patches:
        patch_path = REPO_ROOT / item["patch"]
        target_repo = resolve_target_repo(src_root, item["repo"])
        cmd = ["git", "apply", "--check" if check_only else "--whitespace=nowarn", str(patch_path)]
        res = subprocess.run(cmd, cwd=target_repo, capture_output=True, text=True)
        if res.returncode != 0:
            # Check if already applied
            rev = subprocess.run(
                ["git", "apply", "--reverse", "--check", str(patch_path)],
                cwd=target_repo,
                capture_output=True,
                text=True,
            )
            if rev.returncode == 0:
                print(f"[patch_electron] ALREADY APPLIED: {item['patch']}")
                continue
            print(f"[patch_electron] FAILED {item['patch']}:\n{res.stderr}", file=sys.stderr)
            return 1
        verb = "CHECK OK" if check_only else "APPLIED"
        print(f"[patch_electron] {verb}: {item['patch']}")
    return 0


def cmd_revert(src_root: pathlib.Path) -> int:
    series = load_json(SERIES_PATH)
    patches = verify_patch_checksums(series)
    for item in reversed(patches):
        patch_path = REPO_ROOT / item["patch"]
        target_repo = resolve_target_repo(src_root, item["repo"])
        rev = subprocess.run(
            ["git", "apply", "--reverse", "--check", str(patch_path)],
            cwd=target_repo,
            capture_output=True,
            text=True,
        )
        if rev.returncode != 0:
            print(f"[patch_electron] SKIP (not applied): {item['patch']}")
            continue
        subprocess.run(["git", "apply", "--reverse", str(patch_path)], cwd=target_repo, check=True)
        print(f"[patch_electron] REVERTED: {item['patch']}")
    return 0


def cmd_verify_upstream() -> int:
    cfg = load_json(CONFIG_PATH)
    series = load_json(SERIES_PATH)
    patches = verify_patch_checksums(series)
    tag = cfg["upstreamTag"]

    with tempfile.TemporaryDirectory(prefix="obox-electron-verify-") as tmp:
        tmp_path = pathlib.Path(tmp)
        subprocess.run(["git", "init", "-q"], cwd=tmp_path, check=True)

        downloaded = set()
        for item in patches:
            rel = item["targetFile"]
            if rel in downloaded:
                continue
            url = f"https://raw.githubusercontent.com/electron/electron/{tag}/{rel}"
            print(f"[patch_electron] Fetching upstream {tag}/{rel} ...")
            with urllib.request.urlopen(url, timeout=30) as resp:
                raw = resp.read()
            dst = tmp_path / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_bytes(raw)
            downloaded.add(rel)

        for item in patches:
            patch_path = REPO_ROOT / item["patch"]
            subprocess.run(["git", "apply", "--check", str(patch_path)], cwd=tmp_path, check=True)
            subprocess.run(["git", "apply", str(patch_path)], cwd=tmp_path, check=True)
            print(f"[patch_electron] UPSTREAM VERIFIED ({tag}): {item['patch']}")

    print(f"[patch_electron] All {len(patches)} patch(es) verified cleanly against electron/{tag}.")
    return 0


def patch_electron_fuses_binary(binary_path: pathlib.Path, fuses: dict[str, bool], dry_run: bool = False) -> bool:
    data = bytearray(binary_path.read_bytes())
    idx = data.find(FUSE_SENTINEL)
    if idx < 0:
        print(f"[patch_electron] Fuse sentinel not found in {binary_path}; skipping.", file=sys.stderr)
        return False

    wire_version = data[idx + len(FUSE_SENTINEL)]
    fuse_count = data[idx + len(FUSE_SENTINEL) + 1]
    base_offset = idx + len(FUSE_SENTINEL) + 2
    print(f"[patch_electron] Found Electron Fuse wire v{wire_version} ({fuse_count} slots) in {binary_path.name}")

    changed = False
    for name, enabled in fuses.items():
        slot = FUSE_INDEX.get(name)
        if slot is None or slot >= fuse_count:
            continue
        pos = base_offset + slot
        cur = data[pos]
        if cur == ord("r"):
            # Removed/locked fuse slot in binary
            continue
        desired = ord("1") if enabled else ord("0")
        if cur != desired:
            print(f"[patch_electron]   Fuse {name}: {chr(cur)} -> {chr(desired)}")
            data[pos] = desired
            changed = True

    if changed and not dry_run:
        binary_path.write_bytes(data)
    return changed


def find_electron_binaries(dist_dir: pathlib.Path) -> list[pathlib.Path]:
    candidates = [
        dist_dir / "electron.exe",
        dist_dir / "obox.exe",
        dist_dir / "electron",
        dist_dir / "obox",
        dist_dir / "Electron.app" / "Contents" / "Frameworks" / "Electron Framework.framework" / "Electron Framework",
    ]
    return [p for p in candidates if p.is_file()]


def cmd_fuses(dist_dir: pathlib.Path, dry_run: bool) -> int:
    cfg = load_json(CONFIG_PATH)
    fuses = cfg.get("fuses", {})
    binaries = find_electron_binaries(dist_dir)
    if not binaries:
        print(f"[patch_electron] No Electron binary found under {dist_dir}", file=sys.stderr)
        return 1
    for bin_path in binaries:
        patch_electron_fuses_binary(bin_path, fuses, dry_run=dry_run)
    return 0


def cmd_prune_dist(
    dist_dir: pathlib.Path,
    rust_addon: pathlib.Path | None,
    out_zip: pathlib.Path | None,
) -> int:
    cfg = load_json(CONFIG_PATH)
    kept = {loc.lower() for loc in cfg.get("keptLocales", ["en-US", "zh-CN", "ja"])}

    locales_dir = dist_dir / "locales"
    removed = 0
    if locales_dir.is_dir():
        for pak in locales_dir.glob("*.pak"):
            if pak.stem.lower() not in kept:
                pak.unlink()
                removed += 1
    print(f"[patch_electron] Pruned {removed} unused locale .pak file(s) from {dist_dir}")

    # Patch Electron Fuses on binary if present
    for bin_path in find_electron_binaries(dist_dir):
        patch_electron_fuses_binary(bin_path, cfg.get("fuses", {}), dry_run=False)

    # Bundle Rust obox-electron-fast native addon if provided
    if rust_addon and rust_addon.is_file():
        target_dir = dist_dir / "resources" / "obox-electron-fast"
        target_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(rust_addon, target_dir / rust_addon.name)
        print(f"[patch_electron] Bundled Rust fast-path addon -> {target_dir / rust_addon.name}")

    # Write provenance marker
    marker = dist_dir / "obox-electron.json"
    marker.write_text(
        json.dumps(
            {
                "distribution": "obox-electron",
                "electronVersion": cfg["electronVersion"],
                "chromiumVersion": cfg["chromiumVersion"],
                "nodeVersion": cfg["nodeVersion"],
                "optimizations": cfg["optimizations"],
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )

    if out_zip:
        out_zip.parent.mkdir(parents=True, exist_ok=True)
        if out_zip.exists():
            out_zip.unlink()
        zip_bin = shutil.which("zip") if os.name != "nt" else None
        if zip_bin:
            # Use native `zip -ryq` on Linux/macOS to preserve framework symlinks & executable bits
            subprocess.run([zip_bin, "-ryq", str(out_zip), "."], cwd=dist_dir, check=True)
        else:
            with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
                for item in sorted(dist_dir.rglob("*")):
                    if item.is_file():
                        zf.write(item, item.relative_to(dist_dir).as_posix())
        digest = sha256_file(out_zip)
        shasum_file = out_zip.parent / "SHASUMS256.txt"
        existing_lines: dict[str, str] = {}
        if shasum_file.is_file():
            for line in shasum_file.read_text(encoding="utf-8").splitlines():
                parts = line.split()
                if len(parts) == 2:
                    existing_lines[parts[1].lstrip("*")] = parts[0]
        existing_lines[out_zip.name] = digest
        shasum_file.write_text(
            "\n".join(f"{existing_lines[k]} *{k}" for k in sorted(existing_lines)) + "\n",
            encoding="utf-8",
        )
        print(f"[patch_electron] Packaged {out_zip.name} (sha256: {digest[:16]}...)")

    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="obox-electron source & binary patch manager")
    sub = parser.add_subparsers(dest="command", required=True)

    for name in ("apply", "check", "revert"):
        p = sub.add_parser(name)
        p.add_argument("--src", required=True, type=pathlib.Path, help="Path to Chromium `src/` or Electron repo root")

    sub.add_parser("verify-upstream", help="Dry-run verify all patches against upstream electron/electron")

    p_fuses = sub.add_parser("fuses", help="Apply Electron Fuses binary patch")
    p_fuses.add_argument("--dist", required=True, type=pathlib.Path)
    p_fuses.add_argument("--dry-run", action="store_true")

    p_prune = sub.add_parser("prune-dist", help="Prune locales, apply fuses, inject Rust addon, and repack zip")
    p_prune.add_argument("--dist", required=True, type=pathlib.Path)
    p_prune.add_argument("--rust-addon", type=pathlib.Path, default=None)
    p_prune.add_argument("--out-zip", type=pathlib.Path, default=None)

    args = parser.parse_args(argv)
    if args.command == "apply":
        return cmd_apply_or_check(args.src.resolve(), check_only=False)
    if args.command == "check":
        return cmd_apply_or_check(args.src.resolve(), check_only=True)
    if args.command == "revert":
        return cmd_revert(args.src.resolve())
    if args.command == "verify-upstream":
        return cmd_verify_upstream()
    if args.command == "fuses":
        return cmd_fuses(args.dist.resolve(), dry_run=args.dry_run)
    if args.command == "prune-dist":
        return cmd_prune_dist(args.dist.resolve(), args.rust_addon, args.out_zip)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
