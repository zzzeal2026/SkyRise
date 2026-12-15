#!/usr/bin/env python3
"""Build and optional self-test for dist/skyrise-voice.exe."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
VOICE_DIR = ROOT / "voice"
DIST_DIR = ROOT / "dist"
SOURCE = VOICE_DIR / "SpeechBridge.cs"
OUTPUT = DIST_DIR / "skyrise-voice.exe"

CSC = Path(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe")
SPEECH_DLL = Path(
    r"C:\Windows\Microsoft.NET\assembly\GAC_MSIL\System.Speech"
    r"\v4.0_4.0.0.0__31bf3856ad364e35\System.Speech.dll"
)

CREATE_NO_WINDOW = 0x08000000 if os.name == "nt" else 0

TTS_HELPER_SOURCE = r'''using System;
using System.Speech.Synthesis;

internal static class SelftestTts
{
    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Length != 2)
        {
            return 2;
        }

        using (SpeechSynthesizer synth = new SpeechSynthesizer())
        {
            bool selected = false;
            foreach (InstalledVoice voice in synth.GetInstalledVoices())
            {
                if (voice.Enabled &&
                    voice.VoiceInfo != null &&
                    voice.VoiceInfo.Culture != null &&
                    string.Equals(voice.VoiceInfo.Culture.Name, "zh-CN", StringComparison.OrdinalIgnoreCase))
                {
                    synth.SelectVoice(voice.VoiceInfo.Name);
                    selected = true;
                    break;
                }
            }
            if (!selected)
            {
                return 3;
            }

            synth.Rate = -1;
            synth.SetOutputToWaveFile(args[0]);
            try
            {
                synth.Speak(args[1]);
            }
            finally
            {
                synth.SetOutputToNull();
            }
        }
        return 0;
    }
}
'''

SELFTEST_CASES = [
    ("把这个放到那个右边", ["这个", "那个"]),
    ("把这个放到那个下面", ["这个", "那个"]),
    ("把这个放到那个上面", ["这个", "那个"]),
    ("把这个放到那个左边", ["这个", "那个"]),
    ("把这个放到那个的右边", ["这个", "那个"]),
    ("放下面", []),
    ("改到下方", []),
    ("等等放下面", []),
    ("等等改到下方", []),
    ("停止", []),
    ("取消", []),
    ("移到左侧", []),
    ("向右移", []),
    ("往上放", []),
]


def compile_target(source: Path, output: Path) -> None:
    if not CSC.is_file():
        raise RuntimeError(f"找不到 csc.exe: {CSC}")
    if not SPEECH_DLL.is_file():
        raise RuntimeError(f"找不到 System.Speech.dll: {SPEECH_DLL}")
    if not source.is_file():
        raise RuntimeError(f"找不到源文件: {source}")

    output.parent.mkdir(parents=True, exist_ok=True)
    command = [
        str(CSC),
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
        f"/r:{SPEECH_DLL}",
        str(source),
    ]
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
    if not output.is_file():
        raise RuntimeError("csc 返回成功，但没有生成可执行文件")


def run_bridge(wav: Path) -> tuple[list[dict], bytes, str, float]:
    started = time.monotonic()
    result = subprocess.run(
        [str(OUTPUT), "--listen", "--wav", str(wav)],
        cwd=str(ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=15,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    elapsed = time.monotonic() - started
    stderr_text = result.stderr.decode("utf-8", errors="replace").strip()
    if result.returncode != 0:
        raise RuntimeError(
            f"听写进程退出码 {result.returncode}; stderr={stderr_text!r}; "
            f"stdout={result.stdout.decode('utf-8', errors='replace')!r}"
        )
    if result.stdout.startswith(b"\xef\xbb\xbf"):
        raise RuntimeError("stdout 含有 UTF-8 BOM")
    try:
        text = result.stdout.decode("utf-8", errors="strict")
    except UnicodeDecodeError as exc:
        raise RuntimeError(f"stdout 不是合法 UTF-8: {exc}") from exc

    events: list[dict] = []
    for line_number, line in enumerate(text.splitlines(), start=1):
        if not line:
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError as exc:
            raise RuntimeError(f"stdout 第 {line_number} 行不是合法 JSON: {line!r}") from exc
        if not isinstance(event, dict) or "type" not in event:
            raise RuntimeError(f"stdout 第 {line_number} 行缺少 type: {line!r}")
        events.append(event)

    if not events or events[0] != {"type": "ready"}:
        raise RuntimeError(f"首行必须是 ready，实际为: {events[:2]!r}")
    for event in events[1:]:
        event_type = event.get("type")
        if event_type not in {"partial", "final", "error"}:
            raise RuntimeError(f"出现未知事件类型: {event!r}")
        if event_type == "partial" and not isinstance(event.get("text"), str):
            raise RuntimeError(f"partial 缺少 text: {event!r}")
    return events, result.stdout, stderr_text, elapsed


def validate_final(events: list[dict], expected_text: str, expected_words: list[str]) -> dict:
    finals = [event for event in events if event.get("type") == "final"]
    if len(finals) != 1:
        raise RuntimeError(f"期望 1 个 final，实际事件为: {events!r}")
    final = finals[0]
    if final.get("text") != expected_text:
        raise RuntimeError(f"识别文本不符: 期望 {expected_text!r}，实际 {final.get('text')!r}")
    mentions = final.get("mentions")
    if not isinstance(mentions, list):
        raise RuntimeError(f"final 缺少 mentions 数组: {final!r}")
    words = [item.get("word") for item in mentions if isinstance(item, dict)]
    if words != expected_words:
        raise RuntimeError(f"mentions 词序列不符: 期望 {expected_words!r}，实际 {words!r}; {final!r}")

    previous_end = -1
    for item in mentions:
        if not isinstance(item, dict):
            raise RuntimeError(f"mention 不是对象: {item!r}")
        start = item.get("start")
        end = item.get("end")
        if not isinstance(start, int) or not isinstance(end, int):
            raise RuntimeError(f"mention 时间不是整数毫秒: {item!r}")
        if start < 0 or end <= start or end > 12000:
            raise RuntimeError(f"mention 时间区间无效: {item!r}")
        if start < previous_end:
            raise RuntimeError(f"mentions 时间不是单调递增: {mentions!r}")
        previous_end = end

    confidence = final.get("confidence")
    if confidence is not None:
        if not isinstance(confidence, (int, float)) or not 0.0 <= float(confidence) <= 1.0:
            raise RuntimeError(f"confidence 不在 0..1: {confidence!r}")
    return final


def run_selftest() -> None:
    pid = os.getpid()
    tts_source = DIST_DIR / f"selftest_{pid}_tts.cs"
    tts_exe = DIST_DIR / f"selftest_{pid}_tts.exe"
    wav_path = DIST_DIR / f"selftest_{pid}.wav"
    padded_wav_path = DIST_DIR / f"selftest_{pid}_padded.wav"
    cleanup_paths = [tts_source, tts_exe, wav_path, padded_wav_path]

    try:
        tts_source.write_text(TTS_HELPER_SOURCE, encoding="utf-8", newline="\n")
        compile_target(tts_source, tts_exe)

        for index, (text, expected_words) in enumerate(SELFTEST_CASES, start=1):
            tts_result = subprocess.run(
                [str(tts_exe), str(wav_path), text],
                cwd=str(ROOT),
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=30,
                creationflags=CREATE_NO_WINDOW,
                check=False,
            )
            if tts_result.returncode != 0:
                stderr_text = tts_result.stderr.decode("utf-8", errors="replace").strip()
                raise RuntimeError(
                    f".NET 本地 TTS 合成失败，退出码 {tts_result.returncode}: {stderr_text}"
                )
            if not wav_path.is_file() or wav_path.stat().st_size == 0:
                raise RuntimeError("TTS 未生成 WAV 测试文件")

            events, _raw, stderr_text, elapsed = run_bridge(wav_path)
            if elapsed > 14.0:
                raise RuntimeError(f"测试进程总耗时 {elapsed:.2f}s，超过预期上限")
            final_event = validate_final(events, text, expected_words)
            final_text = json.dumps(final_event, ensure_ascii=False)
            print(f"[{index:02d}/{len(SELFTEST_CASES)}] {text} -> {final_text} ({elapsed:.2f}s)")
            if stderr_text:
                print(f"    stderr: {stderr_text}")

        # 只给 --wav、不写 --listen 时也应只读测试音频，不得打开麦克风。
        tts_result = subprocess.run(
            [str(tts_exe), str(wav_path), "把这个放到那个右边"],
            cwd=str(ROOT),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=30,
            creationflags=CREATE_NO_WINDOW,
            check=False,
        )
        if tts_result.returncode != 0:
            raise RuntimeError(".NET 本地 TTS 合成失败")
        direct = subprocess.run(
            [str(OUTPUT), "--wav", str(wav_path)],
            cwd=str(ROOT),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=15,
            creationflags=CREATE_NO_WINDOW,
            check=False,
        )
        if direct.returncode != 0 or direct.stdout.startswith(b"\xef\xbb\xbf"):
            raise RuntimeError("仅 --wav 模式执行失败")
        direct_text = direct.stdout.decode("utf-8", errors="strict")
        direct_events = [json.loads(line) for line in direct_text.splitlines() if line]
        base_final = validate_final(direct_events, "把这个放到那个右边", ["这个", "那个"])
        print("仅 --wav 模式验证通过")

        # 在 WAV 前加入 500 ms 静音，验证 mentions 相对 ready 的毫秒时间随音频起点一起移动。
        with wave.open(str(wav_path), "rb") as source_wave:
            params = source_wave.getparams()
            frames = source_wave.readframes(source_wave.getnframes())
        silence_bytes = params.sampwidth * params.nchannels * int(params.framerate * 0.5)
        with wave.open(str(padded_wav_path), "wb") as padded_wave:
            padded_wave.setparams(params)
            padded_wave.writeframes((b"\x00" * silence_bytes) + frames + (b"\x00" * silence_bytes))

        padded_events, _raw, _stderr, _elapsed = run_bridge(padded_wav_path)
        padded_final = validate_final(padded_events, "把这个放到那个右边", ["这个", "那个"])
        base_mentions = base_final["mentions"]
        padded_mentions = padded_final["mentions"]
        if len(base_mentions) != len(padded_mentions):
            raise RuntimeError("前导静音前后 mentions 数量不一致")
        for before, after in zip(base_mentions, padded_mentions):
            if before["word"] != after["word"]:
                raise RuntimeError(f"前导静音前后词不一致: {before!r} / {after!r}")
            start_delta = after["start"] - before["start"]
            end_delta = after["end"] - before["end"]
            if abs(start_delta - 500) > 20 or abs(end_delta - 500) > 20:
                raise RuntimeError(
                    f"mentions 未随 500 ms 前导静音平移: {before!r} -> {after!r}"
                )
        print("500 ms 前导静音时间偏移验证通过")
    finally:
        for path in cleanup_paths:
            try:
                if path.is_file():
                    path.unlink()
            except OSError:
                pass


def main() -> int:
    parser = argparse.ArgumentParser(description="编译 SkyRise 本地中文听写辅助进程")
    parser.add_argument("--selftest", action="store_true", help="编译后用 .NET 本地 TTS 合成 WAV 自测")
    args = parser.parse_args()

    try:
        compile_target(SOURCE, OUTPUT)
        print(f"已生成 {OUTPUT}")
        if args.selftest:
            run_selftest()
        return 0
    except Exception as exc:
        print(f"构建失败: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
