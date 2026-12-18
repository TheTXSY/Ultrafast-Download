"""Measure the last 5% of a slow range and repeat-download ramp-up on loopback."""

import argparse
from hashlib import file_digest, sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
from queue import Empty, Queue
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from threading import Lock, Thread
from time import monotonic, sleep

MIB = 1024 * 1024
CHUNK = 32 * 1024
SLOW_START = 12 * MIB
TARGET_RATE = 8 * MIB
WARM_RATE_LIMIT = 17 * MIB // 2
PIECE = bytes((i * 37 + i // 53) % 253 for i in range(MIB))
WARM = PIECE * 96
PAYLOADS = {"/tail": PIECE * 16, "/first": WARM, "/second": WARM}
DIGESTS = {route: sha256(data).hexdigest() for route, data in PAYLOADS.items()}


class Fixture(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass

    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass

    def do_GET(self):
        data = PAYLOADS.get(self.path)
        match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
        if data is None or match is None:
            self.send_error(400)
            return
        start, end = map(int, match.groups())
        if not 0 <= start <= end < len(data):
            self.send_error(416)
            return
        self.send_response(206)
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
        self.send_header("ETag", f'"{DIGESTS[self.path]}"')
        self.end_headers()
        if start == end:
            self.wfile.write(data[start:start + 1])
            return
        rate = MIB
        if self.path == "/tail":
            rate = MIB // 3 if start == SLOW_START else 12 * MIB
        due = monotonic()
        for offset in range(start, end + 1, CHUNK):
            chunk = data[offset:min(offset + CHUNK, end + 1)]
            due += len(chunk) / rate
            sleep(max(0, due - monotonic()))
            if self.path != "/tail":
                with self.server.rate_lock:
                    slot = max(monotonic(), self.server.next_slot) + len(chunk) / WARM_RATE_LIMIT
                    self.server.next_slot = slot
                sleep(max(0, slot - monotonic()))
            self.wfile.write(chunk)


def run(exe, base):
    with TemporaryDirectory(prefix="ufd-adaptive-") as tmp:
        root = Path(tmp)
        with subprocess.Popen(
            [str(exe), "--data-dir", str(root), "desktop-session"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8",
        ) as child:
            packets = Queue()

            def read():
                for line in child.stdout:
                    packets.put((monotonic(), json.loads(line)))
                packets.put((monotonic(), None))

            reader = Thread(target=read, daemon=True)
            reader.start()
            next_id = 0

            def request(op, **kwargs):
                nonlocal next_id
                next_id += 1
                child.stdin.write(json.dumps({"id": next_id, "op": op, **kwargs}) + "\n")
                child.stdin.flush()
                for _, packet in receive():
                    if packet.get("id") == next_id:
                        if "error" in packet:
                            raise RuntimeError(packet["error"])
                        return packet.get("value")

            def receive():
                try:
                    while True:
                        at, packet = packets.get(timeout=40)
                        if packet is None:
                            raise RuntimeError("desktop-session exited during benchmark")
                        yield at, packet
                except Empty as error:
                    raise RuntimeError("desktop-session stopped sending progress") from error

            def transfer(route, measure_warm):
                size = len(PAYLOADS[route])
                name = route[1:] + ".bin"
                started = monotonic()
                job = request(
                    "download", local=True, action={"kind": "original"},
                    asset={"url": base + route, "title": name, "kind": "file", "bytes": size,
                           "sha256": DIGESTS[route]},
                )["queued"]
                tail_start = network_done = first_target_sample = ramp = None
                last_at, last_bytes = started, 0
                for at, packet in receive():
                    progress = packet.get("value") or {}
                    if not isinstance(progress, dict) or progress.get("id") != job:
                        continue
                    phase = progress.get("phase")
                    if phase in ("failed", "paused", "quarantined", "awaiting-scan"):
                        raise RuntimeError(progress)
                    if phase in ("downloading", "verifying") and packet.get("event") == "progress":
                        received = progress["received"]
                        if received >= size * 0.95 and tail_start is None:
                            fraction = (size * .95 - last_bytes) / (received - last_bytes)
                            tail_start = last_at + (at - last_at) * fraction
                        if received == size and network_done is None:
                            network_done = at
                        last_at, last_bytes = at, received
                        if measure_warm and ramp is None and phase == "downloading":
                            if progress.get("recent_bytes", 0) >= TARGET_RATE:
                                if first_target_sample is None:
                                    first_target_sample = at
                                elif at - first_target_sample >= .12:
                                    ramp = first_target_sample - started
                            else:
                                first_target_sample = None
                    if packet.get("event") == "job" and phase == "complete":
                        with Path(progress["path"]).open("rb") as output:
                            assert file_digest(output, "sha256").hexdigest() == DIGESTS[route]
                        if measure_warm:
                            assert ramp is not None, f"{route} did not reach {TARGET_RATE // MIB} MiB/s"
                            return ramp, at - started
                        assert tail_start is not None and network_done is not None
                        return network_done - tail_start, at - started

            try:
                state = request("init")
                version = state["version"]
                if version not in ("1", "3", "4"):
                    raise ValueError(f"Unrecognized fixture policy v{version}")
                request("accept", version=version, policyHash=state.get("policyHash"))
                request("settings", performance="lite")
                tail, tail_total = transfer("/tail", False)
                request("settings", performance="ultra-fast")
                first, first_total = transfer("/first", True)
                second, second_total = transfer("/second", True)
                return dict(tail=tail, tail_total=tail_total, first=first, first_total=first_total,
                            second=second, second_total=second_total)
            finally:
                child.stdin.close()
                try:
                    child.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    child.kill()
                reader.join(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="+")
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    executables = [exe.resolve(strict=True) for exe in args.exe]
    results = {str(exe): [] for exe in executables}
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        server.rate_lock = Lock()
        server.next_slot = 0.
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for repeat in range(args.repeats):
                for exe in (executables if repeat % 2 == 0 else reversed(executables)):
                    result = run(exe, f"http://127.0.0.1:{server.server_port}")
                    results[str(exe)].append(result)
                    print(json.dumps({"exe": str(exe), "trial": repeat + 1, **result}), flush=True)
            for exe, runs in results.items():
                print(json.dumps({"exe": exe, "median_seconds": {
                    key: round(median(run[key] for run in runs), 3) for key in runs[0]
                }}))
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main()
