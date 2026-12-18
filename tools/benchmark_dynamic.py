"""Measure real HTTP lane changes during a repeatable congestion/recovery cycle.

Only the server knows the capacity curve. Counts come from outstanding response
bodies sampled at 50 ms, not the client's advertised concurrency. SHA-256 covers
the complete published file, including any suffixes returned to the queue.
"""

import argparse
from collections import Counter
from contextlib import ExitStack
from hashlib import file_digest, sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Lock, Thread
from time import monotonic, sleep

from fixture_policy import accept_fixture_policy


MIB = 1024 * 1024
CHUNK = 32 * 1024


def block(index):
    # Every 32 KiB has a distinct position, without retaining the whole file in RAM.
    return sha256(index.to_bytes(8, "little")).digest() * (CHUNK // 32)


def digest(size):
    value = sha256()
    for i in range(size // CHUNK):
        value.update(block(i))
    return value.hexdigest()


class State:
    def __init__(self, mode, case, size, expected, recovery):
        start = {"cold": 0, "wide": 12}.get(case, 3)
        self.windows = [] if case == "steady" else [(start, recovery)]
        if case == "waves":
            self.windows.append((recovery + 7, recovery + 17))
        self.size = size
        self.expected = expected
        self.lock = Lock()
        self.stop = Event()
        self.history = []
        self.origins = Counter()
        self.resumed_requests = None
        self.active = self.requests = self.sent = self.congested = 0
        self.start = None
        self.healthy, self.optimal = {
            "lite": (2, 1), "balanced": (7, 3), "ultra-fast": (8, 4)
        }[mode]
        if case == "wide":
            # At 16 in-flight responses each congested lane delivers roughly
            # one 32 KiB burst every 300 ms. Short samples can alias.
            self.healthy, self.optimal = 16, 5

    def slow(self, t):
        return any(begin <= t < end for begin, end in self.windows)

    def rate(self, t):
        # Healthy: 2 MiB/s per lane until the shared cap. Under congestion
        # each lane above the optimum reduces the server's aggregate capacity.
        n = self.active
        if self.slow(t):
            cap = 2 * self.optimal / (1 + 0.48 * max(0, n - self.optimal))
        else:
            cap = 2 * self.healthy
        return min(2.0, cap / n) * MIB

    def observe(self):
        while not self.stop.wait(0.05):
            with self.lock:
                if self.start is not None:
                    self.history.append((monotonic() - self.start, self.active))


class Server(ThreadingHTTPServer):
    request_queue_size = 64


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
        state = self.server.state
        match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
        if not match:
            self.send_error(400)
            return
        start, end = map(int, match.groups())
        if not 0 <= start <= end < state.size:
            self.send_error(416)
            return
        self.send_response(206)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Range", f"bytes {start}-{end}/{state.size}")
        self.send_header("Content-Length", str(end - start + 1))
        self.send_header("ETag", f'"{state.expected}"')
        self.end_headers()
        if start == end == 0:
            self.wfile.write(block(0)[:1])
            return
        with state.lock:
            state.start = state.start or monotonic()
            state.active += 1
            state.requests += 1
            state.origins[self.server.server_port] += 1
            if state.resumed_requests is not None:
                state.resumed_requests.append((start, end))
        try:
            due = monotonic()
            pos = start
            while pos <= end:
                idx, offset = divmod(pos, CHUNK)
                piece = block(idx)[offset:offset + min(end - pos + 1, CHUNK - offset)]
                with state.lock:
                    due += len(piece) / state.rate(monotonic() - state.start)
                sleep(max(0., due - monotonic()))
                self.wfile.write(piece)
                pos += len(piece)
                with state.lock:
                    state.sent += len(piece)
                    if state.slow(monotonic() - state.start):
                        state.congested += len(piece)
        finally:
            with state.lock:
                state.active -= 1


def restart_during_congestion(command, cli, root, state):
    # Terminate only the disposable child, after the scheduler has had time
    # to retire live lanes. Read the journal *after* the process is gone.
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        deadline = monotonic() + 30
        try:
            while state.start is None or monotonic() - state.start < 8:
                if proc.poll() is not None or monotonic() > deadline:
                    raise RuntimeError("process ended or timed out before the restart")
                sleep(0.05)
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=10)
    [journal] = (root / "data" / "staging").glob("*/source.checkpoint.json")
    doc = json.loads(journal.read_text(encoding="utf-8"))
    saved = [(int(start), part["end"]) for start, part in doc["ranges"].items()]
    assert saved and any((end + 1 - start) < doc["block_size"] for start, end in saved)
    with state.lock:
        state.resumed_requests = []
    result = subprocess.run([*cli, "resume", journal.parent.name, "--allow-private"],
                            capture_output=True, timeout=95)
    assert result.returncode == 0, (result.stderr, result.stdout)
    assert state.resumed_requests
    for begin, end in state.resumed_requests:
        assert not any(begin <= b and end >= a for a, b in saved), (begin, end, saved)
    return sum(b + 1 - a for a, b in saved)


def run(exe, mode, case, size, expected, strict, mirrors, restart, recovery):
    state = State(mode, case, size, expected, recovery)
    with TemporaryDirectory(prefix="ufd-lanes-") as tmp, ExitStack() as stack:
        servers = [stack.enter_context(Server(("127.0.0.1", 0), Handler)) for _ in range(2 if mirrors else 1)]
        root = Path(tmp)
        cli = [str(exe), "--quiet", "--data-dir", str(root / "data")]
        accept_fixture_policy(cli)
        for server in servers:
            server.state = state
        workers = [Thread(target=server.serve_forever, daemon=True) for server in servers]
        workers.append(Thread(target=state.observe, daemon=True))
        for worker in workers:
            worker.start()
        try:
            output = root / "download.bin"
            sources = [f"http://127.0.0.1:{server.server_port}/download.bin" for server in servers]
            mirror = ["--mirror-url", sources[1]] if mirrors else []
            start = monotonic()
            command = [*cli, "get", sources[0], *mirror, "--allow-private", "--mode", mode,
                       "--output", str(output), "--sha256", expected]
            reused = 0
            if restart:
                reused = restart_during_congestion(command, cli, root, state)
            else:
                result = subprocess.run(command, capture_output=True, timeout=95)
                if result.returncode:
                    raise RuntimeError(result.stderr + result.stdout)
            elapsed = monotonic() - start
            with output.open("rb") as f:
                assert file_digest(f, "sha256").hexdigest() == expected
        finally:
            state.stop.set()
            for server in servers:
                server.shutdown()
            for worker in workers:
                worker.join()

    def lanes(start, end):
        return [n for t, n in state.history if start <= t < end]

    # Ignore sub-window overlaps as old responses drain and the next one starts.
    series = [median(samples) for second in range(int(state.history[-1][0]))
              if (samples := lanes(second, second + 1))]
    early = median(series[9:12]) if case == "wide" else max(series[:3])
    late = median(lanes(recovery - 3, recovery))
    next_drop = state.windows[1][0] if len(state.windows) > 1 else len(series)
    restored = max(series[recovery:next_drop] or [0])
    row = dict(seconds=round(elapsed, 3), requests=state.requests,
               wire_mib=round(state.sent / MIB, 3), before=early, settled=late,
               recovered=restored, lanes_per_second=series, sha256_ok=True,
               requests_per_origin=list(state.origins.values()))
    if restart:
        row["checkpoint_reused_mib"] = round(reused / MIB, 3)
        return row
    if mirrors and strict:
        assert len(state.origins) == 2, row
    if state.windows:
        seconds = sum(end - start for start, end in state.windows)
        row["congested_mib_s"] = round(state.congested / MIB / seconds, 3)
        if strict:
            assert late < early and late <= state.optimal + 1 and restored > late, row
            if case == "wide":
                assert min(early, restored) >= 12, row
        if case == "waves":
            end = state.windows[1][1]
            row["settled_again"] = median(lanes(end - 3, end))
            row["recovered_again"] = max(series[end:] or [0])
            if strict:
                assert row["settled_again"] <= state.optimal + 1, row
                assert row["settled_again"] < min(restored, row["recovered_again"]), row
    elif strict:
        assert early >= min(6, state.healthy) and late >= state.healthy - 1, row
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="+")
    parser.add_argument("--mode", choices=("lite", "balanced", "ultra-fast"), default="ultra-fast")
    parser.add_argument("--case", choices=("step", "cold", "steady", "waves", "wide"), default="step",
                        help="waves tests two slowdowns. wide tests sparse arrivals at high concurrency")
    parser.add_argument("--restart", action="store_true", help="restart at 8s and verify saved ranges are skipped")
    parser.add_argument("--mirrors", action="store_true", help="use two origins sharing a bottleneck")
    parser.add_argument("--strict", action="store_true", help="check the last binary's response")
    parser.add_argument("--recover-at", type=int, choices=range(9, 16),
                        help="second at which the simulated bottleneck clears")
    parser.add_argument("--repeats", type=int, default=1)
    args = parser.parse_args()
    if args.case == "wide" and (args.mode != "ultra-fast" or args.recover_at is not None):
        parser.error("wide uses UltraFast and a fixed 12 to 26 second bottleneck")
    args.recover_at = args.recover_at or (26 if args.case == "wide" else 12)
    if args.restart and (args.case != "step" or args.mirrors or args.mode != "ultra-fast"):
        parser.error("--restart expects one UltraFast source and the default step case")
    if args.repeats < 1:
        parser.error("use one or more repeats")
    executables = [f.resolve(strict=True) for f in args.exe]
    runs = {exe: [] for exe in executables}
    size = {"lite": 72, "balanced": 224, "ultra-fast": 256}[args.mode] * MIB
    if args.case == "waves":
        size *= 2
    elif args.case == "wide":
        size *= 3
    expected = digest(size)
    for i in range(args.repeats):
        for exe in (executables if i % 2 == 0 else reversed(executables)):
            row = run(exe, args.mode, args.case, size, expected, args.strict and exe == executables[-1], args.mirrors, args.restart, args.recover_at)
            runs[exe].append(row)
            print(json.dumps(dict(exe=str(exe), repeat=i + 1, case=args.case, mode=args.mode, **row)),
                  flush=True)
    for exe, rows in runs.items():
        values = {key: median(row[key] for row in rows)
                  for key, value in rows[0].items() if type(value) in (int, float)}
        print(json.dumps(dict(exe=str(exe), mode=args.mode, case=args.case, mirrors=args.mirrors, recover_at=args.recover_at, median=values)))


if __name__ == "__main__":
    main()
