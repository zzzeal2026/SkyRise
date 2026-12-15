"""Build the Windows portable application. No cloud account or Node required."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"


def run(*args: str, **kwargs) -> None:
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true", help="Use the local Cargo cache only")
    parser.add_argument("--verify", action="store_true", help="Also run hidden WebView2 and synthesized speech tests")
    options = parser.parse_args()
    if os.name != "nt":
        raise SystemExit("This packaging script targets Windows x64. For the sandbox use cargo run -- --serve 0.")
    DIST.mkdir(exist_ok=True)
    run("cargo", "build", "--locked", "--release", *(["--offline"] if options.offline else []),
        env={**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target")})
    shutil.copyfile(ROOT / "target/release/skyrise.exe", DIST / "skyrise.exe")
    run(sys.executable, "-X", "utf8", "voice/build.py", *(["--selftest"] if options.verify else []))
    run(sys.executable, "-X", "utf8", "guide/build.py")
    if options.verify:
        result = subprocess.run([str(DIST / "skyrise.exe"), "--smoke-desktop"], cwd=ROOT, timeout=25,
                                check=True, capture_output=True, text=True)
        if "PASS:" not in result.stdout:
            raise RuntimeError("Native smoke test did not confirm a successful round trip")
        print(result.stdout.strip())
        run(sys.executable, "-X", "utf8", "tools/voice-flow.py")
        guide = subprocess.run([str(DIST / "skyrise-guide.exe"), "--selftest"], cwd=ROOT, timeout=20,
                               check=True, capture_output=True)
        if guide.stdout.strip() != b"selftest-ok":
            raise RuntimeError("Window guide self-test did not return the success marker")
        print("PASS: guide, isolated WinForms UIA lookup and overlay")
        watched = subprocess.run([str(DIST / "skyrise-guide.exe"), "--watch-selftest"], cwd=ROOT,
                                 timeout=30, capture_output=True, check=True)
        if watched.stdout.strip() != b"watch-selftest-ok":
            raise RuntimeError("Window watcher did not verify the expected checkbox state")
        print("PASS: window watcher, isolated change and read-back")
        run(sys.executable, "-X", "utf8", "tools/window-flow.py", str(DIST / "skyrise.exe"), timeout=40)
    package = DIST / "SkyRise-0.2.0-windows-x64.zip"
    with ZipFile(package, "w", ZIP_DEFLATED, compresslevel=9) as archive:
        for name in ("skyrise.exe", "skyrise-voice.exe", "skyrise-guide.exe"):
            archive.write(DIST / name, "SkyRise/" + name)
        archive.write(ROOT / "docs/QUICKSTART.txt", "SkyRise/QUICKSTART.txt")
        archive.write(ROOT / "LICENSE", "SkyRise/LICENSE")
    print(package)


if __name__ == "__main__":
    main()
