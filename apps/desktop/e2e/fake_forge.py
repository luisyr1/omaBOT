"""Subconjunto Gitea de solo loopback para las pruebas de aprobación."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from threading import Lock, Thread
from urllib.parse import urlsplit


REPO = "equipo/ficticio"
HEAD = "1" * 7 + "a" * 33
NEW_HEAD = "2" * 7 + "b" * 33
BASE = "3" * 40
API = f"/api/v1/repos/{REPO}"


class Forge:
    def __init__(self):
        self.lock = Lock()
        self.heads = {88: HEAD, 89: HEAD}
        self.merged = set()
        self.attempts = []
        self.url = ""

    def move_head(self, number):
        with self.lock:
            self.heads[number] = NEW_HEAD

    def merges(self):
        with self.lock:
            return self.attempts.copy()

    def dispatch(self, method, url, body=None):
        path = urlsplit(url).path
        with self.lock:
            if method == "GET" and path == "/api/v1/user":
                return 200, {"login": "fixture"}
            if method == "GET" and path == API:
                return 200, {"name": "ficticio", "full_name": REPO, "default_branch": "main",
                             "owner": {"login": "equipo"}}
            if method == "GET" and path in {
                f"{API}/commits/{sha}/status" for sha in self.heads.values()
            } | {f"{API}/commits/{BASE}/status"}:
                return 200, {"state": "success", "total_count": 1,
                             "statuses": [{"context": "ci/ficticia", "state": "success"}]}
            for number, head in self.heads.items():
                pull = f"{API}/pulls/{number}"
                merged = number in self.merged
                if method == "GET" and path == pull:
                    return 200, {
                        "number": number, "title": f"PR ficticio {number}",
                        "state": "closed" if merged else "open",
                        "html_url": f"{self.url}/{REPO}/pulls/{number}",
                        "head": {"ref": f"fixture/{number}", "sha": head},
                        "base": {"ref": "main", "sha": BASE}, "merge_base": BASE,
                        "draft": False, "mergeable": True, "merged": merged,
                    }
                if method == "GET" and path in {pull + "/reviews", pull + "/files"}:
                    return 200, []
                if method == "POST" and path == pull + "/merge":
                    sha = body.get("head_commit_id") if isinstance(body, dict) else None
                    self.attempts.append((number, sha))
                    if merged or sha != head:
                        return 409, {"message": "cabecera ficticia obsoleta"}
                    self.merged.add(number)
                    return 204, None
            return 404, {"message": "ruta fuera del fixture"}


@contextmanager
def local_forge():
    forge = Forge()

    class Handler(BaseHTTPRequestHandler):
        def answer(self):
            body = None
            if self.command == "POST":
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                    if not 0 < length <= 4096:
                        raise ValueError("tamaño inesperado")
                    body = json.loads(self.rfile.read(length))
                except ValueError:
                    self.send_error(400)
                    return
            status, response = forge.dispatch(self.command, self.path, body)
            data = b"" if response is None else json.dumps(response).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if data:
                self.wfile.write(data)

        do_GET = answer
        do_POST = answer

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        forge.url = f"http://127.0.0.1:{server.server_port}"
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield forge
        finally:
            server.shutdown()
            thread.join()
