"""Compare tail splitting on a local fixture with one deliberately slow range."""

import argparse
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import subprocess
from policy_fixture import policy_version
import tempfile
from threading import Lock, Thread
from time import monotonic, sleep


MIB = 1024 * 1024
BLOCK = 4 * MIB
PAYLOAD = bytes((i * 37 + i // 53) % 253 for i in range(MIB)) * 16
DIGEST = sha256(PAYLOAD).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("ufd", type=Path)
    args = parser.parse_args()
    routes = []
    lock = Lock()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_args):
            pass

        def handle(self):
            try:
                super().handle()
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

        def do_GET(self):
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
            if not match:
                self.send_error(400)
                return
            start, end = map(int, match.groups())
            with lock:
                routes.append((self.path, start, end))
            self.send_response(206)
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("Content-Range", f"bytes {start}-{end}/{len(PAYLOAD)}")
            self.send_header("ETag", f'"{DIGEST}"')
            self.end_headers()
            for offset in range(start, end + 1, 32 * 1024):
                self.wfile.write(PAYLOAD[offset:min(offset + 32 * 1024, end + 1)])
                if (start, end) == (0, BLOCK - 1):
                    sleep(0.045)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_port}"

        def run(exe, restart=False):
            with tempfile.TemporaryDirectory(prefix="ufd-tail-") as tmp:
                root = Path(tmp)
                store = root / "data"
                output = root / "result.bin"
                cli = [str(exe.resolve(strict=True)), "--quiet", "--data-dir", str(store)]
                subprocess.run([*cli, "policy", "accept", "--version", policy_version(subprocess.check_output([*cli, "policy", "show"], encoding="utf-8"))], check=True, capture_output=True)
                call = [*cli, "get", base + "/primary", "--mirror-url", base + "/mirror",
                        "--sha256", DIGEST, "--allow-private", "--output", str(output)]
                with lock:
                    routes.clear()
                start = monotonic()
                if restart:
                    with subprocess.Popen(call, stdout=subprocess.DEVNULL) as child:
                        try:
                            saved = []
                            while child.poll() is None and monotonic() - start < 12:
                                for p in (store / "staging").glob("*/source.checkpoint.json"):
                                    try:
                                        ranges = json.loads(p.read_text(encoding="utf8")).get("ranges", {})
                                    except (OSError, ValueError):
                                        continue
                                    saved = [(int(a), b["end"]) for a, b in ranges.items()
                                             if 0 < int(a) <= b["end"] < BLOCK]
                                    if saved:
                                        task = p.parent.name
                                        break
                                if saved:
                                    break
                                sleep(0.02)
                            assert saved and not output.exists()
                        finally:
                            if child.poll() is None:
                                child.kill()
                            child.wait(timeout=5)
                    with lock:
                        routes.clear()
                    call = [*cli, "resume", task, "--allow-private"]
                subprocess.run(call, check=True, capture_output=True, timeout=25)
                elapsed = monotonic() - start
                assert sha256(output.read_bytes()).hexdigest() == DIGEST
                with lock:
                    requests = routes.copy()
                if restart:
                    for _, a, b in requests:
                        assert all(b < x or a > y for x, y in saved), (saved, requests)
                    return {"saved_split_ranges": len(saved), "restart_skipped_saved_bytes": sum(b - a + 1 for a, b in saved)}
                return {"seconds": round(elapsed, 3),
                        "sources": sorted({u for u, a, b in requests if a != b}),
                        "slow_source": next(u for u, a, b in requests if (a, b) == (0, BLOCK - 1)),
                        "split_suffixes": [[u, a, b] for u, a, b in requests if 0 < a <= b < BLOCK]}

        try:
            baseline = run(args.baseline)
            current = run(args.ufd)
            assert current["split_suffixes"] and len(current["sources"]) == 2, current
            print(json.dumps({"baseline": baseline, "current": current, "restart": run(args.ufd, restart=True)}, indent=2))
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
