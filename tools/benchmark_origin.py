"""Compare single and concurrent downloads against one local, rate-limited origin."""

from fixture_policy import accept_fixture_policy
import argparse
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


MIB = 1024 * 1024
CHUNK = 32 * 1024
PIECE = bytes((i * 37 + i // 53) % 253 for i in range(MIB))
FILES = {48: PIECE * 48, 32: PIECE * 32}
DIGESTS = {size: sha256(data).hexdigest() for size, data in FILES.items()}
CASES = ("single", "three", "changing")


class Scenario:
    def __init__(self, case):
        self.size = 48 if case == "single" else 32
        self.count = 1 if case == "single" else 3
        self.case = case
        self.lock = Lock()
        self.active = self.peak = self.sent = 0
        self.slot = 0.0
        self.last = [0.0] * self.count
        self.gaps = [0.0] * self.count
        self.before = self.after = 0
        self.settled_peak = 0
        self.changed_at = None
        self.changes = []

    def lanes(self, start, end):
        # Time-weighted occupancy excludes millisecond overlaps and the final drain.
        intervals = self.changes + [(end, 0)]
        occupied = sum(max(0., min(t1, end) - max(t0, start)) * lanes
                       for (t0, lanes), (t1, _) in zip(intervals, intervals[1:]))
        return round(occupied / (end - start), 2)

    def reserve(self, length):
        with self.lock:
            now = monotonic()
            if self.case == "changing" and self.sent >= self.size * self.count * MIB // 3:
                self.changed_at = self.changed_at or now
            cap = 4 if self.changed_at else 8
            self.slot = max(self.slot, now) + length / (cap * MIB)
            return self.slot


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
        scenario = self.server.scenario
        name = re.fullmatch(r"/file-(\d+)\.bin", self.path)
        request = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
        if not name or not request:
            self.send_error(400)
            return
        index = int(name[1])
        start, end = map(int, request.groups())
        data = FILES[scenario.size]
        if index >= scenario.count or not 0 <= start <= end < len(data):
            self.send_error(416)
            return
        self.send_response(206)
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
        self.send_header("ETag", f'"{DIGESTS[scenario.size]}"')
        self.end_headers()
        if start == end:
            self.wfile.write(data[start:start + 1])
            return
        with scenario.lock:
            scenario.active += 1
            scenario.changes.append((monotonic(), scenario.active))
            scenario.peak = max(scenario.peak, scenario.active)
        try:
            due = monotonic()
            for at in range(start, end + 1, CHUNK):
                chunk = data[at:min(at + CHUNK, end + 1)]
                due += len(chunk) / (1.5 * MIB)
                sleep(max(0, due - monotonic()))
                deadline = scenario.reserve(len(chunk))
                sleep(max(0, deadline - monotonic()))
                self.wfile.write(chunk)
                with scenario.lock:
                    now = monotonic()
                    previous = scenario.last[index] or scenario.start
                    scenario.gaps[index] = max(scenario.gaps[index], now - previous)
                    scenario.last[index] = now
                    scenario.sent += len(chunk)
                    if scenario.changed_at:
                        scenario.after += len(chunk)
                        if now - scenario.changed_at >= 6:
                            scenario.settled_peak = max(scenario.settled_peak, scenario.active)
                    else:
                        scenario.before += len(chunk)
        finally:
            with scenario.lock:
                scenario.active -= 1
                scenario.changes.append((monotonic(), scenario.active))


def run(exe, case):
    scenario = Scenario(case)
    with (
        TemporaryDirectory(prefix="ufd-origin-") as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server,
    ):
        root = Path(tmp)
        base = f"http://127.0.0.1:{server.server_port}"
        server.scenario = scenario
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        cli = [str(exe), "--quiet", "--data-dir", str(root)]
        try:
            accept_fixture_policy(cli)
            urls = [f"{base}/file-{i}.bin" for i in range(scenario.count)]
            scenario.start = monotonic()
            result = subprocess.run([*cli, "get", "--mode", "ultra-fast", "--allow-private", *urls],
                                    capture_output=True, text=True, encoding="utf-8", timeout=90)
            end = monotonic()
            if result.returncode:
                raise RuntimeError(result.stderr + result.stdout)
            records = json.loads(result.stdout)
            assert len(records) == scenario.count
            for record in records:
                assert record["phase"] == "complete", record
                with (root / record["destination"]).open("rb") as output:
                    assert file_digest(output, "sha256").hexdigest() == DIGESTS[scenario.size]
            with scenario.lock:
                seconds = end - scenario.start
                report = {
                    "seconds": round(seconds, 3),
                    "mib_s": round(scenario.size * scenario.count / seconds, 3),
                    "peak_requests": scenario.peak,
                    "longest_wire_gap": round(max(scenario.gaps), 3),
                    "job_wire_finish": [round(t - scenario.start, 3) for t in scenario.last],
                }
                if scenario.changed_at:
                    report["changed_at"] = round(scenario.changed_at - scenario.start, 3)
                    report["post_change_mib_s"] = round(scenario.after / MIB / (end - scenario.changed_at), 3)
                    report["settled_peak"] = scenario.settled_peak
                    change = scenario.changed_at
                    report["before_lanes"] = scenario.lanes(change - 2, change)
                    report["settled_lanes"] = scenario.lanes(change + 6, change + 12)
                return report
        finally:
            server.shutdown()
            worker.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", nargs="+", type=Path)
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    binaries = [path.resolve(strict=True) for path in args.exe]
    samples = {(exe, case): [] for exe in binaries for case in CASES}
    for repeat in range(args.repeats):
        for case in CASES:
            for exe in (binaries if repeat % 2 == 0 else reversed(binaries)):
                row = run(exe, case)
                samples[exe, case].append(row)
                print(json.dumps(dict(exe=str(exe), case=case, repeat=repeat + 1, **row)), flush=True)
    for (exe, case), rows in samples.items():
        print(json.dumps({"exe": str(exe), "case": case, "median": {
            key: round(median(row[key] for row in rows), 3)
            for key, value in rows[0].items() if isinstance(value, (int, float))
        }}))


if __name__ == "__main__":
    main()
