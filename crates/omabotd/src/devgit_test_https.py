"""Forja HTTPS ficticia para la prueba de Git Smart HTTP."""

import base64
import http.server
import os
from pathlib import Path
import ssl
import subprocess
import sys
from urllib.parse import urlsplit


root = Path(sys.argv[1])
expected = b"Basic " + base64.b64encode(b"bot-prueba:clave-ficticia-de-push")


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def handle_git(self):
        self.connection.settimeout(4)
        url = urlsplit(self.path)
        if (self.command, url.path, url.query) not in {
            ("GET", "/repos/prueba.git/info/refs", "service=git-receive-pack"),
            ("POST", "/repos/prueba.git/git-receive-pack", ""),
        }:
            self.send_error(404)
            return
        provided = self.headers.get("Authorization", "").encode("ascii")
        with (root / "intentos").open("a") as log:
            log.write(("correcta" if provided == expected else "otra" if provided else "ausente") + "\n")
        if provided != expected:
            self.send_response(401)
            self.send_header("WWW-Authenticate", 'Basic realm="forja ficticia"')
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        length = int(self.headers.get("Content-Length", "0"))
        if length > 1024 * 1024 or self.headers.get("Transfer-Encoding"):
            self.send_error(400)
            return
        result = subprocess.run(
            ["git", "http-backend"],
            env=dict(
                os.environ,
                GIT_PROJECT_ROOT=str(root),
                GIT_HTTP_EXPORT_ALL="1",
                REQUEST_METHOD=self.command,
                PATH_INFO=url.path,
                QUERY_STRING=url.query,
                CONTENT_TYPE=self.headers.get("Content-Type", ""),
                CONTENT_LENGTH=str(length),
                REMOTE_USER="bot-prueba",
            ),
            input=self.rfile.read(length),
            capture_output=True,
            timeout=4,
            check=True,
        )
        headers, body = result.stdout.split(b"\r\n\r\n", 1)
        headers = [line.decode("ascii").split(": ", 1) for line in headers.split(b"\r\n")]
        status = next((int(v.split()[0]) for k, v in headers if k.lower() == "status"), 200)
        self.send_response(status)
        for key, value in headers:
            if key.lower() not in {"status", "content-length"}:
                self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = handle_git
    do_POST = handle_git


with http.server.HTTPServer(("127.0.0.1", 0), Handler) as server:
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(root / "cert.pem", root / "key.pem")
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    (root / "puerto").write_text(str(server.server_port))
    server.serve_forever()
