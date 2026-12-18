"""Exercise full downloads, short ranges and interrupted bodies on loopback."""

import argparse
from collections import Counter
from hashlib import file_digest, sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from threading import Lock, Thread
from time import monotonic, sleep

from fixture_policy import accept_fixture_policy

MIB = 1 << 20
DATA = b"".join(sha256(i.to_bytes(4)).digest() * 2048 for i in range(384))
SHA = sha256(DATA).hexdigest()
CASES = ("interrupted", "capped", "busy", "whole", "open", "no-etag", "mirror", "ignored")


REJECTIONS = ("replaced", "bad-offset", "short-get", "login.mp4", "bad-digest")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass

    def do_GET(self):
        _, run, case = self.path.split("/")
        requested = self.headers.get("Range", "")
        with self.server.lock:
            stats = self.server.stats[run]
            stats["requests"] += 1
            first = stats["requests"] == 1
        if case == "login.mp4" or (case == "short-get" and not first):
            content = b"<html>login</html>" if case == "login.mp4" else DATA[:32]
            self.send_response(200)
            self.send_header("Content-Type", "text/html" if case == "login.mp4" else "application/octet-stream")
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            self.wfile.write(content)
            return
        if (case == "busy" and first) or case == "unavailable":
            self.send_response(503)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        match = re.fullmatch(r"bytes=(\d+)-(\d*)", requested)
        partial = match and case not in ("whole", "mirror")
        start, end = 0, len(DATA) - 1
        if partial:
            start, last = match.groups()
            start = int(start)
            end = int(last) if last else end
            if case in ("capped", "open"):
                end = min(end, start + 512 * 1024 - 1)
            if case == "ignored" and self.headers.get("If-Range"):
                partial = False
                start, end = 0, len(DATA) - 1
        self.send_response(206 if partial else 200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(end - start + 1))
        if case not in ("no-etag", "open", "short-get", "bad-digest"):
            self.send_header("ETag", '"changed"' if case == "replaced" and not first else '"snapshot"')
        if partial:
            declared = start + int(case == "bad-offset" and not first)
            self.send_header("Content-Range", f"bytes {declared}-{end}/{len(DATA)}")
        self.end_headers()
        if start == end:
            self.wfile.write(DATA[start:start + 1])
            return
        with self.server.lock:
            interrupt = not stats["failures"] and (
                (case == "interrupted" and start == 0) or case == "whole"
            )
            if interrupt:
                stats["failures"] += 1
                self.close_connection = True
                end = start + 3 * MIB - 1
            stats["body_bytes"] += end - start + 1
            stats["resumed_3mib"] += int(start == 3 * MIB)
            stats["active"] += 1
            stats["peak"] = max(stats["peak"], stats["active"])
        try:
            due = monotonic()
            for offset in range(start, end + 1, 65536):
                due += 1 / 256  # 16 MiB/s per response
                sleep(max(0, due - monotonic()))
                chunk = DATA[offset:min(offset + 65536, end + 1)]
                self.wfile.write(chunk)
                with self.server.lock:
                    stats["written"] += len(chunk)
        finally:
            with self.server.lock:
                stats["active"] -= 1


def trial(server, exe, case, strict):
    with TemporaryDirectory(prefix="ufd-recovery-") as folder:
        output = Path(folder) / "out.bin"
        cli = [str(exe), "--quiet", "--data-dir", str(Path(folder) / "data")]
        accept_fixture_policy(cli)
        run = str(len(server.stats))
        stats = server.stats[run] = Counter()
        prefix = f"http://127.0.0.1:{server.server_port}/{run}/"
        url = prefix + ("unavailable" if case == "mirror" else case)
        args = [*cli, "get", url, "--allow-private", "--mode", "ultra-fast", "--output", str(output)]
        if case != "open" and case not in REJECTIONS:
            args += ["--sha256", SHA]
        elif case == "bad-digest":
            args += ["--sha256", "0" * 64]
        if case == "mirror":
            args += ["--mirror-url", prefix + "mirror"]
        start = monotonic()
        result = subprocess.run(args, capture_output=True, timeout=35)
        elapsed = monotonic() - start
        if case in REJECTIONS:
            rejected = not output.exists() and stats["requests"] > 0 and (
                result.returncode != 0 or b"quarantined" in result.stdout
            )
            if strict:
                assert rejected, (case, result.stdout, result.stderr)
            return dict(ok=rejected, seconds=round(elapsed, 3), rejected=rejected, requests=stats["requests"])
        ok = result.returncode == 0 and output.is_file()
        if ok:
            with output.open("rb") as f:
                assert file_digest(f, "sha256").hexdigest() == SHA
        else:
            assert not output.exists(), "failed transfer published a file"
        if strict:
            assert ok, (case, result.stdout, result.stderr)
            if case == "interrupted":
                assert stats["resumed_3mib"] == 1 and stats["written"] == len(DATA), stats
            if case == "no-etag":
                assert stats["peak"] > 1, stats
        return dict(ok=ok, seconds=round(elapsed, 3), requests=stats["requests"],
                    peak=stats["peak"], requested_mib=round(stats["body_bytes"] / MIB, 3),
                    written_mib=round(stats["written"] / MIB, 3))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="+")
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--case", choices=CASES + REJECTIONS, action="append")
    parser.add_argument("--negative", action="store_true", help="also verify rejection of incorrect responses")
    parser.add_argument("--strict", action="store_true", help="require the last binary to pass")
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("use one or more repeats")
    executables = [exe.resolve(strict=True) for exe in args.exe]
    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.stats = {}
        server.lock = Lock()
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for case in args.case or (CASES + REJECTIONS if args.negative else CASES):
                runs = {exe: [] for exe in executables}
                for i in range(args.repeats):
                    for exe in (executables if i % 2 == 0 else reversed(executables)):
                        runs[exe].append(trial(server, exe, case, args.strict and exe == executables[-1]))
                for exe, results in runs.items():
                    times = [r["seconds"] for r in results if r["ok"]]
                    print(json.dumps(dict(case=case, exe=str(exe), runs=results,
                                          median_success_s=median(times) if times else None)), flush=True)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
