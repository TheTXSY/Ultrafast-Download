"""Exercise optional media and BitTorrent helpers with synthetic local files."""

import argparse
import contextlib
import functools
import hashlib
import http.server
import json
import pathlib
import socket
import socketserver
import subprocess
from policy_fixture import policy_version
import tempfile
import threading
import zipfile


def run(*args, cwd=None):
    process = subprocess.run(args, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if process.returncode:
        raise RuntimeError(f"{pathlib.Path(args[0]).name}: exit {process.returncode}\n{process.stdout}\n{process.stderr}")
    return process.stdout


def bencode(value):
    if isinstance(value, int):
        return f"i{value}e".encode()
    if isinstance(value, bytes):
        return str(len(value)).encode() + b":" + value
    if isinstance(value, dict):
        return b"d" + b"".join(bencode(k) + bencode(v) for k, v in sorted(value.items())) + b"e"
    if isinstance(value, list):
        return b"l" + b"".join(map(bencode, value)) + b"e"
    raise TypeError(type(value).__name__)


@contextlib.contextmanager
def serve(folder):
    class Handler(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *_args):
            pass

    handler = functools.partial(Handler, directory=folder)
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_address[1]}"
        finally:
            server.shutdown()
            thread.join()


@contextlib.contextmanager
def ftp_fixture(data):
    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            data_socket = None
            self.wfile.write(b"220 UFD test FTP\r\n")
            try:
                while line := self.rfile.readline(1000):
                    command = line.split(b" ", 1)[0].strip().upper()
                    if command == b"QUIT":
                        self.wfile.write(b"221 Goodbye\r\n")
                        break
                    if command in (b"EPSV", b"PASV"):
                        if data_socket:
                            data_socket.close()
                        data_socket = socket.create_server(("127.0.0.1", 0))
                        data_socket.settimeout(10)
                        port = data_socket.getsockname()[1]
                        answer = f"229 Entering Extended Passive Mode (|||{port}|)\r\n" if command == b"EPSV" else f"227 Entering Passive Mode (127,0,0,1,{port // 256},{port % 256})\r\n"
                    elif command == b"RETR" and data_socket:
                        self.wfile.write(b"150 Opening data connection\r\n")
                        peer, _ = data_socket.accept()
                        with peer:
                            peer.sendall(data)
                        answer = "226 Transfer complete\r\n"
                    else:
                        answer = {
                            b"USER": "331 Password required\r\n", b"PASS": "230 Logged in\r\n",
                            b"PWD": '257 "/"\r\n', b"SIZE": f"213 {len(data)}\r\n",
                            b"TYPE": "200 Type set\r\n", b"CWD": "250 Directory changed\r\n",
                        }.get(command, "502 Unsupported\r\n")
                    self.wfile.write(answer.encode())
            finally:
                if data_socket:
                    data_socket.close()

    class Server(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with Server(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"ftp://127.0.0.1:{server.server_address[1]}/fixture.bin"
        finally:
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=pathlib.Path)
    parser.add_argument("--ffmpeg-dir", type=pathlib.Path)
    parser.add_argument("--aria2-dir", type=pathlib.Path)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    suffix = ".exe" if exe.suffix.lower() == ".exe" else ""
    with tempfile.TemporaryDirectory(prefix="ufd-components-") as temp:
        working = pathlib.Path(temp)
        root = working / "UFD Files"
        fixture = working / "fixture"
        fixture.mkdir()
        cmd = [str(exe), "--data-dir", str(root), "--quiet"]
        run(*cmd, "policy", "accept", "--version", policy_version(run(*cmd, "policy", "show")))
        components = root / "components"
        for source, tools in [(args.ffmpeg_dir, ("ffmpeg", "ffprobe", "ffplay")), (args.aria2_dir, ("aria2c",))]:
            if source:
                for name in tools:
                    original = (source / (name + suffix)).resolve(strict=True)
                    target = components / original.name
                    try:
                        target.hardlink_to(original)
                    except OSError:
                        import shutil
                        shutil.copyfile(original, target)

        def download(source, target, *extra):
            out = working / target
            result = json.loads(run(*cmd, "get", str(source), "--allow-private", "--output", str(out), *extra))
            assert result[0]["phase"] == "complete" and out.stat().st_size > 0
            return out

        results = {}
        material = b"UFD transfer fixture\n" * 3000
        with ftp_fixture(material) as source:
            file = download(source, "ftp.bin", "--sha256", hashlib.sha256(material).hexdigest())
            assert file.read_bytes() == material
            results["FTP"] = file.stat().st_size

        if args.ffmpeg_dir:
            ffmpeg = str(components / ("ffmpeg" + suffix))
            ffprobe = str(components / ("ffprobe" + suffix))
            video = fixture / "source.mp4"
            audio = fixture / "sound.m4a"
            run(ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=24", "-f", "lavfi", "-i", "sine=frequency=500", "-t", "5", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "24", "-c:a", "aac", str(video))
            run(ffmpeg, "-hide_banner", "-loglevel", "error", "-i", str(video), "-vn", "-c:a", "copy", str(audio))
            run(ffmpeg, "-hide_banner", "-loglevel", "error", "-i", str(video), "-c", "copy", "-hls_time", "1", "-hls_playlist_type", "vod", str(fixture / "video.m3u8"))
            run(ffmpeg, "-hide_banner", "-loglevel", "error", "-i", str(video), "-c", "copy", "-f", "dash", "-seg_duration", "1", "video.mpd", cwd=fixture)
            with serve(fixture) as base:
                outputs = {
                    "HLS": download(base + "/video.m3u8", "hls.mp4"),
                    "DASH": download(base + "/video.mpd", "dash.mp4"),
                    "MP3 clip": download(video, "clip.mp3", "--audio", "--clip", "1", "3"),
                    "MP4 clip": download(video, "clip.mp4", "--clip", "1", "3"),
                    "stream-copy merge": download(base + "/source.mp4", "merge.mp4", "--merge-audio", base + "/sound.m4a"),
                }
            for kind, output in outputs.items():
                seconds = float(run(ffprobe, "-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1", str(output)).strip())
                expected = 2 if "clip" in kind else 5
                assert abs(seconds - expected) < 0.3, (kind, seconds)
                results[kind] = round(seconds, 3)

        if args.aria2_dir:
            content = b"authorized local torrent fixture\n" * 3000
            resource = fixture / "seed.bin"
            resource.write_bytes(content)
            size = 16_384
            pieces = b"".join(hashlib.sha1(content[i : i + size]).digest() for i in range(0, len(content), size))
            with serve(fixture) as base:
                torrent = working / "sample.torrent"
                torrent.write_bytes(bencode({b"url-list": [(base + "/seed.bin").encode()], b"info": {b"name": b"seed.bin", b"length": len(content), b"piece length": size, b"pieces": pieces}}))
                output = download(torrent, "torrent.zip", "--allow-peer-upload")
                with zipfile.ZipFile(output) as bundle:
                    assert bundle.read("seed.bin") == content
                results["BitTorrent local web seed"] = len(content)
        print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
