"""Expiry, reconnection, identity, fail-closed refresh and duplicate regression checks."""
import argparse
from collections import Counter
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
import struct
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
from urllib.parse import urlsplit

from fixture_policy import accept_fixture_policy

DATA = (b"UFD/in-focus/fixture\x00" + bytes(range(251))) * 8192
SECRET = "temporary-signature-not-for-storage"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ufd", type=Path)
    parser.add_argument("--scratch", type=Path)
    args = parser.parse_args()
    count = Counter()
    candidates = {
        "/page": f"/item.bin?quality=720&token={SECRET}",
        "/changed": "/item.bin?quality=360&token=updated",
        "/ambiguous": "/item.bin?quality=720&token=2",
        "/denied": "/another.bin",
    }

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            name = urlsplit(self.path).path
            count[self.path] += 1
            if name in candidates:
                html = f'<html><a download href="{candidates[name]}">file</a>'
                if name == "/ambiguous":
                    html += f'<a download href="{candidates["/page"]}">file</a>'
                body = (html + "</html>").encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
            elif "expired" in self.path:
                self.send_error(403)
                return
            elif name == "/flaky.bin" and count[self.path] <= 3:
                self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER,
                                           struct.pack("hh" if os.name == "nt" else "ii", 1, 0))
                self.close_connection = True
                return
            else:
                body = DATA
                if "Range" in self.headers:
                    a, b = self.headers["Range"][6:].split("-")
                    a, b = int(a), int(b or len(body)-1)
                    body = DATA[a:b+1]
                    self.send_response(206)
                    self.send_header("Content-Range", f"bytes {a}-{b}/{len(DATA)}")
                else:
                    self.send_response(200)
                self.send_header("ETag", '"v2"')
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with tempfile.TemporaryDirectory(prefix="ufd-refresh-", dir=args.scratch) as temporary, \
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        root = Path(temporary).resolve()
        cli = [args.ufd.resolve(), "--data-dir", root / "state"]
        accept_fixture_policy(cli)
        base = f"http://127.0.0.1:{server.server_port}"
        try:
            for page in ("page", "changed", "ambiguous", "denied", "flaky"):
                dest = root / (page + ".bin")
                params = ([base+"/flaky.bin"] if page == "flaky" else
                          [base+"/item.bin?quality=720&token=expired", "--source-page", base+"/"+page])
                result = subprocess.run([*cli, "--quiet", "get", "--allow-private", *params, "-o", dest],
                                        timeout=48, capture_output=True)
                if page in ("page", "flaky"):
                    assert result.returncode == 0, (page, result.stderr, count)
                    assert sha256(dest.read_bytes()).digest() == sha256(DATA).digest()
                else:
                    assert result.returncode != 0 and not dest.exists(), (page, result.stderr, count)
                print("PASS", page)
            for page in candidates:
                assert count[page] == 1, count
            for page in ("/changed", "/ambiguous", "/denied"):
                assert not count[candidates[page]], count
            assert count["/flaky.bin"] >= 4
            for path in (root/"state").rglob("*"):
                if path.is_file() and path.suffix in (".json", ".log", ".jsonl"):
                    assert SECRET.encode() not in path.read_bytes() and b"token=expired" not in path.read_bytes()
            print("PASS session-only signatures and no ambiguous downloads")
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
