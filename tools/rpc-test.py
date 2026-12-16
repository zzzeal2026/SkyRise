#!/usr/bin/env python3
"""SkyRise 0.2 的隔离 App Server RPC 黑盒验收。

只使用 Windows 自带 .NET csc 编译临时目录中的 fake-codex.exe，
通过本地回环 HTTP 访问 --serve 0 的 SkyRise，不联网、不访问 UI、麦克风或凭证。
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from http.client import HTTPConnection
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
FAKE_SOURCE = ROOT / "tools" / "fixtures" / "fake-codex.cs"
PLAN_RIGHT = "把这个放到那个右边"
PLAN_BELOW = "把这个放到那个下面"
CREATE_NO_WINDOW = 0x08000000
ORIGIN_RE = re.compile(r"http://127\.0\.0\.1:\d+")


class AcceptanceError(RuntimeError):
    pass


def check(condition: bool, message: str) -> None:
    if not condition:
        raise AcceptanceError(message)


def find_csc() -> Path:
    windir = Path(os.environ.get("WINDIR", r"C:\Windows"))
    for candidate in (
        windir / "Microsoft.NET" / "Framework64" / "v4.0.30319" / "csc.exe",
        windir / "Microsoft.NET" / "Framework" / "v4.0.30319" / "csc.exe",
    ):
        if candidate.is_file():
            return candidate
    raise AcceptanceError("找不到 .NET 内置 csc.exe")


# 所有子进程都使用参数列表启动，不经过 shell；case 标记只进入 HTTP JSON 正文。
def compile_fake(work: Path) -> Path:
    check(FAKE_SOURCE.is_file(), f"找不到 fake-codex 源码: {FAKE_SOURCE}")
    csc = find_csc()
    source = work / "fake-codex.cs"
    exe = work / "fake-codex.exe"
    shutil.copyfile(FAKE_SOURCE, source)
    command = [
        str(csc),
        "/nologo",
        "/target:exe",
        "/platform:anycpu",
        "/optimize+",
        "/debug-",
        "/codepage:65001",
        "/utf8output",
        f"/out:{exe}",
        "/r:System.dll",
        "/r:System.Core.dll",
        "/r:System.Web.Extensions.dll",
        str(source),
    ]
    result = subprocess.run(
        command,
        cwd=str(work),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=120,
        creationflags=CREATE_NO_WINDOW,
        check=False,
    )
    output = result.stdout.decode("utf-8", errors="replace").strip()
    check(
        result.returncode == 0 and exe.is_file(),
        f"csc 编译 fake-codex 失败（退出码 {result.returncode}）: {output}",
    )
    return exe


def _kernel32() -> Any:
    from ctypes import wintypes

    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.OpenProcess.restype = wintypes.HANDLE
    kernel32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
    kernel32.GetExitCodeProcess.restype = wintypes.BOOL
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.CloseHandle.restype = wintypes.BOOL
    return kernel32


def process_alive(pid: int) -> bool:
    if os.name != "nt" or pid <= 0:
        return False
    from ctypes import wintypes

    kernel32 = _kernel32()
    handle = kernel32.OpenProcess(0x1000, False, pid)
    if not handle:
        return False
    try:
        code = wintypes.DWORD()
        if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
            return False
        return code.value == 259
    finally:
        kernel32.CloseHandle(handle)


class FakeLog:
    def __init__(self, path: Path) -> None:
        self.path = path

    def read(self) -> list[dict[str, Any]]:
        if not self.path.is_file():
            return []
        data = self.path.read_bytes()
        entries: list[dict[str, Any]] = []
        for raw in data.split(b"\n")[:-1]:
            if not raw.strip():
                continue
            try:
                value = json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError) as exc:
                raise AcceptanceError(f"fake-codex 日志损坏: {exc}") from exc
            if isinstance(value, dict):
                entries.append(value)
        return entries

    def wait_for(self, predicate: Any, timeout: float, description: str) -> list[dict[str, Any]]:
        deadline = time.monotonic() + timeout
        while True:
            entries = self.read()
            if predicate(entries):
                return entries
            if time.monotonic() >= deadline:
                raise AcceptanceError(f"等待 fake-codex 超时: {description}")
            time.sleep(0.02)


class Api:
    def __init__(self, origin: str) -> None:
        parsed = urllib.parse.urlsplit(origin)
        try:
            port = parsed.port
        except ValueError as exc:
            raise AcceptanceError(f"非法本地地址: {origin!r}") from exc
        check(
            parsed.scheme == "http" and parsed.hostname == "127.0.0.1" and port is not None,
            f"SkyRise 首行不是本地回环地址: {origin!r}",
        )
        self.origin = origin
        self.host = parsed.hostname
        self.port = port
        self.token = self._load_token()
        self.headers = {
            "X-SkyRise": self.token,
            "Origin": self.origin,
            "Content-Type": "application/json",
        }

    def _load_token(self) -> str:
        connection = HTTPConnection(self.host, self.port, timeout=15)
        try:
            connection.request("GET", "/")
            response = connection.getresponse()
            body = response.read()
            status = response.status
        finally:
            connection.close()
        check(status == 200, f"GET / 返回 HTTP {status}")
        document = body.decode("utf-8", errors="strict")
        match = re.search(r'name="skyrise"\s+content="([0-9a-fA-F]+)"', document)
        check(match is not None, "首页缺少 X-SkyRise 令牌")
        return match.group(1)

    def post(self, path: str, payload: dict[str, Any], timeout: float = 15.0) -> dict[str, Any]:
        body = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        connection = HTTPConnection(self.host, self.port, timeout=timeout)
        try:
            connection.request("POST", path, body=body, headers=self.headers)
            response = connection.getresponse()
            data = response.read()
            status = response.status
        except OSError as exc:
            raise AcceptanceError(f"POST {path} 失败: {exc}") from exc
        finally:
            connection.close()
        if status != 200:
            preview = data[:300].decode("utf-8", errors="replace")
            raise AcceptanceError(f"POST {path} 返回 HTTP {status}: {preview!r}")
        try:
            value = json.loads(data.decode("utf-8", errors="strict"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise AcceptanceError(f"POST {path} 不是合法 JSON: {exc}") from exc
        check(isinstance(value, dict), f"POST {path} 应返回 JSON 对象，实际 {value!r}")
        return value


class Page:
    def __init__(self, api: Api, client: str) -> None:
        self.api = api
        self.client = client
        self.seq = 0

    def next_seq(self) -> int:
        self.seq += 1
        return self.seq

    def _use_seq(self, seq: int | None) -> int:
        if seq is None:
            return self.next_seq()
        self.seq = max(self.seq, seq)
        return seq

    def plan(
        self,
        text: str = PLAN_RIGHT,
        *,
        seq: int | None = None,
        version: int = 1,
        timeout: float = 15.0,
    ) -> dict[str, Any]:
        number = self._use_seq(seq)
        return self.api.post(
            "/plan",
            {
                "client": self.client,
                "seq": number,
                "version": version,
                "backend": "server",
                "source": "A",
                "anchor": "B",
                "text": text,
            },
            timeout=timeout,
        )

    def confirm(self, ticket: str, seq: int, version: int = 1) -> dict[str, Any]:
        return self.api.post(
            "/confirm",
            {
                "client": self.client,
                "seq": seq,
                "version": version,
                "ticket": ticket,
            },
            timeout=10.0,
        )

    def stop(self, seq: int | None = None) -> dict[str, Any]:
        number = self._use_seq(seq)
        return self.api.post("/stop", {"client": self.client, "seq": number}, timeout=10.0)

    def reset(self, seq: int | None = None) -> dict[str, Any]:
        number = self._use_seq(seq)
        return self.api.post("/reset", {"client": self.client, "seq": number}, timeout=10.0)


class Harness:
    def __init__(self, binary: Path, fake_exe: Path, work: Path) -> None:
        self.binary = binary
        self.fake_exe = fake_exe
        self.work = work
        self.log_path = work / "fake-codex.log"
        self.log = FakeLog(self.log_path)
        self.stderr_path = work / "skyrise-stderr.log"
        self.stderr_file: Any = None
        self.proc: subprocess.Popen[bytes] | None = None
        self.api: Api | None = None

    def start(self) -> None:
        env = os.environ.copy()
        for key in list(env):
            upper = key.upper()
            if upper.endswith("_API_KEY") or upper in {
                "DEEPSEEK_API_KEY",
                "OPENAI_API_KEY",
                "CODEX_API_KEY",
                "CODEX_HOME",
                "SKYRISE_EVAL_BACKEND",
            }:
                env.pop(key, None)
        env["SKYRISE_CODEX_EXE"] = str(self.fake_exe.resolve())
        env["SKYRISE_FAKE_LOG"] = str(self.log_path.resolve())
        env["TEMP"] = str(self.work)
        env["TMP"] = str(self.work)
        env["TMPDIR"] = str(self.work)

        self.stderr_file = open(self.stderr_path, "wb")
        self.proc = subprocess.Popen(
            [str(self.binary), "--serve", "0"],
            cwd=str(self.work),
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=self.stderr_file,
            creationflags=CREATE_NO_WINDOW,
        )
        box: dict[str, Any] = {}

        def read_origin() -> None:
            try:
                box["line"] = self.proc.stdout.readline()
            except Exception as exc:  # noqa: BLE001 - surfaced below
                box["error"] = exc

        reader = threading.Thread(target=read_origin, daemon=True)
        reader.start()
        reader.join(15.0)
        if reader.is_alive():
            raise AcceptanceError("SkyRise 15 秒内没有输出监听地址")
        if "error" in box:
            raise AcceptanceError(f"读取 SkyRise 首行失败: {box['error']!r}")
        raw = box.get("line", b"")
        if not raw:
            raise AcceptanceError("SkyRise 启动后立即退出\n" + self.stderr_tail())
        origin = raw.decode("utf-8", errors="strict").strip()
        check(ORIGIN_RE.fullmatch(origin) is not None, f"SkyRise 首行不是监听地址: {origin!r}")

        def drain_stdout() -> None:
            try:
                while self.proc.stdout.read(4096):
                    pass
            except Exception:
                pass

        threading.Thread(target=drain_stdout, daemon=True).start()
        self.api = Api(origin)

    def stderr_tail(self, limit: int = 2000) -> str:
        try:
            if self.stderr_file is not None:
                self.stderr_file.flush()
        except Exception:
            pass
        try:
            text = self.stderr_path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return ""
        return text[-limit:].strip()

    def _fake_pids(self) -> set[int]:
        found: set[int] = set()
        try:
            if self.log_path.is_file():
                text = self.log_path.read_text(encoding="utf-8", errors="ignore")
                for match in re.finditer(r'"pid":(\d+)', text):
                    pid = int(match.group(1))
                    if pid > 0 and pid != os.getpid():
                        found.add(pid)
        except OSError:
            pass
        return found

    def close(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            try:
                self.proc.terminate()
            except OSError:
                pass
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                try:
                    self.proc.kill()
                except OSError:
                    pass
                try:
                    self.proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
        if self.proc is not None and self.proc.stdout is not None:
            try:
                self.proc.stdout.close()
            except OSError:
                pass

        pids = self._fake_pids()
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and any(process_alive(pid) for pid in pids):
            time.sleep(0.05)
        # SkyRise owns the child process tree. Don't try to kill by a PID read
        # from a log; exercise and verify the application's own cleanup path.
        check(not any(process_alive(pid) for pid in pids), "模拟服务没有随宿主退出")
        if self.stderr_file is not None:
            try:
                self.stderr_file.close()
            except OSError:
                pass


def expect_rejected(response: dict[str, Any], label: str) -> None:
    check(isinstance(response, dict), f"{label}: 响应不是 JSON 对象")
    check("error" in response, f"{label}: 应返回 error，实际 {response!r}")
    check(
        "plan" not in response and "ticket" not in response and "commit" not in response,
        f"{label}: 错误响应不应包含 plan、ticket 或 commit: {response!r}",
    )
    error = response.get("error")
    check(isinstance(error, str) and bool(error.strip()), f"{label}: error 应为非空字符串")


def expect_plan(
    response: dict[str, Any],
    side: str,
    reused: bool | None,
    label: str,
) -> tuple[dict[str, Any], str]:
    check("error" not in response, f"{label}: 不应返回 error: {response!r}")
    plan = response.get("plan")
    check(isinstance(plan, dict), f"{label}: 响应缺少 plan 对象")
    check(plan.get("source") == "A" and plan.get("anchor") == "B", f"{label}: plan 绑定应为 A/B: {plan!r}")
    check(plan.get("side") == side, f"{label}: plan.side 应为 {side}: {plan!r}")
    if "rev" in plan:
        check(plan["rev"] == 1, f"{label}: plan.rev 应为 1: {plan!r}")
    if "action" in plan:
        check(plan["action"] == "move", f"{label}: plan.action 应为 move: {plan!r}")
    check(response.get("backend") == "server", f"{label}: backend 应为 server: {response!r}")
    check(type(response.get("reused")) is bool, f"{label}: reused 应为布尔值: {response!r}")
    if reused is not None:
        check(response["reused"] is reused, f"{label}: reused 应为 {reused}: {response!r}")
    ms = response.get("ms")
    check(type(ms) in (int, float) and ms >= 0, f"{label}: ms 应为非负数: {response!r}")
    ticket = response.get("ticket")
    check(isinstance(ticket, str) and len(ticket) >= 8, f"{label}: 缺少有效 ticket: {response!r}")
    return plan, ticket


def expect_commit(response: dict[str, Any], plan: dict[str, Any], label: str) -> None:
    check("error" not in response, f"{label}: 不应返回 error: {response!r}")
    check(response.get("commit") == plan, f"{label}: commit 与 plan 不一致: {response!r}")


def entries_since(log: FakeLog, mark: int) -> list[dict[str, Any]]:
    return log.read()[mark:]


def assert_handshake(entries: list[dict[str, Any]]) -> None:
    by_pid: dict[int, list[dict[str, Any]]] = {}
    for entry in entries:
        pid = entry.get("pid")
        if isinstance(pid, int):
            by_pid.setdefault(pid, []).append(entry)
    candidates = []
    for pid, items in by_pid.items():
        kinds = [item.get("kind") for item in items]
        if "thread/start" in kinds and "turn/start" in kinds:
            candidates.append((pid, kinds))
    check(bool(candidates), "fake-codex 日志中没有 thread/start 和 turn/start")
    pid, kinds = candidates[0]
    for required in ("initialize", "initialized", "thread/start", "turn/start"):
        check(required in kinds, f"fake-codex pid={pid} 缺少 {required}: {kinds}")
    check(
        kinds.index("initialize") < kinds.index("initialized") < kinds.index("thread/start") < kinds.index("turn/start"),
        f"fake-codex pid={pid} 握手/线程顺序错误: {kinds}",
    )
    if "item/completed" in kinds and "turn/completed" in kinds:
        check(
            kinds.index("item/completed") < kinds.index("turn/completed"),
            f"fake-codex pid={pid} item/completed 早于 turn/completed: {kinds}",
        )


def test_reuse(harness: Harness) -> None:
    page = Page(harness.api, "page-reuse-0001")
    mark = len(harness.log.read())
    first = page.plan(PLAN_RIGHT)
    plan1, ticket1 = expect_plan(first, "right", False, "同页首次 plan")
    assert_handshake(harness.log.read())
    first_entries = entries_since(harness.log, mark)
    thread_starts = [entry for entry in first_entries if entry.get("kind") == "thread/start"]
    turn_starts = [entry for entry in first_entries if entry.get("kind") == "turn/start"]
    check(len(thread_starts) == 1, f"同页首次应只调用一次 thread/start，实际 {len(thread_starts)}")
    check(len(turn_starts) == 1, f"同页首次应只调用一次 turn/start，实际 {len(turn_starts)}")
    thread_id = thread_starts[0].get("threadId")
    check(bool(thread_id) and turn_starts[0].get("threadId") == thread_id, "首次 turn/start 未使用 thread/start 的线程")
    check(turn_starts[0].get("pid") == thread_starts[0].get("pid"), "首次调用跨越了 fake-codex 进程")

    expect_commit(page.confirm(ticket1, 1), plan1, "同页首次 confirm")
    expect_rejected(page.confirm(ticket1, 1), "重复 confirm")

    mark = len(harness.log.read())
    second = page.plan(PLAN_BELOW)
    plan2, ticket2 = expect_plan(second, "below", True, "同页第二次 plan")
    second_entries = entries_since(harness.log, mark)
    check(
        not [entry for entry in second_entries if entry.get("kind") == "thread/start"],
        "同页第二次不应再次调用 thread/start",
    )
    second_turns = [entry for entry in second_entries if entry.get("kind") == "turn/start"]
    check(len(second_turns) == 1, f"同页第二次应只调用一次 turn/start，实际 {len(second_turns)}")
    check(second_turns[0].get("threadId") == thread_id, "同页第二次没有复用原线程")
    check(second_turns[0].get("pid") == turn_starts[0].get("pid"), "同页第二次更换了 fake-codex 进程")
    check(
        second_turns[0].get("threadStarts") == turn_starts[0].get("threadStarts"),
        "fake-codex 线程计数在复用后发生变化",
    )
    check(
        second_turns[0].get("turnStarts") != turn_starts[0].get("turnStarts"),
        "fake-codex 没有统计到第二次 turn/start",
    )
    check(ticket2 != ticket1, "两次 plan 的 ticket 不应相同")
    expect_commit(page.confirm(ticket2, 2), plan2, "同页第二次 confirm")
    expect_rejected(page.confirm(ticket2, 2), "同页第二次重复 confirm")
    print("PASS reuse: 首次 reused=false、二次 reused=true，假进程实测 1 次 thread/start、2 次 turn/start")


def test_cross_page(harness: Harness) -> None:
    page_x = Page(harness.api, "page-cross-x-0001")
    page_y = Page(harness.api, "page-cross-y-0001")

    mark = len(harness.log.read())
    response_x = page_x.plan(PLAN_RIGHT)
    plan_x, ticket_x = expect_plan(response_x, "right", False, "跨页 X 首次 plan")
    entries_x = entries_since(harness.log, mark)
    thread_x = next((e.get("threadId") for e in entries_x if e.get("kind") == "turn/start"), None)
    check(bool(thread_x), "X 页首次 plan 没有到达 fake-codex")

    mark = len(harness.log.read())
    response_y = page_y.plan(PLAN_RIGHT)
    expect_plan(response_y, "right", False, "跨页 Y 首次 plan")
    entries_y = entries_since(harness.log, mark)
    thread_starts_y = [e for e in entries_y if e.get("kind") == "thread/start"]
    turns_y = [e for e in entries_y if e.get("kind") == "turn/start"]
    check(len(thread_starts_y) == 1, "跨页首个 plan 应新建一个线程")
    check(len(turns_y) == 1, "跨页首个 plan 应只产生一个 turn/start")
    thread_y = turns_y[0].get("threadId")
    check(thread_y != thread_x, "不同页面复用了同一 App Server 线程")
    check(thread_starts_y[0].get("threadId") == thread_y, "Y 页 turn/start 未使用新线程")

    mark = len(harness.log.read())
    response_y2 = page_y.plan(PLAN_BELOW)
    plan_y2, ticket_y2 = expect_plan(response_y2, "below", True, "跨页 Y 第二次 plan")
    entries_y2 = entries_since(harness.log, mark)
    check(not [e for e in entries_y2 if e.get("kind") == "thread/start"], "Y 页第二次 plan 不应新建线程")
    turns_y2 = [e for e in entries_y2 if e.get("kind") == "turn/start"]
    check(len(turns_y2) == 1 and turns_y2[0].get("threadId") == thread_y, "Y 页第二次 plan 没有复用 Y 的线程")

    expect_commit(page_x.confirm(ticket_x, 1), plan_x, "跨页 X 页 confirm")
    expect_commit(page_y.confirm(ticket_y2, 2), plan_y2, "跨页 Y 页 confirm")
    expect_rejected(page_y.confirm(ticket_y2, 2), "跨页 Y 页重复 confirm")
    print("PASS cross-page: 跨页新建不同线程，页内继续复用且待确认项互不干扰")


def test_reset(harness: Harness) -> None:
    page = Page(harness.api, "page-reset-0001")
    mark = len(harness.log.read())
    first = page.plan(PLAN_RIGHT)
    expect_plan(first, "right", False, "reset 前首次 plan")
    first_entries = entries_since(harness.log, mark)
    old_thread = next((e.get("threadId") for e in first_entries if e.get("kind") == "turn/start"), None)
    check(bool(old_thread), "reset 前首次 plan 没有到达 fake-codex")

    mark = len(harness.log.read())
    second = page.plan(PLAN_RIGHT)
    plan2, ticket2 = expect_plan(second, "right", True, "reset 前第二次 plan")
    second_entries = entries_since(harness.log, mark)
    check(not [e for e in second_entries if e.get("kind") == "thread/start"], "reset 前同页应复用线程")
    second_turns = [e for e in second_entries if e.get("kind") == "turn/start"]
    check(len(second_turns) == 1 and second_turns[0].get("threadId") == old_thread, "reset 前未复用旧线程")

    reset_response = page.reset(seq=3)
    check("error" not in reset_response, f"reset 应成功: {reset_response!r}")
    expect_rejected(page.confirm(ticket2, 2), "reset 后旧 ticket 不能确认")
    expect_rejected(page.confirm(ticket2, 3), "reset 后不能用 stop/reset 序号确认旧 ticket")

    mark = len(harness.log.read())
    third = page.plan(PLAN_BELOW)
    plan3, ticket3 = expect_plan(third, "below", False, "reset 后首个 plan")
    third_entries = entries_since(harness.log, mark)
    new_starts = [e for e in third_entries if e.get("kind") == "thread/start"]
    new_turns = [e for e in third_entries if e.get("kind") == "turn/start"]
    check(len(new_starts) == 1, "reset 后首个 plan 应新建线程")
    check(len(new_turns) == 1, "reset 后首个 plan 应只产生一个 turn/start")
    new_thread = new_turns[0].get("threadId")
    check(new_thread != old_thread, "reset 后仍复用了旧线程")
    check(new_starts[0].get("threadId") == new_thread, "reset 后 turn/start 未使用新线程")
    expect_commit(page.confirm(ticket3, 4), plan3, "reset 后新 plan confirm")
    print("PASS reset: 释放旧线程、拒绝旧 ticket，下一次 plan 新建线程")


def test_faults(harness: Harness) -> None:
    def start_fault(client: str, marker: str, label: str) -> tuple[Page, list[dict[str, Any]], dict[str, Any]]:
        page = Page(harness.api, client)
        mark = len(harness.log.read())
        response = page.plan(f"{PLAN_RIGHT} [case:{marker}]")
        expect_rejected(response, label)
        entries = harness.log.read()
        turns = [
            e for e in entries[mark:]
            if e.get("kind") == "turn/start" and e.get("case") == marker
        ]
        check(len(turns) == 1, f"{label}: fake-codex 未收到唯一的 {marker} turn/start")
        return page, entries[mark:], turns[0]

    error_page, error_entries, _ = start_fault("page-error-0001", "error", "错误响应")
    check(
        bool([e for e in error_entries if e.get("kind") == "turn/start.error"]),
        "错误响应: fake-codex 未返回 turn/start 错误",
    )
    recovery = error_page.plan(PLAN_RIGHT)
    recovery_plan, recovery_ticket = expect_plan(recovery, "right", None, "错误后恢复 plan")
    expect_commit(error_page.confirm(recovery_ticket, 2), recovery_plan, "错误后恢复 confirm")

    _, conflict_entries, conflict_turn = start_fault("page-conflict-0001", "conflict", "输出冲突")
    conflict_items = [
        e for e in conflict_entries
        if e.get("kind") == "item/completed" and e.get("turnId") == conflict_turn.get("turnId")
    ]
    check(len(conflict_items) >= 2, "输出冲突: fake-codex 未发送两个最终候选")
    check(
        {"right", "below"}.issubset({e.get("side") for e in conflict_items}),
        "输出冲突: 未产生 right/below 两个冲突方向",
    )

    _, mismatch_entries, mismatch_turn = start_fault("page-mismatch-0001", "mismatch", "绑定冲突")
    mismatch_items = [
        e for e in mismatch_entries
        if e.get("kind") == "item/completed" and e.get("turnId") == mismatch_turn.get("turnId")
    ]
    check(
        bool(mismatch_items) and any(e.get("source") == "C" for e in mismatch_items),
        "绑定冲突: fake-codex 未发送 source=C 的候选",
    )

    _, wrong_entries, wrong_turn = start_fault("page-wrongid-0001", "wrong-id", "错 ID")
    wrong_items = [
        e for e in wrong_entries
        if e.get("kind") == "item/completed" and (e.get("wrongThreadId") or e.get("wrongTurnId"))
    ]
    check(len(wrong_items) >= 2, "错 ID: fake-codex 未发送错误线程和错误轮次事件")
    check(any(e.get("wrongThreadId") for e in wrong_items), "错 ID: 缺少错误 threadId 的事件")
    check(any(e.get("wrongTurnId") for e in wrong_items), "错 ID: 缺少错误 turnId 的事件")
    check(
        bool([
            e for e in wrong_entries
            if e.get("kind") == "turn/completed"
            and e.get("threadId") == wrong_turn.get("threadId")
            and e.get("turnId") == wrong_turn.get("turnId")
        ]),
        "错 ID: fake-codex 未发送正确的 turn/completed",
    )
    print("PASS faults: RPC error、冲突候选、绑定冲突和错误 thread/turn ID 均被拒绝")


def test_late_event(harness: Harness) -> None:
    page = Page(harness.api, "page-late-event-0001")
    mark = len(harness.log.read())
    first = page.plan(f"{PLAN_RIGHT} [case:late-event]")
    first_plan, first_ticket = expect_plan(first, "right", False, "迟到事件首轮 plan")
    first_entries = entries_since(harness.log, mark)
    first_turns = [e for e in first_entries if e.get("kind") == "turn/start" and e.get("case") == "late-event"]
    check(len(first_turns) == 1, "迟到事件: 首轮未收到 turn/start")
    first_turn_id = first_turns[0].get("turnId")

    mark = len(harness.log.read())
    second = page.plan(f"{PLAN_RIGHT} [case:slow-late-next]")
    second_plan, second_ticket = expect_plan(second, "right", True, "迟到事件次轮 plan")
    second_entries = entries_since(harness.log, mark)
    second_turns = [
        e for e in second_entries
        if e.get("kind") == "turn/start" and e.get("case") == "slow-late-next"
    ]
    check(len(second_turns) == 1, "迟到事件: 次轮未收到 turn/start")
    second_turn_id = second_turns[0].get("turnId")

    all_entries = harness.log.read()
    late_index = next(
        (
            i for i, e in enumerate(all_entries)
            if e.get("kind") == "item/completed" and e.get("turnId") == first_turn_id and e.get("late") is True
        ),
        None,
    )
    late_items = [
        e for e in all_entries
        if e.get("kind") == "item/completed" and e.get("turnId") == first_turn_id and e.get("late") is True
    ]
    check(late_items and late_items[0].get("side") == "below", "迟到事件: 未产生首轮的迟到 below 事件")
    second_done_index = next(
        (
            i for i, e in enumerate(all_entries)
            if e.get("kind") == "turn/completed" and e.get("turnId") == second_turn_id
        ),
        None,
    )
    check(second_done_index is not None, "迟到事件: 次轮未完成")
    check(
        late_index is not None and late_index < second_done_index,
        "迟到事件: 首轮迟到回包没有落在次轮等待期间",
    )
    expect_commit(page.confirm(second_ticket, 2), second_plan, "迟到事件后次轮 confirm")
    expect_rejected(page.confirm(first_ticket, 1), "迟到事件后首轮 ticket 不能恢复")
    expect_rejected(page.confirm(second_ticket, 2), "迟到事件后次轮重复 confirm")
    print("PASS late-event: 次轮等待期间到达的旧轮冲突事件被忽略，首轮 ticket 不能恢复")


def test_stop_slow(harness: Harness) -> None:
    page = Page(harness.api, "page-stop-slow-0001")
    first = page.plan(PLAN_RIGHT)
    _, old_ticket = expect_plan(first, "right", False, "stop 前首次 plan")

    slow_seq = page.next_seq()
    slow_text = f"{PLAN_RIGHT} [case:slow-stop]"
    slow_started = time.monotonic()
    mark = len(harness.log.read())
    box: dict[str, Any] = {}

    def run_slow_plan() -> None:
        try:
            box["response"] = harness.api.post(
                "/plan",
                {
                    "client": page.client,
                    "seq": slow_seq,
                    "version": 1,
                    "backend": "server",
                    "source": "A",
                    "anchor": "B",
                    "text": slow_text,
                },
                timeout=15.0,
            )
        except Exception as exc:  # noqa: BLE001 - surfaced below
            box["error"] = exc

    worker = threading.Thread(target=run_slow_plan, daemon=True)
    worker.start()
    entries = harness.log.wait_for(
        lambda items: any(
            e.get("kind") == "turn/start" and e.get("case") == "slow-stop"
            for e in items[mark:]
        ),
        timeout=8.0,
        description="慢模型 turn/start",
    )
    slow_turns = [
        e for e in entries[mark:]
        if e.get("kind") == "turn/start" and e.get("case") == "slow-stop"
    ]
    check(len(slow_turns) == 1, "慢模型: 未收到唯一的 slow-stop turn/start")
    slow_turn = slow_turns[0]
    slow_pid = slow_turn.get("pid")
    slow_turn_id = slow_turn.get("turnId")

    stop_response = page.stop(seq=3)
    check(
        stop_response.get("stopped") is True and "error" not in stop_response,
        f"/stop 应返回 stopped=true: {stop_response!r}",
    )
    worker.join(timeout=10.0)
    check(not worker.is_alive(), "慢模型 /plan 在 /stop 后 10 秒内没有结束")
    check("error" not in box, f"慢模型 /plan 客户端异常: {box.get('error')!r}")
    expect_rejected(box.get("response"), "慢模型在 /stop 后迟到返回")

    expect_rejected(page.confirm(old_ticket, 1), "stop 后旧 ticket（旧序号）不能确认")
    expect_rejected(page.confirm(old_ticket, 3), "stop 后旧 ticket（stop 序号）不能确认")

    remaining = max(0.0, 1.8 - (time.monotonic() - slow_started))
    if remaining:
        time.sleep(remaining)
    all_entries = harness.log.read()
    late_items = [
        e for e in all_entries
        if e.get("kind") == "item/completed" and e.get("turnId") == slow_turn_id
    ]
    interrupts = [
        e for e in all_entries
        if e.get("kind") == "turn/interrupt" and e.get("turnId") == slow_turn_id
    ]
    if late_items:
        expect_rejected(page.confirm(old_ticket, 3), "stop 后迟到回包到达后仍不能确认")
    else:
        check(
            bool(interrupts) or not process_alive(slow_pid),
            "慢模型既未收到 interrupt，也未发送迟到回包，fake 进程仍在运行",
        )

    mark_recovery = len(harness.log.read())
    recovery = page.plan(PLAN_BELOW, seq=4)
    recovery_plan, recovery_ticket = expect_plan(recovery, "below", None, "stop 后恢复 plan")
    recovery_entries = entries_since(harness.log, mark_recovery)
    check(
        any(
            e.get("kind") == "turn/start" and e.get("turnId") != slow_turn_id
            for e in recovery_entries
        ),
        "stop 后恢复 plan 没有到达 fake-codex",
    )
    expect_commit(page.confirm(recovery_ticket, 4), recovery_plan, "stop 后恢复 confirm")
    print("PASS stop: 慢模型返回被拒绝，旧 ticket 不可确认，新 plan 可以恢复")


def test_immediate_correction(harness: Harness) -> None:
    # Replace a pending request without waiting for the cancelled HTTP response.
    # The next turn must neither inherit the retired session nor be submitted twice.
    from concurrent.futures import ThreadPoolExecutor
    page = Page(harness.api, "page-correction-race-0001")
    mark = len(harness.log.read())
    with ThreadPoolExecutor(max_workers=1) as worker:
        obsolete = worker.submit(page.plan, PLAN_RIGHT + " [case:slow-replace]", seq=1)
        harness.log.wait_for(
            lambda items: any(e["kind"] == "turn/start" and e.get("case") == "slow-replace" for e in items[mark:]),
            timeout=8.0, description="等待旧请求被派发",
        )
        revised = page.plan(PLAN_BELOW, seq=2)
        plan, ticket = expect_plan(revised, "below", None, "改口后新计划")
        expect_rejected(obsolete.result(timeout=6), "改口后旧响应")
    turns = [e for e in entries_since(harness.log, mark) if e.get("kind") == "turn/start"]
    check(len(turns) == 2, f"改口必须只派发两个不同的 turn：{turns!r}")
    expect_commit(page.confirm(ticket, 2), plan, "改口只确认下方")
    print("PASS replace: 无需等待旧请求结束，最新计划只派发一次")


def run_all(harness: Harness) -> None:
    check(harness.api is not None, "SkyRise API 未启动")
    test_reuse(harness)
    test_cross_page(harness)
    test_reset(harness)
    test_faults(harness)
    test_late_event(harness)
    test_stop_slow(harness)
    test_immediate_correction(harness)


def main() -> int:
    parser = argparse.ArgumentParser(description="SkyRise 0.2 隔离 RPC 黑盒验收")
    parser.add_argument(
        "binary",
        nargs="?",
        default=str(ROOT / "dist" / "skyrise.exe"),
        help="待测 SkyRise 可执行文件",
    )
    args = parser.parse_args()
    if os.name != "nt":
        print("此验收脚本只支持 Windows。", file=sys.stderr)
        return 2

    binary = Path(args.binary)
    if not binary.is_absolute():
        binary = (Path.cwd() / binary).resolve()
    try:
        check(binary.is_file(), f"找不到被测程序: {binary}")
        with tempfile.TemporaryDirectory(prefix="skyrise-rpc-test-") as tmp:
            work = Path(tmp)
            fake_exe = compile_fake(work)
            harness = Harness(binary, fake_exe, work)
            try:
                harness.start()
                run_all(harness)
            except Exception:
                tail = harness.stderr_tail()
                if tail:
                    print("SkyRise stderr:\n" + tail, file=sys.stderr)
                raise
            finally:
                harness.close()
        print("PASS: SkyRise 0.2 隔离 RPC 验收通过")
        return 0
    except AcceptanceError as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    except Exception as exc:  # noqa: BLE001 - top-level guard
        print(f"FAIL: 未预期错误: {type(exc).__name__}: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
