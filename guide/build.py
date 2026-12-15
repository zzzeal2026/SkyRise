#!/usr/bin/env python3
"""Build dist/skyrise-guide.exe with the .NET Framework 4.x csc.exe."""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GUIDE_DIR = ROOT / "guide"
DIST_DIR = ROOT / "dist"
SOURCES = [GUIDE_DIR / "WindowGuide.cs", GUIDE_DIR / "Monitor.cs"]
OUTPUT = DIST_DIR / "skyrise-guide.exe"

CSC_CANDIDATES = [
    Path(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"),
    Path(r"C:\Windows\Microsoft.NET\Framework\v4.0.30319\csc.exe"),
]
GAC_MSIL = Path(r"C:\Windows\Microsoft.NET\assembly\GAC_MSIL")
GAC_ASSEMBLIES = ["UIAutomationClient", "UIAutomationTypes", "WindowsBase"]
CREATE_NO_WINDOW = 0x08000000 if os.name == "nt" else 0


def resolve_csc() -> Path:
    for candidate in CSC_CANDIDATES:
        if candidate.is_file():
            return candidate
    raise RuntimeError("找不到 .NET Framework 4.x 内置 csc.exe")


def resolve_gac_assembly(name: str) -> Path:
    directory = GAC_MSIL / name
    matches = sorted(directory.glob("v4.0_*/*.dll")) if directory.is_dir() else []
    if not matches:
        raise RuntimeError(f"找不到 GAC 程序集: {name}")
    return matches[0]


def compile_target(output: Path = OUTPUT, *, isolated: bool = False) -> None:
    for source in SOURCES:
        if not source.is_file():
            raise RuntimeError(f"找不到源文件: {source}")

    csc = resolve_csc()
    gac_paths = [resolve_gac_assembly(name) for name in GAC_ASSEMBLIES]
    output.parent.mkdir(parents=True, exist_ok=True)

    command = [
        str(csc),
        "/nologo",
        "/target:exe",
        "/platform:anycpu",
        "/optimize+",
        "/debug-",
        "/codepage:65001",
        "/utf8output",
        f"/out:{output}",
        "/r:System.dll",
        "/r:System.Core.dll",
        "/r:System.Drawing.dll",
        "/r:System.Windows.Forms.dll",
    ]
    if isolated:
        if output.resolve() == OUTPUT.resolve():
            raise ValueError("Isolated test builds cannot replace the application helper")
        command.append("/define:SKYRISE_ISOLATED_WINDOW")
    command.extend(f"/r:{assembly}" for assembly in gac_paths)
    command.extend(str(source) for source in SOURCES)

    result = subprocess.run(
        command,
        cwd=str(ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        check=False,
    )
    output_text = result.stdout.decode("utf-8", errors="replace").strip()
    if result.returncode != 0:
        if output_text:
            print(output_text, file=sys.stderr)
        raise RuntimeError(f"csc 编译失败，退出码 {result.returncode}")
    if not output.is_file() or output.stat().st_size == 0:
        raise RuntimeError("csc 返回成功，但没有生成可执行文件")


def run_selftest(flag: str, expected: str, timeout: int = 20) -> None:
    result = subprocess.run(
        [str(OUTPUT), flag],
        cwd=str(ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    if result.returncode != 0 or result.stdout != (expected + "\n").encode("ascii") or result.stderr:
        raise RuntimeError(
            f"{flag} 隔离自检失败: "
            f"exit={result.returncode}, stdout={result.stdout!r}, stderr={result.stderr!r}"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="构建 dist/skyrise-guide.exe")
    parser.add_argument(
        "--selftest",
        action="store_true",
        help="构建后运行 --selftest（仅使用本程序自己的无激活测试窗）",
    )
    parser.add_argument(
        "--watch-selftest",
        action="store_true",
        help="构建后运行 --watch-selftest（仅使用本程序自己的无激活测试窗）",
    )
    args = parser.parse_args()

    try:
        compile_target()
        print(f"已生成 {OUTPUT}")
        if args.selftest:
            run_selftest("--selftest", "selftest-ok")
            print("selftest-ok")
        if args.watch_selftest:
            run_selftest("--watch-selftest", "watch-selftest-ok", timeout=25)
            print("watch-selftest-ok")
        return 0
    except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"错误: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
