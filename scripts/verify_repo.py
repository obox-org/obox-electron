#!/usr/bin/env python3
"""CI self-verification script for obox-electron."""

from __future__ import annotations

import json
import pathlib
import py_compile
import subprocess
import sys

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent


def main() -> int:
    # 1. Validate JSON configs
    cfg = json.loads((REPO_ROOT / "electron-config.json").read_text(encoding="utf-8"))
    series = json.loads((REPO_ROOT / "patches" / "series.json").read_text(encoding="utf-8"))
    assert cfg["upstreamTag"] == series["upstreamTag"], "upstreamTag mismatch"
    assert len(series["patches"]) >= 4, "Expected at least 4 patches"

    # 2. Validate Python syntax of all scripts
    for py_file in sorted((REPO_ROOT / "scripts").glob("*.py")):
        py_compile.compile(str(py_file), doraise=True)
        print(f"[verify_repo] Python syntax OK: {py_file.name}")

    # 3. Validate GN profiles exist
    for gn_name in ("obox_common.gn", "win-x64.gn", "win-arm64.gn", "mac-arm64.gn", "mac-x64.gn", "linux-x64.gn", "linux-arm64.gn"):
        p = REPO_ROOT / "gn" / gn_name
        assert p.is_file() and p.stat().st_size > 0, f"Missing GN profile: {gn_name}"
        print(f"[verify_repo] GN profile OK: gn/{gn_name}")

    # 4. Verify every patch applies cleanly against real upstream electron/electron
    subprocess.run(
        [sys.executable, str(REPO_ROOT / "scripts" / "patch_electron.py"), "verify-upstream"],
        check=True,
    )

    print("[verify_repo] ALL CHECKS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
