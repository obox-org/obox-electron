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


    # 3b. Validate vendored Electron v45.8.3 source tree & applied obox patches
    electron_src = REPO_ROOT / "electron"
    assert electron_src.is_dir(), "Missing vendored electron/ source directory"
    assert (electron_src / "DEPS").is_file(), "Missing electron/DEPS"
    assert (electron_src / "build" / "args" / "obox_common.gn").is_file(), "Missing electron/build/args/obox_common.gn"
    assert "obox_common.gn" in (electron_src / "build" / "args" / "release.gn").read_text(encoding="utf-8")
    assert "SkiaGraphite" in (electron_src / "shell" / "browser" / "feature_list.cc").read_text(encoding="utf-8")
    assert "enable-zero-copy" in (electron_src / "shell" / "app" / "electron_main_delegate.cc").read_text(encoding="utf-8")
    assert "--concurrent-sparkplug" in (electron_src / "shell" / "renderer" / "electron_renderer_client.cc").read_text(encoding="utf-8")
    print("[verify_repo] Vendored Electron source tree & applied C++/GN patches OK.")

    # 4. Verify every patch applies cleanly against real upstream electron/electron
    subprocess.run(
        [sys.executable, str(REPO_ROOT / "scripts" / "patch_electron.py"), "verify-upstream"],
        check=True,
    )

    print("[verify_repo] ALL CHECKS PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
