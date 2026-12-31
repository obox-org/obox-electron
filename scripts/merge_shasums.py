#!/usr/bin/env python3
"""
Merge all custom Electron release `.zip` artifacts in a directory and generate a
canonical `@electron/get` / `electron-builder` compatible `SHASUMS256.txt`.
"""

from __future__ import annotations

import argparse
import hashlib
import pathlib
import sys


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Generate unified SHASUMS256.txt for obox-electron releases")
    parser.add_argument("--dir", required=True, type=pathlib.Path, help="Directory containing electron-*.zip artifacts")
    args = parser.parse_args(argv)

    target_dir = args.dir.resolve()
    zips = sorted(p for p in target_dir.glob("electron-*.zip") if p.is_file())
    if not zips:
        print(f"[merge_shasums] ERROR: No electron-*.zip artifacts found in {target_dir}", file=sys.stderr)
        return 1

    lines = []
    for z in zips:
        digest = sha256_file(z)
        lines.append(f"{digest} *{z.name}")
        print(f"[merge_shasums] {digest} *{z.name}")

    out_path = target_dir / "SHASUMS256.txt"
    out_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"[merge_shasums] Wrote {len(lines)} checksum(s) -> {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
