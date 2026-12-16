"""Exercise synthesized Mandarin -> local recognition -> pointer binding -> one-shot commit.

No microphone and no app outside the disposable test canvas. Pass --flash to send
one synthetic transcript plus two object labels through the configured CLI.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
from http.client import HTTPConnection
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "voice"))
from build import CREATE_NO_WINDOW, DIST_DIR, TTS_HELPER_SOURCE, compile_target, run_bridge, validate_final


def run(flash: bool, server: bool = False) -> None:
    phrase = "把这个放到那个右边"
    with tempfile.TemporaryDirectory(dir=DIST_DIR) as tmp:
        base = Path(tmp)
        src, tts, wav = (base / f"speech.{ext}" for ext in ("cs", "exe", "wav"))
        src.write_text(TTS_HELPER_SOURCE, encoding="utf-8")
        compile_target(src, tts)
        subprocess.run([str(tts), str(wav), phrase], check=True, timeout=10,
                       creationflags=CREATE_NO_WINDOW)
        events, *_ = run_bridge(wav)
        final = validate_final(events, phrase, ["这个", "那个"])
    host = subprocess.Popen([str(DIST_DIR / "skyrise.exe"), "--serve", "0"],
                            stdout=subprocess.PIPE, creationflags=CREATE_NO_WINDOW)
    try:
        origin = host.stdout.readline().decode().strip()
        if not re.fullmatch(r"http://127\.0\.0\.1:\d+", origin):
            raise RuntimeError("No loopback address from SkyRise")
        port = int(origin.rsplit(":", 1)[-1])
        http = HTTPConnection("127.0.0.1", port, timeout=55)
        http.request("GET", "/")
        document = http.getresponse().read().decode()
        token = re.search(r'name="skyrise" content="([0-9a-f]+)"', document)[1]
        headers = {"X-SkyRise": token, "Origin": origin, "Content-Type": "application/json"}
        context = {"seq": 1, "client": str(uuid4()), "version": 1}

        def post(path: str, **data) -> dict:
            http.request("POST", path, json.dumps({**context, **data}).encode(), headers)
            response = http.getresponse()
            assert response.status == 200, response.status
            return json.loads(response.read())

        # A fixed synthetic track, independent of recognized word boundaries.
        # Late receipt at 3200 ms should ignore the current C selection.
        track = [{"t": 0, "target": "A"}, {"t": 1000, "target": "B"}, {"t": 1900, "target": "C"}]
        source = "server" if server else "cli" if flash else "local"
        response = post("/plan", backend=source, text=final["text"], source="C", anchor="A",
                        mentions=final["mentions"], hits=track, elapsed=3200)
        plan = {"rev": 1, "source": "A", "anchor": "B", "side": "right"}
        assert response.get("plan") == plan, response
        assert post("/confirm", ticket=response["ticket"]) == {"commit": plan}
        assert "error" in post("/confirm", ticket=response["ticket"])
        print(f"PASS {source}: {final['text']} | {final['mentions']} | A -> B.right | "
              f"{response['ms']} ms planning | duplicate confirmation rejected")
        http.close()
    finally:
        host.terminate()
        host.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--flash", action="store_true")
    modes.add_argument("--server", action="store_true", help="Use a persistent DeepSeek Flash session")
    args = parser.parse_args()
    run(args.flash, args.server)
