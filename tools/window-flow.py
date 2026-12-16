"""End-to-end watch test. Only a test helper compiled without hover selection is used."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'guide'))
from build import compile_target  # noqa: E402


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, nargs='?', default=ROOT / 'dist/skyrise.exe')
    parser.add_argument('--ui', action='store_true', help='Use headless Chromium and Playwright')
    args = parser.parse_args()
    if os.name != 'nt':
        raise SystemExit('The isolated UIA fixture is Windows only.')
    with tempfile.TemporaryDirectory(prefix='skyrise-owned-window-') as workspace:
        directory = Path(workspace)
        host = directory / 'skyrise.exe'
        helper = directory / 'skyrise-guide.exe'
        shutil.copyfile(args.binary, host)
        # This defines SKYRISE_ISOLATED_WINDOW at *compile time*. The --watch path
        # opens an owned NOACTIVATE form. No actual hover/window selection exists.
        compile_target(helper, isolated=True)
        env = dict(os.environ, SKYRISE_CODEX_EXE='disabled')
        env.pop('DEEPSEEK_API_KEY', None)
        if args.ui:
            env['SKYRISE_ISOLATED_TEST_DIR'] = str(directory)
            subprocess.run(['node', str(ROOT/'tools/window-flow.cjs'), str(host)], cwd=ROOT,
                           env=env, check=True, timeout=75)
            return
        with subprocess.Popen([str(host), '--serve', '0'], cwd=directory, env=env,
                              creationflags=subprocess.CREATE_NO_WINDOW, stdout=subprocess.PIPE) as proc:
            try:
                import re
                from http.client import HTTPConnection
                from uuid import uuid4
                url = proc.stdout.readline().decode().strip()
                if not re.fullmatch(r'http://127\.0\.0\.1:\d+', url):
                    raise RuntimeError('Unexpected loopback address')
                client = str(uuid4())
                conn = HTTPConnection('127.0.0.1', int(url.rsplit(':', 1)[1]), timeout=5)
                conn.request('GET', '/')
                page = conn.getresponse().read().decode('utf8')
                token = re.search(r'name="skyrise" content="([a-f0-9]+)"', page)[1]
                headers = {'X-SkyRise': token, 'Content-Type': 'application/json', 'Origin': url}

                def call(op, **params):
                    payload = {'client': client, 'seq': 1, **params}
                    conn.request('POST', '/watch/' + op, json.dumps(payload).encode(), headers)
                    answer = json.loads(conn.getresponse().read())
                    if 'error' in answer:
                        raise RuntimeError(answer['error'])
                    return answer

                def wait_until(predicate):
                    end = time.monotonic() + 10
                    while time.monotonic() < end:
                        state = call('poll')
                        if predicate(state):
                            return state
                        time.sleep(.08)
                    raise TimeoutError(state)

                call('start', text='GuideWatchSelfTestCheck')
                found = wait_until(lambda state: state.get('canToggle') is True)
                rev = found['rev']
                assert found['checked'] is False and rev >= 2
                prepared = call('prepare', version=rev)
                assert prepared['checked'] is False and prepared['rev'] == rev
                assert call('apply', version=rev, ticket=prepared['ticket'])['state'] == 'applying'
                result = wait_until(lambda state: state['state'] != 'applying')
                assert result == dict(state='applied', rev=rev+1, checked=True,
                                      kind='checkbox', canToggle=False), result
                print('PASS isolated Windows: HTTP /watch + UIA checkbox, observation -> preview -> one toggle -> verified')
                conn.close()
            finally:
                if proc.poll() is None:
                    try:
                        call('stop')
                    except Exception:
                        pass
                    proc.terminate()
                    proc.wait(timeout=5)
                    # Windows can release the child image a little after its host exits.
                    for _ in range(40):
                        try:
                            helper.unlink(missing_ok=True)
                            break
                        except PermissionError:
                            time.sleep(.05)


if __name__ == '__main__':
    main()
