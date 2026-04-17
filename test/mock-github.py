#!/usr/bin/env python3
"""
Mock GitHub server for testing petal self-update without pushing to real GitHub.

Serves:
  GET https://api.github.com/repos/<user>/<repo>/releases/latest
    → JSON with tag_name + assets[] pointing at github.com download URLs

  GET https://github.com/<user>/<repo>/releases/download/<tag>/<file>
    → the actual tarball from ./releases/

  GET https://raw.githubusercontent.com/<user>/<repo>/<branch>/install.sh
    → the install.sh from the project root (so `curl | bash` works end-to-end)

Run (as root, since it binds :443):
    sudo ./test/mock-github.py --cert test/certs/server.crt --key test/certs/server.key

The server reads ./test/releases/latest.json for the release metadata.
"""

import argparse
import json
import os
import ssl
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).parent
RELEASES_DIR = ROOT / "releases"
PROJECT_ROOT = ROOT.parent


class MockGitHubHandler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        sys.stderr.write(f"[mock-github] {self.address_string()} - {format % args}\n")

    def do_GET(self):
        host = self.headers.get("Host", "").lower().split(":")[0]
        path = self.path

        # --- api.github.com: releases/latest ---
        if host == "api.github.com":
            if "/releases/latest" in path:
                meta = RELEASES_DIR / "latest.json"
                if not meta.exists():
                    self.send_error(404, "no latest.json configured")
                    return
                body = meta.read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            self.send_error(404, "mock: api endpoint not implemented")
            return

        # --- github.com: release asset download ---
        if host == "github.com":
            # Paths look like /<user>/<repo>/releases/download/<tag>/<file>
            if "/releases/download/" in path:
                filename = path.split("/")[-1]
                asset = RELEASES_DIR / filename
                if not asset.exists():
                    self.send_error(404, f"no such asset: {filename}")
                    return
                data = asset.read_bytes()
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                return

        # --- raw.githubusercontent.com: serve files from project root ---
        # Paths: /<user>/<repo>/<branch>/<relative-path>
        # We only care about the file, so strip the first 3 path segments.
        if host == "raw.githubusercontent.com":
            parts = path.lstrip("/").split("/", 3)
            if len(parts) < 4:
                self.send_error(404, f"bad raw path: {path}")
                return
            relative = parts[3]
            # Prevent directory traversal.
            if ".." in relative.split("/"):
                self.send_error(403, "forbidden")
                return
            target = PROJECT_ROOT / relative
            if not target.is_file():
                self.send_error(404, f"no such file: {relative}")
                return
            data = target.read_bytes()
            # Best-effort content type.
            ctype = "text/plain; charset=utf-8"
            if relative.endswith(".sh"):
                ctype = "text/x-shellscript"
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return

        self.send_error(404, f"mock: unhandled request {host}{path}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cert", required=True)
    ap.add_argument("--key", required=True)
    ap.add_argument("--port", type=int, default=443)
    args = ap.parse_args()

    RELEASES_DIR.mkdir(exist_ok=True)

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(certfile=args.cert, keyfile=args.key)

    srv = ThreadingHTTPServer(("0.0.0.0", args.port), MockGitHubHandler)
    srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    print(f"[mock-github] listening on :{args.port} (HTTPS)")
    print(f"[mock-github] releases dir: {RELEASES_DIR}")
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        print("\n[mock-github] stopping")
        srv.shutdown()


if __name__ == "__main__":
    main()
