"""Verify interrupted downloads, process restart, and concurrent CLI use on loopback."""

import argparse
import concurrent.futures
import hashlib
import http.server
import json
import pathlib
import re
import subprocess
from policy_fixture import policy_version
import tempfile
import threading
import time


MIB = 1024 * 1024


def run(executable, jobs, mib, checkpoint_exe=None):
    sample = bytes((i * 31 + i // 13) % 251 for i in range(MIB))
    payload = sample * mib
    expected = hashlib.sha256(payload).hexdigest()
    traffic = {}
    stats_lock = threading.Lock()
    cut_once = threading.Event()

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
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
            start, end = map(int, match.groups()) if match else (0, len(payload) - 1)
            if not 0 <= start <= end < len(payload):
                self.send_error(416)
                return
            self.send_response(206 if match else 200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(end - start + 1))
            self.send_header("ETag", f'"{expected}"')
            self.send_header("Connection", "close")
            if match:
                self.send_header("Content-Range", f"bytes {start}-{end}/{len(payload)}")
            self.end_headers()
            self.close_connection = True
            with stats_lock:
                cut = self.path == "/truncated" and end > 0 and not cut_once.is_set()
                if cut:
                    cut_once.set()
            stop = min(end + 1, start + 16384) if cut else end + 1
            try:
                for at in range(start, stop, 32768):
                    block = payload[at : min(stop, at + 32768)]
                    self.wfile.write(block)
                    with stats_lock:
                        traffic[self.path] = traffic.get(self.path, 0) + len(block)
                    if self.path == "/restart" and end > 0:
                        time.sleep(0.005)
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

    with (
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server,
        tempfile.TemporaryDirectory(prefix="ufd-recovery-") as directory,
    ):
        root = pathlib.Path(directory)
        data = root / "UFD Files"
        base = f"http://127.0.0.1:{server.server_port}"
        cli = [str(executable), "--data-dir", str(data), "--quiet"]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def call(args):
            process = subprocess.run([*cli, *args], capture_output=True, encoding="utf-8", timeout=60)
            if process.returncode:
                raise RuntimeError(process.stdout + process.stderr)
            return process.stdout

        def get(route, target):
            return ["get", base + route, "--output", str(target), "--mode", "lite",
                    "--allow-private", "--sha256", expected]

        def verify(path):
            with path.open("rb") as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
                    raise RuntimeError(f"unexpected bytes in {path.name}")

        try:
            version = policy_version(call(["policy", "show"]))
            call(["policy", "accept", "--version", version])
            recovered = root / "retry.bin"
            call(get("/truncated", recovered))
            verify(recovered)
            if not cut_once.is_set():
                raise RuntimeError("the fixture did not interrupt a range")

            restarted = root / "restart.bin"
            starter = [str(checkpoint_exe or executable), *cli[1:]]
            if checkpoint_exe:
                old_version = policy_version(subprocess.check_output([*starter, "policy", "show"], encoding="utf-8"))
                subprocess.run([*starter, "policy", "accept", "--version", old_version], check=True, capture_output=True)
            with subprocess.Popen([*starter, *get("/restart", restarted)], stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, encoding="utf-8") as process:
                try:
                    deadline = time.monotonic() + 25
                    while time.monotonic() < deadline and process.poll() is None:
                        for checkpoint in (data / "staging").glob("*/source.checkpoint.json"):
                            try:
                                state = json.loads(checkpoint.read_text(encoding="utf-8"))
                            except (FileNotFoundError, PermissionError, json.JSONDecodeError):
                                continue
                            saved = len(state.get("blocks", {})) + len(state.get("ranges", {}))
                            count = (state["total"] + state["block_size"] - 1) // state["block_size"]
                            if 0 < saved < count and not restarted.exists():
                                job_id = checkpoint.parent.name
                                break
                        else:
                            time.sleep(0.02)
                            continue
                        break
                    else:
                        raise RuntimeError("no partial checkpoint observed before process exit")
                finally:
                    if process.poll() is None:
                        process.kill()
                    process.communicate(timeout=10)
            with stats_lock:
                before = traffic.get("/restart", 0)
            if checkpoint_exe:
                call(["policy", "accept", "--version", version])
            call(["resume", job_id, "--allow-private"])
            verify(restarted)
            with stats_lock:
                after = traffic["/restart"] - before
            if not 0 < after < len(payload):
                raise RuntimeError("the interrupted transfer did not reuse completed ranges")

            def concurrent_job(index):
                path = root / f"batch-{index:02}.bin"
                record = json.loads(call(get(f"/batch-{index:02}", path)))[0]
                if record["phase"] != "complete":
                    raise RuntimeError(f"batch job {index} did not complete")
                verify(path)

            start = time.monotonic()
            with concurrent.futures.ThreadPoolExecutor(max_workers=min(jobs, 8)) as workers:
                list(workers.map(concurrent_job, range(jobs)))
            elapsed = time.monotonic() - start
            records = json.loads(call(["jobs"]))
            if len(records) != 2 + jobs or any(item["phase"] != "complete" for item in records):
                raise RuntimeError("shared task records became inconsistent")
            print(json.dumps({
                "fixture": "local HTTP range server",
                "truncated_range_retried": True,
                "restart_checkpoint_blocks": saved,
                "restart_payload_bytes": len(payload),
                "restart_network_bytes": after,
                "resumed_from_other_binary": checkpoint_exe is not None,
                "concurrent_processes": min(jobs, 8),
                "completed_batch_jobs": jobs,
                "verified_batch_mib": jobs * mib,
                "batch_elapsed_seconds": round(elapsed, 3),
            }, indent=2))
        finally:
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=pathlib.Path)
    parser.add_argument("--jobs", type=int, default=12)
    parser.add_argument("--mib", type=int, default=24)
    parser.add_argument("--checkpoint-exe", type=pathlib.Path,
                        help="use an older executable to write the interrupted download before resuming with exe")
    args = parser.parse_args()
    if not (2 <= args.jobs <= 64 and 16 <= args.mib <= 256):
        parser.error("use 2–64 jobs and 16–256 MiB per file")
    checkpoint_exe = args.checkpoint_exe.resolve(strict=True) if args.checkpoint_exe else None
    run(args.exe.resolve(strict=True), args.jobs, args.mib, checkpoint_exe)


if __name__ == "__main__":
    main()
