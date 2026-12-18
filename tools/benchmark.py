"""Compare one HTTP stream and adaptive range downloads on a local fixture."""

from fixture_policy import accept_fixture_policy
import argparse
import hashlib
import http.server
import json
import pathlib
import re
import socketserver
import subprocess
import tempfile
import threading
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=pathlib.Path)
    parser.add_argument("--baseline", type=pathlib.Path, help="alternate both executables on the same server")
    parser.add_argument("--mib", type=int, default=32)
    parser.add_argument("--response-kib", type=int, default=5200,
                        help="limit each response to this many KiB/s (0 is unlimited)")
    parser.add_argument("--shared-kib", type=int, default=0,
                        help="limit all responses together to this many KiB/s (0 is unlimited)")
    parser.add_argument("--origin", choices=("single", "ranges", "both"), default="both")
    parser.add_argument("--mode", choices=("lite", "balanced", "ultra-fast"))
    parser.add_argument("--repeats", type=int, default=1)
    args = parser.parse_args()
    if args.mib < 16:
        parser.error("use at least 16 MiB to exercise concurrent ranges")
    if min(args.response_kib, args.shared_kib) < 0 or args.repeats < 1:
        parser.error("rates must be nonnegative and at least one run is required")
    exe = args.exe.resolve(strict=True)
    piece = bytes((index * 31 + index // 11) % 253 for index in range(1 << 20))
    content = piece * args.mib
    digest = hashlib.sha256(content).hexdigest()
    lock = threading.Lock()
    active = peak = 0
    next_shared = 0.

    class Fixture(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_args):
            pass

        def handle(self):
            try:
                super().handle()
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

        def do_GET(self):
            start, end = 0, len(content) - 1
            if self.path.startswith("/ranges/"):
                match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
                if match:
                    start, end = map(int, match.groups())
            partial = (start, end) != (0, len(content) - 1)
            self.send_response(206 if partial else 200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("ETag", f'"{digest}"')
            if partial:
                self.send_header("Content-Range", f"bytes {start}-{end}/{len(content)}")
            self.end_headers()
            nonlocal active, peak, next_shared
            # Exclude the one-byte range probe from the body concurrency sample.
            counted = end - start >= 32768
            if counted:
                with lock:
                    active += 1
                    peak = max(peak, active)
            try:
                next_response = time.monotonic()
                for offset in range(start, end + 1, 32 * 1024):
                    chunk = content[offset : min(end + 1, offset + 32 * 1024)]
                    if args.response_kib:
                        next_response += len(chunk) / (1024 * args.response_kib)
                        time.sleep(max(0, next_response - time.monotonic()))
                    if args.shared_kib:
                        with lock:
                            next_shared = max(time.monotonic(), next_shared) + len(chunk) / (1024 * args.shared_kib)
                            slot = next_shared
                        time.sleep(max(0, slot - time.monotonic()))
                    self.wfile.write(chunk)
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass
            finally:
                if counted:
                    with lock:
                        active -= 1

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Server(("127.0.0.1", 0), Fixture) as server, tempfile.TemporaryDirectory(prefix="ufd-bench-") as folder:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        base = f"http://127.0.0.1:{server.server_address[1]}"
        folder = pathlib.Path(folder)
        binaries = [("current", exe)]
        if args.baseline:
            binaries.insert(0, ("baseline", args.baseline.resolve(strict=True)))
        commands = {label: [str(binary), "--data-dir", str(folder / label), "--quiet"]
                    for label, binary in binaries}
        for cmd in commands.values():
            accept_fixture_policy(cmd)
        results = []
        for repeat in range(args.repeats):
            for route, mode in [("single", "ultra-fast"), ("ranges", "lite"), ("ranges", "balanced"), ("ranges", "ultra-fast")]:
                if args.origin not in ("both", route) or (args.mode and args.mode != mode):
                    continue
                for label in (list(commands) if repeat % 2 == 0 else reversed(commands)):
                    cmd = commands[label]
                    target = folder / f"{label}-{route}-{mode}-{repeat}.bin"
                    with lock:
                        peak = active
                    start = time.monotonic()
                    process = subprocess.run(
                        [*cmd, "get", f"{base}/{route}/{mode}", "--allow-private", "--mode", mode,
                         "--sha256", digest, "--output", str(target)],
                        capture_output=True, encoding="utf-8", errors="replace", timeout=180)
                    elapsed = time.monotonic() - start
                    if process.returncode != 0:
                        raise RuntimeError(process.stdout + process.stderr)
                    record = json.loads(process.stdout)[0]
                    assert record["phase"] == "complete" and record["sha256"] == digest
                    with target.open("rb") as finished:
                        assert hashlib.file_digest(finished, "sha256").hexdigest() == digest
                    with lock:
                        observed = peak
                    results.append({"binary": label, "transport": route, "mode": mode, "run": repeat + 1, "mib": args.mib,
                                    "elapsed_seconds": round(elapsed, 3), "mib_per_second": round(args.mib / elapsed, 2),
                                    "elapsed_ms": record.get("elapsed_ms", {}),
                                    "peak_http_responses": observed})
                    target.unlink()
        print(json.dumps({"fixture": "loopback, wall time through safe publish", "response_kib": args.response_kib,
                          "shared_kib": args.shared_kib, "results": results}, indent=2))
        server.shutdown()
        thread.join()


if __name__ == "__main__":
    main()
