#!/usr/bin/env python3
"""SkyRise 0.2 watch black-box acceptance. Usage: py -X utf8 tools/monitor-test.py dist/skyrise.exe"""
from __future__ import annotations
import json, os, queue, re, shutil, subprocess, sys, tempfile, threading, time
from http.client import HTTPConnection
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tools/fixtures/fake-guide.cs"
CSC = next((p for p in (Path(r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"), Path(r"C:\Windows\Microsoft.NET\Framework\v4.0.30319\csc.exe")) if p.is_file()), None)
NO_WINDOW = 0x08000000 if os.name == "nt" else 0
TIMEOUT = 4.0

def need(ok, msg, value=None):
    if not ok: raise RuntimeError(f"{msg}: {value!r}")

def body(r, version=0, **extra):
    return {"client": r["client"], "seq": r["seq"], "version": version, "text": r["text"], **extra}

def post(conn, origin, token, path, data):
    raw = json.dumps(data, separators=(",", ":")).encode("ascii")
    conn.request("POST", path, raw, {"Origin": origin, "X-SkyRise": token, "Content-Type": "application/json"})
    res = conn.getresponse(); text = res.read().decode("utf-8")
    try: value = json.loads(text)
    except Exception as exc: raise RuntimeError(f"{path}: non-JSON response HTTP {res.status}: {text[:120]!r}") from exc
    return res.status, value

def ok(conn, origin, token, path, data):
    status, value = post(conn, origin, token, path, data)
    need(200 <= status < 300 and not (isinstance(value, dict) and value.get("error")), f"{path} failed", (status, value))
    return value

def denied(conn, origin, token, path, data, label):
    status, value = post(conn, origin, token, path, data)
    need(200 <= status < 500 and isinstance(value, dict) and isinstance(value.get("error"), str) and value["error"].strip(), f"{label} must return JSON error", (status, value))

def log_rows(path):
    try: raw = path.read_bytes()
    except OSError: return []
    return [line.split("\t") for line in raw.decode("ascii", "replace").splitlines() if "\t" in line]

def toggles(path): return sum(1 for row in log_rows(path) if len(row) > 1 and row[1] == "toggle")

def poll(conn, origin, token, r, want, label):
    end = time.monotonic() + TIMEOUT
    last = None
    while time.monotonic() < end:
        last = ok(conn, origin, token, "/watch/poll", body(r))
        need(isinstance(last, dict), f"{label} poll object", last)
        if last.get("state") == want: return last
        time.sleep(0.06)
    raise RuntimeError(f"{label}: timed out waiting for {want}; last={last!r}")

def main():
    source = Path(sys.argv[1] if len(sys.argv) == 2 else (sys.exit("usage: py -X utf8 tools/monitor-test.py dist/skyrise.exe") or ""))
    need(source.is_file(), "host exe missing", source); need(FIXTURE.is_file() and CSC is not None, "fixture or csc missing", str(FIXTURE))
    with tempfile.TemporaryDirectory(prefix="skyrise-watch-") as tmp:
        base = Path(tmp); host_exe = base / "skyrise.exe"; guide = base / "skyrise-guide.exe"; log = base / "fake-guide.log"
        shutil.copyfile(source, host_exe)
        build = subprocess.run([str(CSC), "/nologo", "/target:exe", "/platform:anycpu", "/optimize+", "/debug-", "/noconfig", "/r:System.dll", f"/out:{guide}", str(FIXTURE)], cwd=base, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=20, creationflags=NO_WINDOW)
        need(build.returncode == 0 and guide.stat().st_size > 0, "fake guide compile failed", build.stdout.decode("utf-8", "replace"))
        env = dict(os.environ, SKYRISE_FAKE_GUIDE_LOG=str(log)); stderr = (base / "host.log").open("wb")
        proc = subprocess.Popen([str(host_exe), "--serve", "0"], cwd=base, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=stderr, creationflags=NO_WINDOW)
        lines = queue.Queue()
        def pump():
            try:
                while True:
                    line = proc.stdout.readline()
                    if not line: break
                    if lines.empty(): lines.put(line)
            except Exception: pass
        threading.Thread(target=pump, daemon=True).start(); conn = None
        try:
            try: first = lines.get(timeout=TIMEOUT).decode("utf-8").strip()
            except queue.Empty as exc: raise RuntimeError("host origin timeout") from exc
            m = re.fullmatch(r"http://127\.0\.0\.1:(\d+)", first); need(m is not None, "bad origin", first)
            origin = first; conn = HTTPConnection("127.0.0.1", int(m.group(1)), timeout=TIMEOUT)
            conn.request("GET", "/"); page = conn.getresponse().read().decode("utf-8"); token = re.search(r'name="skyrise" content="([0-9a-f]+)"', page)
            need(token is not None, "missing meta token", page[:120]); token = token.group(1)

            def begin(label):
                r = {"client": str(uuid4()), "seq": 1, "text": label}
                ok(conn, origin, token, "/watch/start", body(r)); found = poll(conn, origin, token, r, "found", label)
                need(found.get("rev") == 1 and found.get("kind") == "checkbox" and found.get("checked") is False and found.get("canToggle") is True, f"{label} found state", found)
                need(toggles(log) == 0, f"{label} wrote before prepare+apply", log_rows(log))
                return r
            def prepared(r, label):
                prep = ok(conn, origin, token, "/watch/prepare", body(r, 1)); ticket = prep.get("ticket")
                need(isinstance(ticket, str) and ticket and prep.get("rev") == 1 and prep.get("checked") is False, f"{label} prepare reply", prep)
                need(toggles(log) == 0, f"{label} prepare wrote", log_rows(log)); return ticket
            # Session 1: stale observation version. Do not reuse this ticket after rejection.
            r = begin("stale"); ticket = prepared(r, "stale")
            denied(conn, origin, token, "/watch/apply", body(r, 0, ticket=ticket), "stale version")
            need(toggles(log) == 0, "stale version wrote", log_rows(log))
            ok(conn, origin, token, "/watch/stop", body(r)); time.sleep(0.15)
            # Session 2: valid ticket presented by another client. Do not reuse it after rejection.
            r = begin("cross-client"); ticket = prepared(r, "cross-client")
            denied(conn, origin, token, "/watch/apply", body({**r, "client": str(uuid4())}, 1, ticket=ticket), "cross-client")
            need(toggles(log) == 0, "cross-client wrote", log_rows(log))
            ok(conn, origin, token, "/watch/stop", body(r)); time.sleep(0.15)
            # Stopping, a real observation change, and a non-checkbox must all fail closed.
            denied(conn, origin, token, "/watch/apply", body(r, 1, ticket=ticket), "already stopped")
            r = begin("changed")
            ticket = prepared(r, "changed")
            deadline = time.monotonic() + TIMEOUT
            while time.monotonic() < deadline:
                changed = ok(conn, origin, token, "/watch/poll", body(r))
                if changed.get("rev") == 2:
                    break
                time.sleep(.04)
            need(changed.get("rev") == 2 and changed.get("checked") is True, "change never observed", changed)
            denied(conn, origin, token, "/watch/apply", body(r, 1, ticket=ticket), "control changed")
            ok(conn, origin, token, "/watch/stop", body(r))
            r = {"client": str(uuid4()), "seq": 1, "text": "button"}
            ok(conn, origin, token, "/watch/start", body(r))
            readonly = poll(conn, origin, token, r, "found", "read-only button")
            need(readonly.get("kind") == "button" and not readonly.get("canToggle"), "not a button", readonly)
            denied(conn, origin, token, "/watch/prepare", body(r, 1), "button must be read-only")
            ok(conn, origin, token, "/watch/stop", body(r))
            need(toggles(log)==0, "rejected toggle was sent", log_rows(log))
            # Normal prepare+apply, then exact duplicate confirmation.
            r = begin("normal"); ticket = prepared(r, "normal")
            applied = ok(conn, origin, token, "/watch/apply", body(r, 1, ticket=ticket))
            need(isinstance(applied, (dict, str)) and ("applying" in str(applied) or "applied" in str(applied)), "apply reply", applied)
            final = poll(conn, origin, token, r, "applied", "applied")
            need(final.get("rev") == 2 and final.get("kind") == "checkbox" and final.get("checked") is True and final.get("canToggle") is False, "final state", final)
            need(toggles(log) == 1, "apply must toggle exactly once", log_rows(log))
            dup_status, dup = post(conn, origin, token, "/watch/apply", body(r, 1, ticket=ticket))
            need(200 <= dup_status < 500 and isinstance(dup, dict), "duplicate reply", (dup_status, dup))
            need(bool(dup.get("error")) or "appli" in str(dup), "duplicate reply shape", (dup_status, dup))
            time.sleep(0.2); need(toggles(log) == 1, "duplicate apply toggled twice", log_rows(log))
            print("PASS watch: stale, cross-client, stop, changed state, read-only button, normal, duplicate")
        finally:
            if conn is not None: conn.close()
            if proc.poll() is None: proc.terminate(); proc.wait(timeout=3)
            stderr.close(); proc.stdout.close()
if __name__ == "__main__":
    try: main()
    except Exception as exc: print(f"FAIL: {exc}", file=sys.stderr); raise SystemExit(1)
