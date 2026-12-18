"""Compare packaged cores on local VOD. FFmpeg and ffprobe stay off the cores' PATH."""
from fixture_policy import accept_fixture_policy
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import gzip
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import threading
import time


class Stats:
    def __init__(self):
        self.calls = Counter()
        self.active = self.peak = 0
        self.completed = []
        self.started = time.monotonic()
        self.depths = []


class Fixture(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64

    def __init__(self, files):
        super().__init__(("127.0.0.1", 0), Handler)
        self.files = files
        self.lock = threading.Lock()
        self.stats = {}
        self.manifests = Counter()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        _, run, name = self.path.split("/", 2)
        body = self.server.files.get(name)
        if body is None:
            self.send_error(404)
            return
        if name.endswith((".m3u8", ".mpd")):
            with self.server.lock:
                self.server.manifests[run, name] += 1
                attempt = self.server.manifests[run, name]
            if run == "fault" and attempt == 1:
                self.send_error(502)
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/dash+xml" if name.endswith(".mpd") else "application/vnd.apple.mpegurl")
            if run == "fault":
                body = gzip.compress(b"\xef\xbb\xbf" + body)
                self.send_header("Content-Encoding", "gzip")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if name == "all.mp4":
            start, end = map(int, self.headers["Range"].removeprefix("bytes=").split("-"))
            self.send_response(206)
            total = 0 if run == "invalid-range" else len(body)
            self.send_header("Content-Range", f"bytes {start}-{end}/{total}")
            self.send_header("Content-Length", str(end - start + 1))
            self.end_headers()
            try:
                self.wfile.write(body[start:end + 1])
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass
            return
        with self.server.lock:
            stats = self.server.stats.setdefault(run, Stats())
            stats.calls[name] += 1
            attempt = stats.calls[name]
            stats.active += 1
            stats.peak = max(stats.peak, stats.active)
        try:
            if run.startswith("adaptive-"):
                # Time sharing slows every response when too many are in flight.
                remaining = 0.18
                previous = time.monotonic()
                while remaining > 0:
                    time.sleep(0.01)
                    now = time.monotonic()
                    age = now - stats.started
                    with self.server.lock:
                        count = stats.active
                        if not stats.depths or age - stats.depths[-1][0] >= 0.05:
                            stats.depths.append((age, count))
                    capacity = 3 / (1 + 0.55 * max(0, count - 3)) if 2.5 <= age < 12 else 6
                    remaining -= (now - previous) * min(1., capacity / count)
                    previous = now
            else:
                time.sleep((0.24 if name == "s00.m4s" else 0.08) * self.server.latency_scale)
            if run == "missing" and name == "s01.m4s":
                self.send_error(404)
                return
            if run == "fault" and name == "s01.m4s" and attempt == 1:
                self.send_error(503)
                return
            if run == "limited" and name == "s00.m4s" and attempt == 1:
                self.send_response(429)
                self.send_header("Content-Length", "0")
                self.send_header("Retry-After", "1")
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if run == "fault" and name == "s00.m4s" and attempt == 1:
                self.wfile.write(body[:len(body) // 2])
            else:
                self.wfile.write(body)
                with self.server.lock:
                    stats.completed.append(name)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass
        finally:
            with self.server.lock:
                stats.active -= 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("ufd", "baseline", "ffmpeg", "scratch"):
        parser.add_argument("--" + field, type=Path, required=True)
    parser.add_argument("--baseline-prefetch", type=int, default=4)
    parser.add_argument("--baseline-ultra-prefetch", type=int, default=6)
    parser.add_argument("--latency-scale", type=float, default=1.0)
    parser.add_argument("--adaptive", action="store_true", help="measure long-playlist congestion")
    parser.add_argument("--dual", action="store_true", help="check split tracks with ffprobe next to FFmpeg")
    args = parser.parse_args()
    if args.latency_scale <= 0:
        parser.error("--latency-scale must be positive")
    args.scratch.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["PATH"] = os.path.join(env.get("SystemRoot", ""), "System32") if os.name == "nt" else "/nonexistent"
    with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
        root = Path(tmp).resolve()
        subprocess.run([str(args.ffmpeg.resolve()), "-v", "error", "-f", "lavfi", "-i",
                        "testsrc2=size=192x108:rate=12", "-f", "lavfi", "-i", "sine=frequency=640",
                        "-t", "9", "-c:v", "libx264", "-g", "6", "-keyint_min", "6", "-sc_threshold", "0",
                        "-c:a", "aac", "-f", "hls", "-hls_time", "0.5", "-hls_playlist_type", "vod",
                        "-hls_segment_type", "fmp4", "-hls_segment_filename", "s%02d.m4s", "vod.m3u8"],
                       cwd=root, check=True, timeout=60)
        files = {f.name: f.read_bytes() for f in root.iterdir()}
        pieces = [line for line in files["vod.m3u8"].decode().splitlines() if line and not line.startswith("#")]
        expected = files["init.mp4"] + b"".join(files[name] for name in pieces)
        offset = len(files["init.mp4"])
        ranged = ["#EXTM3U", f'#EXT-X-MAP:URI="all.mp4",BYTERANGE="{offset}@0"']
        for name in pieces:
            size = len(files[name])
            ranged.extend(["#EXTINF:0.5,", f"#EXT-X-BYTERANGE:{size}@{offset}", "all.mp4"])
            offset += size
        files["all.mp4"] = expected
        files["ranges.m3u8"] = ("\n".join([*ranged, "#EXT-X-ENDLIST"]) + "\n").encode()
        if args.adaptive:
            subprocess.run([str(args.ffmpeg.resolve()), "-v", "error", "-f", "lavfi", "-i",
                            "testsrc2=size=96x54:rate=4", "-t", "180", "-c:v", "libx264",
                            "-threads", "2", "-g", "2", "-sc_threshold", "0", "-f", "hls",
                            "-hls_time", "0.5", "-hls_playlist_type", "vod", "-hls_segment_type", "fmp4",
                            "-hls_fmp4_init_filename", "long-init.mp4", "-hls_segment_filename",
                            "long-%03d.m4s", "long.m3u8"], cwd=root, check=True, timeout=60)
            files.update({file.name: file.read_bytes() for file in root.glob("long*")})
            long_parts = [s for s in files["long.m3u8"].decode().splitlines() if s and not s.startswith("#")]
            long_expected = files["long-init.mp4"] + b"".join(files[s] for s in long_parts)
        if args.dual:
            for prefix, source, codec in [
                ("v", "testsrc2=size=192x108:rate=12", ["-c:v", "libx264", "-g", "6", "-keyint_min", "6", "-sc_threshold", "0"]),
                ("a", "sine=frequency=640", ["-c:a", "aac"]),
            ]:
                subprocess.run([str(args.ffmpeg.resolve()), "-v", "error", "-f", "lavfi", "-i", source, "-t", "9",
                                *codec, "-threads", "2", "-f", "hls", "-hls_time", "0.5", "-hls_playlist_type", "vod",
                                "-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", prefix + "-init.mp4",
                                "-hls_segment_filename", prefix + "%02d.m4s", prefix + ".m3u8"],
                               cwd=root, check=True, timeout=60)
                for file in root.glob(prefix + "*"):
                    files[file.name] = file.read_bytes()
            files["master.m3u8"] = (
                '#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="audio",NAME="Sound",DEFAULT=YES,URI="a.m3u8"\n'
                '#EXT-X-STREAM-INF:BANDWIDTH=500000,AUDIO="audio"\nv.m3u8\n'
            ).encode()
            def adaptation(prefix, kind):
                segments = [line for line in files[prefix + ".m3u8"].decode().splitlines()
                            if line and not line.startswith("#")]
                # Use the actual source, independent of the output from either core.
                (root / f"source-{prefix}.mp4").write_bytes(
                    files[prefix + "-init.mp4"] + b"".join(files[s] for s in segments))
                urls = "".join(f'<SegmentURL media="{s}"/>' for s in segments)
                return (f'<AdaptationSet contentType="{kind}"><Representation id="{prefix}">'
                        f'<SegmentList><Initialization sourceURL="{prefix}-init.mp4"/>{urls}'
                        '</SegmentList></Representation></AdaptationSet>')

            files["master.mpd"] = ("<MPD><Period>" + adaptation("v", "video") + adaptation("a", "audio")
                                   + "</Period></MPD>").encode()
        with Fixture(files) as server:
            server.latency_scale = args.latency_scale
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                base = f"http://127.0.0.1:{server.server_port}"
                current, old = args.ufd.resolve(), args.baseline.resolve()

                def command(exe):
                    data = root / ("current-data" if exe == current else "baseline-data")
                    return [str(exe), "--quiet", "--data-dir", str(data)]

                def cli(exe, *argv, check=True):
                    return subprocess.run([*command(exe), *argv],
                                          capture_output=True, encoding="utf-8", errors="replace", env=env,
                                          timeout=90, check=check)

                def fetch(exe, run, mode="balanced", failure=False, extra=(), playlist="vod.m3u8", compare=True):
                    output = root / (run + ".mp4")
                    start = time.perf_counter()
                    result = cli(exe, "get", base + "/" + run + "/" + playlist, "--allow-private", "--output",
                                 str(output), "--mode", mode, *extra, check=False)
                    elapsed = time.perf_counter() - start
                    if failure:
                        assert result.returncode and not output.exists(), (run, result.stderr)
                    else:
                        assert result.returncode == 0, (run, result.stderr)
                        if compare:
                            assert output.read_bytes() == expected, run
                    return elapsed

                for exe in (old, current):
                    accept_fixture_policy(command(exe), env=env)
                if args.adaptive:
                    for label, exe in (("old", old), ("new", current)):
                        run = "adaptive-" + label
                        total = fetch(exe, run, "ultra-fast", playlist="long.m3u8", compare=False)
                        assert (root / (run + ".mp4")).read_bytes() == long_expected
                        stats = server.stats[run]
                        assert len(stats.calls) == len(long_parts) + 1 and max(stats.calls.values()) == 1
                        depths = [median(values) for i in range(int(total))
                                  if (values := [n for t, n in stats.depths if i <= t < i + 1])]
                        print(json.dumps(dict(run=run, verified_bytes=len(long_expected), seconds=round(total, 3),
                                              segment_calls=len(stats.calls), active_per_second=depths)), flush=True)
                        if label == "new":
                            assert max(depths[:2]) == 6 and median(depths[8:12]) < 6, depths
                            assert max(depths[12:]) > median(depths[8:12]), depths
                timings = {"old": [], "new": []}
                for i in range(3):
                    for label, exe in ([("old", old), ("new", current)] if i % 2 == 0 else [("new", current), ("old", old)]):
                        run = f"{label}-{i}"
                        timings[label].append(fetch(exe, run))
                        peak = server.stats[run].peak
                        assert peak == (args.baseline_prefetch if label == "old" else 4), (run, peak)
                ultra = {"old": [], "new": []}
                for i in range(3):
                    for label, exe in ([("old", old), ("new", current)] if i % 2 == 0 else [("new", current), ("old", old)]):
                        run = f"ultra-{label}-{i}"
                        ultra[label].append(fetch(exe, run, "ultra-fast"))
                        expected_peak = args.baseline_ultra_prefetch if label == "old" else 6
                        assert server.stats[run].peak == expected_peak, (run, server.stats[run].peak)
                for mode, peak in [("lite", 2)]:
                    fetch(current, mode, mode)
                    assert server.stats[mode].peak == peak, (mode, server.stats[mode].peak)
                fetch(current, "fault")
                faults = server.stats["fault"]
                assert server.manifests["fault", "vod.m3u8"] == 2
                assert faults.calls["s00.m4s"] == faults.calls["s01.m4s"] == 2
                assert faults.completed.index("s02.m4s") < faults.completed.index("s00.m4s")
                limited = fetch(current, "limited")
                assert limited >= 1 and server.stats["limited"].calls["s00.m4s"] == 2
                fetch(current, "missing", failure=True)
                assert server.stats["missing"].calls["s01.m4s"] == 1
                fetch(current, "budget", failure=True, extra=("--max-bytes", str(len(expected) - 1)))
                fetch(current, "range", playlist="ranges.m3u8")
                fetch(current, "invalid-range", failure=True, playlist="ranges.m3u8")
                with ThreadPoolExecutor(max_workers=2) as pool:
                    list(pool.map(lambda run: fetch(current, run), ["parallel-1", "parallel-2"]))
                if args.dual:
                    ffprobe = args.ffmpeg.resolve().with_name("ffprobe" + args.ffmpeg.suffix)

                    def packets(path, stream, *, raw=False):
                        flags = ["-ignore_editlist", "1"] if raw else []
                        data = subprocess.check_output([
                            str(ffprobe), "-v", "error", *flags, "-select_streams", stream + ":0",
                            "-show_entries", "packet=pts_time,dts_time,data_hash", "-show_data_hash", "sha256",
                            "-of", "json", str(path)], timeout=20)
                        entries = json.loads(data)["packets"]
                        assert entries, (path.name, stream, "empty track")
                        return [(p["pts_time"], p["dts_time"], p["data_hash"]) for p in entries]

                    reference = {s: packets(root / f"source-{s}.mp4", s) for s in ("v", "a")}

                    def verify_track(path, stream):
                        actual = packets(path, stream)
                        expected_track = reference[stream]
                        assert actual == expected_track, (path.name, stream, len(actual), len(expected_track))

                    dual = {"old": [], "new": []}
                    baseline_timeline_ok = True
                    for i in range(3):
                        pairs = [("old", old), ("new", current)]
                        if i % 2:
                            pairs.reverse()
                        for label, exe in pairs:
                            run = f"dual-{label}-{i}"
                            dual[label].append(fetch(exe, run, "ultra-fast", playlist="master.m3u8", compare=False))
                        for stream, original in reference.items():
                            verify_track(root / f"dual-new-{i}.mp4", stream)
                            baseline = root / f"dual-old-{i}.mp4"
                            if packets(baseline, stream) != original:
                                # Older flat muxers can leave an open edit from the fMP4 init.
                                # Report that separately and still require all baseline payloads.
                                baseline_timeline_ok = False
                                raw = packets(baseline, stream, raw=True)
                                assert [p[2] for p in raw] == [p[2] for p in original], (baseline.name, stream)
                    fetch(current, "dual-dash", "ultra-fast", playlist="master.mpd", compare=False)
                    for stream in reference:
                        verify_track(root / "dual-dash.mp4", stream)
                    sizes = [(root / f"source-{s}.mp4").stat().st_size for s in ("v", "a")]
                    shared_limit = max(sizes) + min(sizes) // 2
                    audio_checks = {}
                    for name in ("master.m3u8", "master.mpd"):
                        run = "only-" + name.rsplit(".", 1)[1]
                        fetch(current, run, "ultra-fast", playlist=name, compare=False,
                              extra=("--original-audio", "--max-bytes", str(shared_limit)))
                        verify_track(root / f"{run}.mp4", "a")
                        assert not server.manifests[run, "v.m3u8"]
                        assert not any(n.startswith("v") for n in server.stats[run].calls)
                        audio_checks[name] = {"video_requests": 0, "audio_bytes": sizes[1],
                                              "video_bytes_saved": sizes[0], "same_audio_hash": True}
                    print(json.dumps(audio_checks))
                    fetch(current, "dual-budget", "ultra-fast", failure=True, extra=("--max-bytes", str(shared_limit)),
                          playlist="master.m3u8", compare=False)
                    print(json.dumps({"dual_track_median_s": {k: round(median(v), 3) for k, v in dual.items()},
                                      "baseline_timeline_matches_source": baseline_timeline_ok,
                                      "verified_packets_per_manifest": {s: len(v) for s, v in reference.items()},
                                      "hls_and_dash_timestamps_match_source": True,
                                      "audio_and_video_payloads_identical": True, "shared_budget_verified": True}))
                print(json.dumps({"segments": len(pieces), "verified_bytes": len(expected),
                                  "balanced_median_s": {k: round(median(v), 3) for k, v in timings.items()},
                                  "ultra_fast_median_s": {k: round(median(v), 3) for k, v in ultra.items()},
                                  "per_mode_peak": [2, 4, 6], "transient_retries_verified": 4,
                                  "out_of_order": True, "permanent_error_and_budget_no_output": True,
                                  "validated_ranges": True, "parallel_jobs": 2}, ensure_ascii=False))
            finally:
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
