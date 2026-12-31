#!/usr/bin/env python3
"""Packs npm/ + verified release SHASUMS256 into obox-electron-<version>.tgz for direct npm installation."""

from __future__ import annotations

import argparse
import json
import pathlib
import shutil
import subprocess
import tempfile

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def parse_shasums(shasums_path: pathlib.Path) -> dict[str, str]:
    out: dict[str, str] = {}
    if not shasums_path.is_file():
        return out
    for line in shasums_path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            continue
        digest, name = parts[0].strip(), parts[1].strip().lstrip("*")
        out[name] = digest
    return out


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--release-dir", type=pathlib.Path, required=True)
    parser.add_argument("--tag", default=None)
    args = parser.parse_args()

    release_dir = args.release_dir.resolve()
    cfg = json.loads((REPO_ROOT / "obox-electron.json").read_text(encoding="utf-8"))
    version = cfg["version"]
    release_tag = args.tag or f"v{version}"

    checksums = parse_shasums(release_dir / "SHASUMS256.txt")

    with tempfile.TemporaryDirectory(prefix="obox-electron-npm-") as tmp:
        stage = pathlib.Path(tmp) / "pkg"
        shutil.copytree(REPO_ROOT / "npm", stage)

        for doc in ("LICENSE", "README.md"):
            src = REPO_ROOT / doc
            if src.is_file():
                shutil.copy2(src, stage / doc)

        pkg_json_path = stage / "package.json"
        pkg = json.loads(pkg_json_path.read_text(encoding="utf-8"))
        # Expose base Electron semver ("45.8.3") in package.json version so electron-vite,
        # electron-builder, and node-abi natively enable Electron 45 (ESM + Node 22/24) support.
        pkg["version"] = cfg["electronVersion"]
        pkg.setdefault("oboxElectron", {})["version"] = version
        pkg["oboxElectron"]["releaseTag"] = release_tag
        pkg["oboxElectron"]["electronVersion"] = cfg["electronVersion"]
        pkg_json_path.write_text(json.dumps(pkg, indent=2) + "\n", encoding="utf-8")

        (stage / "checksums.json").write_text(
            json.dumps(checksums, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )

        subprocess.run(
            ["npm", "pack", "--pack-destination", str(release_dir)],
            cwd=stage,
            check=True,
        )

    packed = release_dir / f"obox-electron-{cfg['electronVersion']}.tgz"
    tgz = release_dir / f"obox-electron-{version}.tgz"
    if packed.is_file() and packed != tgz:
        packed.replace(tgz)
    if not tgz.is_file():
        raise SystemExit(f"[pack_npm_package] Expected {tgz} not created!")
    print(f"[pack_npm_package] Created {tgz} ({tgz.stat().st_size} bytes, {len(checksums)} checksums)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
