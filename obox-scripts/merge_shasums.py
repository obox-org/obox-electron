#!/usr/bin/env python3
"""Merges per-platform checksum files and hashes all release zip/node files into SHASUMS256.txt."""

from __future__ import annotations

import argparse
import hashlib
import pathlib


def sha256_file(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--dir", type=pathlib.Path, required=True)
    args = parser.parse_args()

    root = args.dir.resolve()
    entries: dict[str, str] = {}
    for p in sorted(root.iterdir()):
        if not p.is_file():
            continue
        if p.name.startswith("SHASUMS256"):
            continue
        if p.suffix in {".zip", ".node", ".tgz"}:
            entries[p.name] = sha256_file(p)

    # Remove per-platform shard checksums so release stays clean
    for shard in root.glob("SHASUMS256-*.txt"):
        shard.unlink()

    lines = [f"{digest} *{name}\n" for name, digest in sorted(entries.items())]
    out = root / "SHASUMS256.txt"
    out.write_text("".join(lines), encoding="utf-8")
    print(f"[merge_shasums] Wrote {out} with {len(lines)} artifact entries:")
    for line in lines:
        print(" ", line.strip())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
