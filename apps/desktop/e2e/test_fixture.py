import base64
import errno
import json
import os
from pathlib import Path
import sys
import unittest
from urllib.request import ProxyHandler, build_opener

from fake_forge import API, HEAD, NEW_HEAD, Forge, local_forge
from streaming import fixture_dir, live_members, process, screenshot, until


class FixtureTests(unittest.TestCase):
    def test_waits_for_descendant_when_leader_exits(self):
        descendant = """
import os, signal, sys
from pathlib import Path
signal.signal(signal.SIGTERM, signal.SIG_IGN)
Path(sys.argv[1]).write_text(str(os.getpid()))
while True:
    signal.pause()
"""
        leader = """
import signal, subprocess, sys
subprocess.Popen([sys.executable, "-c", sys.argv[1], sys.argv[2]])
while True:
    signal.pause()
"""
        with fixture_dir() as root:
            ready = root / "descendiente"
            with process([sys.executable, "-c", leader, descendant, ready], os.environ, grace=1) as child:
                until("descendiente preparado", lambda: ready.exists() and ready.stat().st_size, child)
                self.assertIn(int(ready.read_text()), list(live_members(child.pid)))
            self.assertEqual(child.returncode, -15)
            self.assertEqual(list(live_members(child.pid)), [])
        self.assertFalse(root.exists())

    def test_removes_fixture_on_assertion_failure(self):
        with self.assertRaises(AssertionError):
            with fixture_dir() as root:
                (root / "estado").write_text("ficticio")
                self.fail("simula una aserción del escenario")
        self.assertFalse(root.exists())

    def test_screenshot_is_written_in_artifact_dir(self):
        png = b"\x89PNG\r\n\x1a\ncontenido ficticio"

        class FakeDriver:
            def request(self, method, path):
                if (method, path) != ("GET", "/session/ficticia/screenshot"):
                    raise AssertionError((method, path))
                return base64.b64encode(png).decode()

        with fixture_dir() as root:
            artifacts = root / "artifacts"
            screenshot(FakeDriver(), "/session/ficticia", artifacts, "states")
            self.assertEqual((artifacts / "states.png").read_bytes(), png)

    def test_fixture_pr_serves_head_status_and_rejects_stale_sha(self):
        forge = Forge()
        pull = API + "/pulls/89"
        self.assertEqual(forge.dispatch("GET", pull)[1]["head"]["sha"], HEAD)
        self.assertEqual(forge.dispatch("GET", f"{API}/commits/{HEAD}/status")[1]["state"],
                         "success")
        self.assertEqual(forge.dispatch("GET", pull + "/reviews?page=1"), (200, []))
        forge.move_head(89)
        self.assertEqual(forge.dispatch("GET", pull)[1]["head"]["sha"], NEW_HEAD)
        self.assertEqual(forge.dispatch("POST", pull + "/merge",
                                        {"head_commit_id": HEAD})[0], 409)
        self.assertFalse(forge.dispatch("GET", pull)[1]["merged"])
        self.assertEqual(forge.merges(), [(89, HEAD)])

    def test_fixture_merges_only_current_head_once(self):
        forge = Forge()
        pull = API + "/pulls/88"
        self.assertEqual(forge.dispatch("POST", pull + "/merge",
                                        {"head_commit_id": HEAD}), (204, None))
        self.assertTrue(forge.dispatch("GET", pull)[1]["merged"])
        self.assertEqual(forge.merges(), [(88, HEAD)])
        self.assertEqual(forge.dispatch("POST", pull + "/merge",
                                        {"head_commit_id": HEAD})[0], 409)

    def test_fixture_http_is_loopback_only(self):
        try:
            with local_forge() as forge:
                self.assertTrue(forge.url.startswith("http://127.0.0.1:"))
                with build_opener(ProxyHandler({})).open(
                    forge.url + API + "/pulls/88", timeout=2
                ) as response:
                    self.assertEqual(json.load(response)["head"]["sha"], HEAD)
        except PermissionError as error:
            if error.errno not in (errno.EPERM, errno.EACCES):
                raise
            self.skipTest(f"el entorno no permite sockets loopback: {error}")


if __name__ == "__main__":
    unittest.main()
