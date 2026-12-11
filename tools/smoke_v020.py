"""Verify the shared Rust core using controlled file, web, media and BitTorrent fixtures."""

import argparse
from collections import Counter
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import socket
import socketserver
import struct
import subprocess
from policy_fixture import policy_version
import sys
import tempfile
from threading import Event, Lock, Thread
import time
from urllib.parse import quote, urlsplit
import zipfile

sys.dont_write_bytecode = True
from smoke_components import bencode


class MetadataSeed(socketserver.StreamRequestHandler):
    """Serve a test-owned BEP 9 metadata record and ordinary requested pieces."""

    def message(self, data):
        self.wfile.write(struct.pack(">I", len(data)) + data)

    def handle(self):
        self.request.settimeout(10)
        try:
            request = self.rfile.read(68)
            if len(request) != 68 or request[28:48] != self.server.info_hash:
                return
            flags = b"\0" * 5 + b"\x10" + b"\0" * 2
            self.wfile.write(b"\x13BitTorrent protocol" + flags + self.server.info_hash + b"-UF0200-000000000001")
            self.message(b"\x14\x00" + bencode({b"m": {b"ut_metadata": 3}, b"metadata_size": len(self.server.info_bytes)}))
            pieces = len(self.server.payload) // 16384
            bits = bytes(sum((0x80 >> j) for j in range(8) if index + j < pieces)
                         for index in range(0, pieces, 8))
            self.message(b"\x05" + bits)
            while header := self.rfile.read(4):
                if len(header) != 4:
                    break
                length = struct.unpack(">I", header)[0]
                if length > 0x11000:
                    break
                data = self.rfile.read(length)
                if data[:2] == b"\x14\x03":
                    # The native client's local extension mapping uses 3 for ut_metadata.
                    head = bencode({b"msg_type": 1, b"piece": 0, b"total_size": len(self.server.info_bytes)})
                    self.message(b"\x14\x03" + head + self.server.info_bytes)
                elif data == b"\x02":
                    self.message(b"\x01")
                elif len(data) == 13 and data[0] == 6:
                    piece, begin, count = struct.unpack(">III", data[1:])
                    start = piece * 16384 + begin
                    if start + count > len(self.server.payload):
                        break
                    self.message(b"\x07" + data[1:9] + self.server.payload[start:start + count])
        except (OSError, TimeoutError):
            pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("ufd", "ffmpeg", "ffprobe", "aria2", "scratch"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    ufd, ffmpeg, probe, aria2 = (str(getattr(args, k).resolve(strict=True))
                                for k in ("ufd", "ffmpeg", "ffprobe", "aria2"))
    args.scratch.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env["PATH"] = os.path.join(os.environ.get("SystemRoot", ""), "System32") if os.name == "nt" else "/nonexistent"

    def run(command, *, expected=0, custom_env=None, cwd=None):
        p = subprocess.run(command, capture_output=True, encoding="utf-8", errors="replace",
                           timeout=55, env=custom_env, cwd=cwd)
        if p.returncode != expected:
            raise RuntimeError((command[0], p.returncode, p.stdout[-1000:], p.stderr[-1500:]))
        return p.stdout

    def packet_hashes(path, stream):
        data = json.loads(run([probe, "-v", "error", "-select_streams", stream, "-show_packets",
                               "-show_entries", "packet=data_hash", "-show_data_hash", "sha256",
                               "-of", "json", str(path)]))
        return [p["data_hash"] for p in data["packets"]]

    with tempfile.TemporaryDirectory(dir=args.scratch) as tmp:
        root = Path(tmp).resolve()
        store = root / "data"
        cli = [ufd, "--quiet", "--data-dir", str(store)]
        version = policy_version(run(cli + ["policy", "show"], custom_env=env))
        run(cli + ["policy", "accept", "--version", version], custom_env=env)

        def get(source, output, *options):
            return cli + ["get", source, "--allow-private", "--output", str(root / output), *options]

        raw = bytes((i * 17 + i // 31) % 253 for i in range(1024 * 1024)) * 5
        digest = hashlib.sha256(raw).hexdigest()
        music = root / "audio.opus"
        video = root / "hevc.mp4"
        media = root / "media"
        media.mkdir()
        run([ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=96x64:rate=10",
             "-f", "lavfi", "-i", "sine=frequency=530", "-t", "5", "-c:v", "libx264",
             "-g", "5", "-keyint_min", "5", "-sc_threshold", "0", "-c:a", "aac",
             "-hls_time", "0.5", "-hls_segment_type", "fmp4", "-hls_playlist_type", "vod",
             "-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", str(media / "piece-%02d.m4s"),
             "video.m3u8"], cwd=media)
        run([ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=96x64:rate=10",
             "-t", "1", "-c:v", "libx265", "-x265-params", "log-level=error:pools=1",
             "-tag:v", "hvc1", str(video)])
        run([ffmpeg, "-v", "error", "-f", "lavfi", "-i", "sine=frequency=360", "-t", "1",
             "-c:a", "libopus", str(music)])
        run([ffmpeg, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=96x64:rate=10",
             "-f", "lavfi", "-i", "sine=frequency=530", "-t", "1", "-c:v", "libx264",
             "-c:a", "aac", "-f", "mpegts", str(media / "part.ts")])
        ts_playlist = b"#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1.0,\npart.ts\n#EXT-X-ENDLIST\n"
        playlist = (media / "video.m3u8").read_text(encoding="utf-8")
        parts = [s for s in playlist.splitlines() if s and not s.startswith("#")]
        init_name = next(line.split('"')[1] for line in playlist.splitlines() if line.startswith("#EXT-X-MAP:"))
        compiled_media = (media / init_name).read_bytes() + b"".join((media / s).read_bytes() for s in parts)
        assert len(parts) > 6
        seed_ready = Event()
        lock = Lock()
        requests = Counter()
        contacts = Counter()
        defer_tail = True
        magnet_peer = None
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            peer_port = port.getsockname()[1]

        class Server(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def handle(self):
                try:
                    super().handle()
                except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                    pass

            def respond(self, body, mime, status=200, etag=None, headers=()):
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Content-Type", mime)
                if etag:
                    self.send_header("ETag", etag)
                for key, value in headers:
                    self.send_header(key, value)
                self.end_headers()
                if self.command != "HEAD":
                    try:
                        self.wfile.write(body)
                    except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                        pass

            def do_HEAD(self):
                self.do_GET()

            def do_GET(self):
                path = urlsplit(self.path).path
                with lock:
                    requests[(self.command, path)] += 1
                    contacts[self.client_address[0]] += 1
                if path == "/tracker":
                    if f"port={peer_port}" in self.path:
                        seed_ready.set()
                        peers = b""
                    else:
                        peers = socket.inet_aton("127.0.0.1") + (magnet_peer or peer_port).to_bytes(2, "big")
                    self.respond(bencode({b"interval": 30, b"peers": peers}), "text/plain")
                elif path == "/blocked-primary":
                    self.respond(b"", "text/plain", 503)
                elif path == "/seed.bin":
                    self.respond(raw[:196_608], "application/octet-stream")
                elif path in ("/bad/bundle/first%20file.bin", "/seed/bundle/first%20file.bin"):
                    self.respond(raw[:13_007] if path.startswith("/seed/") else bytes(13_007),
                                 "application/octet-stream")
                elif path in ("/bad/bundle/nested/dht.dat", "/seed/bundle/nested/dht.dat"):
                    self.respond(raw[13_007:35_911], "application/octet-stream")
                elif path == "/mirror.bin":
                    start, end = map(int, self.headers["Range"].removeprefix("bytes=").split("-"))
                    self.respond(raw[start:end + 1], "application/octet-stream", 206, f'"{digest}"',
                                 [("Content-Range", f"bytes {start}-{end}/{len(raw)}")])
                elif path == "/robots.txt":
                    self.respond(b"User-agent: *\nDisallow: /private", "text/plain")
                elif path == "/site":
                    page = b"""<link rel=stylesheet href='/layout.css'><main class='grid' onclick='evil()'
                        style='background-image:url(/subtle.png);border-radius:12px'>
                        <details><summary>Expand</summary><p>Offline note</p></details>
                        <a href='/second#section'>Next</a><a href='/private'>Blocked</a>
                        <img src='/picture.png'><img src='/blocked.png'><img src='/other-site.png'>
                        <script>activeJavascript()</script>
                        <iframe src='https://example.com/embed'></iframe></main>"""
                    self.respond(page, "text/html")
                elif path == "/second":
                    self.respond(b"<main id='section'><h2>Second page</h2></main>", "text/html")
                elif path == "/layout.css":
                    self.respond(b".grid {display:grid;grid-template-columns:1fr 2fr; background:url('/picture.png')}"
                                 b" .external {background:url('https://example.com/tracker.png');color:sienna}"
                                 b" .local-path {background:url('file:///C:/unrelated.png')}", "text/css")
                elif path in ("/picture.png", "/subtle.png"):
                    self.respond(b"\x89PNG\r\n\x1a\n" + bytes(16), "image/png")
                elif path == "/blocked.png":
                    self.respond(b"", "text/plain", 302, headers=[("Location", "/private/image.png")])
                elif path == "/other-site.png":
                    target = f"http://localhost:{self.server.server_port}/incorrect.png"
                    self.respond(b"", "text/plain", 302, headers=[("Location", target)])
                elif path == "/media/video.mpd":
                    segments = "".join(f'<SegmentURL media="{p}"/>' for p in parts)
                    body = (f'<MPD type="static" mediaPresentationDuration="PT5S"><Period duration="PT5S">'
                            '<AdaptationSet mimeType="video/mp4"><Representation id="v" bandwidth="1000">'
                            f'<SegmentList timescale="10" duration="5"><Initialization sourceURL="{init_name}"/>{segments}'
                            '</SegmentList></Representation></AdaptationSet></Period></MPD>').encode()
                    self.respond(body, "application/dash+xml")
                elif path == "/media/ts.m3u8":
                    self.respond(ts_playlist, "application/vnd.apple.mpegurl")
                elif path == "/media/part.ts":
                    self.respond((media / "part.ts").read_bytes(), "video/mp2t")
                elif path.startswith("/media/") and path.rsplit("/", 1)[1] in [*parts, init_name, "video.m3u8"]:
                    name = path.rsplit("/", 1)[1]
                    body = (media / name).read_bytes()
                    if defer_tail and self.command == "GET" and name in parts[5:]:
                        time.sleep(2)
                    self.respond(body, "application/octet-stream", etag='"' + hashlib.sha256(body).hexdigest() + '"')
                else:
                    self.respond(b"", "text/plain", 404)

        with ThreadingHTTPServer(("127.0.0.1", 0), Server) as server:
            Thread(target=server.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{server.server_port}"
            try:
                run(get(base + "/blocked-primary", "mirror.bin", "--mirror-url", base + "/mirror.bin",
                        "--sha256", digest, "--bind-address", "127.0.0.1"), custom_env=env)
                assert hashlib.sha256((root / "mirror.bin").read_bytes()).hexdigest() == digest
                print("PASS unavailable primary, explicit egress address and verified mirror fallback", flush=True)

                snapshot = root / "snapshot"
                result = json.loads(run(cli + ["mirror", base + "/site", "--allow-private", "--depth", "1", "--output",
                                             str(snapshot)], expected=2, custom_env=env))
                assert result["failed"] == 2
                pages = [p.read_text(encoding="utf-8") for p in snapshot.glob("page-*.html")]
                main_page = next(p for p in pages if "Offline note" in p)
                assert len(pages) == 2
                assert "grid-template-columns" in main_page and "<details>" in main_page
                assert "border-radius:12px" in main_page and "color:sienna" in main_page
                assert 'background:url("assets/' in main_page and "file:///" not in main_page
                assert requests[("GET", "/subtle.png")] >= 1
                assert "activeJavascript" not in main_page and "onclick=" not in main_page
                assert "example.com" not in main_page and "page-" in main_page and "#section" in main_page
                assert "assets/" in main_page and requests[("GET", "/private")] == 0
                assert requests[("GET", "/private/image.png")] == requests[("GET", "/incorrect.png")] == 0
                assert requests[("GET", "/blocked.png")] and requests[("GET", "/other-site.png")]
                print("PASS offline HTML structure, CSS, local attachment links and robots boundary", flush=True)

                command = get(base + "/media/video.m3u8", "resume.mp4")
                with subprocess.Popen(command, env=env, stdout=subprocess.DEVNULL) as child:
                    try:
                        deadline = time.monotonic() + 15
                        saved = []
                        while child.poll() is None and time.monotonic() < deadline:
                            for record in (store / "staging").glob("*/source.track-*.segments.json"):
                                try:
                                    saved = json.loads(record.read_text(encoding="utf-8"))["receipts"]
                                except (OSError, ValueError):
                                    continue
                                if len(saved) >= 4:
                                    job_id = record.parent.name
                                    break
                            if len(saved) >= 4:
                                break
                            time.sleep(0.025)
                        assert len(saved) >= 4 and not (root / "resume.mp4").exists()
                    finally:
                        if child.poll() is None:
                            child.kill()
                        child.wait(timeout=5)
                defer_tail = False
                with lock:
                    requests.clear()
                run(cli + ["resume", job_id, "--allow-private"], custom_env=env)
                for part in [init_name, *parts][: len(saved)]:
                    assert requests[("HEAD", f"/media/{part}")] >= 1
                    assert requests[("GET", f"/media/{part}")] == 0
                assert (root / "resume.mp4").read_bytes() == compiled_media
                run(get(base + "/media/video.mpd", "dash.mp4"), custom_env=env)
                assert (root / "dash.mp4").read_bytes() == compiled_media
                print("PASS HLS process restart and ETag-verified reuse, DASH exact output", flush=True)

                run(get(str(video), "combined.mp4", "--merge-audio", music.as_uri()), custom_env=env)
                info = json.loads(run([probe, "-v", "error", "-show_entries", "stream=codec_name",
                                       "-of", "json", str(root / "combined.mp4")]))
                assert {s["codec_name"] for s in info["streams"]} == {"hevc", "opus"}, info
                assert packet_hashes(video, "v:0") == packet_hashes(root / "combined.mp4", "v:0")
                assert packet_hashes(music, "a:0") == packet_hashes(root / "combined.mp4", "a:0")
                run(get(base + "/media/ts.m3u8", "transport-stream.mp4"), custom_env=env)
                info = json.loads(run([probe, "-v", "error", "-show_entries", "stream=codec_name",
                                       "-of", "json", str(root / "transport-stream.mp4")]))
                assert {s["codec_name"] for s in info["streams"]} == {"h264", "aac"}, info
                print("PASS native HEVC/Opus merge and MPEG-TS remux without a component directory", flush=True)

                payload = raw[:196_608]
                seed = root / "seed"
                seed.mkdir()
                (seed / "seed.bin").write_bytes(payload)
                info = {b"name": b"seed.bin", b"length": len(payload), b"private": 1, b"piece length": 16384,
                        b"pieces": b"".join(hashlib.sha1(payload[i:i + 16384]).digest()
                                            for i in range(0, len(payload), 16384))}
                torrent = root / "local.torrent"
                torrent.write_bytes(bencode({b"info": info, b"url-list": (base + "/seed.bin").encode()}))
                run(get(str(torrent), "web-single.zip", "--allow-peer-upload"), custom_env=env)
                with zipfile.ZipFile(root / "web-single.zip") as bundle:
                    assert bundle.read("seed.bin") == payload

                multi = {b"name": b"bundle", b"piece length": 16384,
                         b"files": [{b"path": [b"first file.bin"], b"length": 13_007},
                                    {b"path": [b"nested", b"dht.dat"], b"length": 22_904}],
                         b"pieces": b"".join(hashlib.sha1(raw[i:min(i + 16384, 35_911)]).digest()
                                             for i in range(0, 35_911, 16384))}
                bad = (base + "/bad/").encode()
                good = (base + "/seed/?key=fixture").encode()
                torrent.write_bytes(bencode({b"info": multi, b"url-list": [bad]}))
                damaged = subprocess.run(get(str(torrent), "rejected.zip", "--allow-peer-upload"),
                                         capture_output=True, env=env, timeout=15)
                assert damaged.returncode != 0 and not (root / "rejected.zip").exists()
                assert b"checksum mismatch" in damaged.stderr, damaged.stderr
                torrent.write_bytes(bencode({b"info": multi, b"url-list": [bad, good]}))
                run(get(str(torrent), "web-multi.zip", "--allow-peer-upload"), custom_env=env)
                with zipfile.ZipFile(root / "web-multi.zip") as bundle:
                    assert bundle.read("first file.bin") == raw[:13_007]
                    assert bundle.read("nested/dht.dat") == raw[13_007:35_911]
                print("PASS native HTTP Web Seed, cross-file pieces, checksum rejection and fallback", flush=True)

                announce = base + "/tracker"
                torrent.write_bytes(bencode({b"info": info, b"announce": announce.encode()}))
                seed_command = [aria2, "--no-conf", "--enable-dht=false", "--enable-dht6=false",
                                "--bt-enable-lpd=false", "--enable-peer-exchange=false", "--seed-time=5",
                                "--check-integrity=true", f"--listen-port={peer_port}", f"--dir={seed}", str(torrent)]
                with subprocess.Popen(seed_command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as seeder:
                    try:
                        assert seed_ready.wait(12), "test seeder did not announce"
                        run(get(str(torrent), "torrent.zip", "--allow-peer-upload"), custom_env=env)
                    finally:
                        if seeder.poll() is None:
                            seeder.terminate()
                        seeder.wait(timeout=8)
                with socketserver.ThreadingTCPServer(("127.0.0.1", 0), MetadataSeed) as fixture:
                    fixture.daemon_threads = True
                    fixture.info_bytes = bencode(info)
                    fixture.info_hash = hashlib.sha1(fixture.info_bytes).digest()
                    fixture.payload = payload
                    magnet_peer = fixture.server_address[1]
                    Thread(target=fixture.serve_forever, daemon=True).start()
                    try:
                        magnet = f"magnet:?xt=urn:btih:{fixture.info_hash.hex()}&tr={quote(announce, safe='')}"
                        run(get(magnet, "magnet.zip", "--allow-peer-upload"), custom_env=env)
                    finally:
                        fixture.shutdown()
                for name in ("torrent.zip", "magnet.zip"):
                    with zipfile.ZipFile(root / name) as bundle:
                        assert bundle.read("seed.bin") == payload
                assert not list((store / "components").iterdir())
                print("PASS native .torrent and Magnet with a real local TCP peer", flush=True)
            finally:
                server.shutdown()


if __name__ == "__main__":
    main()
