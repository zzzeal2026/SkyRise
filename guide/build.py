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
SOURCE = GUIDE_DIR / "WindowGuide.cs"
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


def compile_target() -> None:
    if not SOURCE.is_file():
        raise RuntimeError(f"找不到源文件: {SOURCE}")

    csc = resolve_csc()
    gac_paths = [resolve_gac_assembly(name) for name in GAC_ASSEMBLIES]
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)

    command = [
        str(csc),
        "/nologo",
        "/target:exe",
        "/platform:anycpu",
        "/optimize+",
        "/debug-",
        "/codepage:65001",
        "/utf8output",
        f"/out:{OUTPUT}",
        "/r:System.dll",
        "/r:System.Core.dll",
        "/r:System.Drawing.dll",
        "/r:System.Windows.Forms.dll",
    ]
    command.extend(f"/r:{assembly}" for assembly in gac_paths)
    command.append(str(SOURCE))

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
    if not OUTPUT.is_file() or OUTPUT.stat().st_size == 0:
        raise RuntimeError("csc 返回成功，但没有生成可执行文件")


def run_selftest() -> None:
    result = subprocess.run(
        [str(OUTPUT), "--selftest"],
        cwd=str(ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=20,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    if result.returncode != 0 or result.stdout != b"selftest-ok\n" or result.stderr:
        raise RuntimeError(
            "隔离自检失败: "
            f"exit={result.returncode}, stdout={result.stdout!r}, stderr={result.stderr!r}"
        )


def main() -> int:
    parser = argparse.ArgumentParser(description="构建 dist/skyrise-guide.exe")
    parser.add_argument(
        "--selftest",
        action="store_true",
        help="构建后运行 --selftest（会创建本程序自己的无激活测试窗，不读取其他窗口）",
    )
    args = parser.parse_args()

    try:
        compile_target()
        print(f"已生成 {OUTPUT}")
        if args.selftest:
            run_selftest()
            print("selftest-ok")
        return 0
    except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"错误: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
