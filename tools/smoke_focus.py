"""Exercise In Focus against disposable local assets, the real CLI and desktop pipe."""
import argparse
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
from contextlib import contextmanager

from fixture_policy import accept_fixture_policy

SUBS = """WEBVTT

00:00:01.000 --> 00:00:03.000
Opening

00:00:08.000 --> 00:00:10.000
<em>Au bord de la mer</em>

00:00:10.300 --> 00:00:13.000
下一句
"""


def command(*args, **kwargs):
    return subprocess.check_output([str(x) for x in args], timeout=90, **kwargs)


def make_media(root, ffmpeg):
    (root / "lines.vtt").write_text(SUBS, encoding="utf-8")
    (root / "index.html").write_text(
        '<title>冬日海岸 · 演讲素材</title><video poster="sea.jpg"><source src="film.mp4" label="原画">'
        '<track src="lines.vtt" srclang="fr"></video><audio src="music.m4a"></audio>'
        '<div class="related"><video src="tail.mp4"></video></div>'
        '<a download href="notes.txt">notes.txt</a>', encoding="utf-8")
    (root / "second.html").write_text(
        '<title>第二个网站</title><a download href="notes.txt">notes.txt</a>', encoding="utf-8")
    (root / "long.html").write_text(
        '<title>Long film</title><video src="long.mp4"></video>', encoding="utf-8")
    (root / "notes.txt").write_text("Notes from the second site", encoding="utf-8")
    def make(*args):
        command(ffmpeg, "-nostdin", "-v", "error", "-threads", 2, *args, cwd=root)
    make("-f", "lavfi", "-i", "testsrc2=size=320x180:rate=24:duration=16",
         # A chirp gives each moment its own fingerprint. A duration check alone
         # would miss shifting an independently rebased audio track by a GOP.
         "-f", "lavfi", "-i", "aevalsrc=0.25*sin(2*PI*(220*t+40*t*t)):s=48000:d=16",
         "-c:v", "libx264", "-threads", 2, "-preset", "veryfast", "-g", 48, "-sc_threshold", 0,
         "-c:a", "aac", "-movflags", "+faststart", "film.mp4")
    make("-i", "film.mp4", "-c", "copy", "tail.mp4")
    shutil.copy2(root / "film.mp4", root / "play")
    make("-ss", 1, "-i", "film.mp4", "-frames:v", 1, "-update", 1, "sea.jpg")
    make("-i", "film.mp4", "-i", "lines.vtt", "-c", "copy", "-c:s", "mov_text", "words.mp4")
    make("-i", "film.mp4", "-map", "0:v", "-c", "copy", "silent.mp4",
         "-map", "0:a", "-c", "copy", "music.m4a")
    make("-i", "film.mp4", "-c", "copy", "-f", "hls", "-hls_time", "2", "-hls_list_size", "0",
         "-hls_segment_filename", "part%d.ts", "film.m3u8")
    make("-i", "film.mp4", "-map", "0:v", "-c", "copy", "-f", "dash", "-seg_duration", "2",
         "-use_timeline", "1", "-use_template", "1", "film.mpd")
    make("-stream_loop", 4, "-i", "film.mp4", "-c", "copy", "long.mp4")
    (root / "refresh.html").write_text('<video src="film.mp4?token=new"></video>', encoding="utf-8")


def split_manifests(root, ffmpeg):
    def make(*args):
        command(ffmpeg, "-nostdin", "-v", "error", "-i", "film.mp4", "-c", "copy", *args, cwd=root)
    for prefix in ("v", "a"):
        make("-map", "0:" + prefix, "-f", "hls", "-hls_segment_type", "fmp4",
             "-hls_fmp4_init_filename", prefix + "-init.mp4", "-hls_time", 2,
             "-hls_list_size", 0, "-hls_segment_filename", prefix + "-%d.m4s", prefix + ".m3u8")
    (root / "pair.m3u8").write_text(
        '#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="sound",NAME="Music",DEFAULT=YES,URI="a.m3u8"\n'
        '#EXT-X-STREAM-INF:BANDWIDTH=500000,AUDIO="sound"\nv.m3u8\n', encoding="utf-8")
    make("-map", "0:v", "-map", "0:a", "-f", "dash", "-seg_duration", 2,
         "-use_timeline", 1, "-use_template", 1,
         "-init_seg_name", "pair-$RepresentationID$.mp4",
         "-media_seg_name", "part-$RepresentationID$-$Number$.m4s", "pair.mpd")


@contextmanager
def site(root):
    requests = []
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            name = self.path.split("?")[0].lstrip("/")
            if self.path.endswith("?token=old"):
                self.send_error(410)
                return
            path = root / name
            if path.parent != root or not path.is_file():
                self.send_error(404)
                return
            body = path.read_bytes()
            total = len(body)
            offset, last = 0, total - 1
            if "Range" in self.headers:
                a, b = self.headers["Range"].split("=")[1].split("-")
                offset, last = int(a), min(last, int(b or last))
                body = body[offset:last + 1]
                self.send_response(206)
                self.send_header("Content-Range", f"bytes {offset}-{last}/{total}")
            else:
                self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            if name.endswith(".html"):
                self.send_header("Content-Type","text/html; charset=utf-8")
            changed = self.path.endswith("?drift") and "If-Range" in self.headers
            etag = '"fixture-v2"' if changed else '"fixture-v1"'
            self.send_header("ETag", 'W/' + etag if self.path.endswith("?weak") else etag)
            self.end_headers()
            requests.append((name, len(body)))
            self.wfile.write(body)

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield "http://127.0.0.1:%d/" % server.server_port, requests
        finally:
            server.shutdown()
            worker.join()


def session(cli, base):
    with subprocess.Popen([*cli, "desktop-session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8") as child:
        seq = 0
        def call(op, **args):
            nonlocal seq
            seq += 1
            child.stdin.write(json.dumps(dict(op=op, id=seq, local=True, **args)) + "\n")
            child.stdin.flush()
            while True:
                line = child.stdout.readline()
                assert line, ("desktop pipe closed", op)
                msg = json.loads(line)
                if msg.get("id") == seq:
                    assert "error" not in msg, (op, msg.get("error"))
                    return msg.get("value")
        try:
            def asset(name, kind="video"):
                return dict(url=base + name, title=name, kind=kind)
            info = call("focus-open", visit=1, asset=asset("words.mp4"), start=0)
            assert info["subtitles"] and info["audio"] and info["fps"] == 24, info
            film = call("focus-film", visit=1, start=0, end=16)
            wave = call("focus-wave", visit=1, start=0, end=16)
            assert len(film) == 8 and len(set(film)) >= 6
            assert len(wave) == 256 and max(wave) > 5
            frame = call("focus-frame", visit=1, start=9.5)
            assert frame.startswith("iVBOR") and len(frame) > 1024
            assert len(call("focus-play", visit=1, start=3, end=4)) == 12
            for cues in (call("focus-captions", visit=1),
                         call("focus-sidecar", visit=1, asset=asset("lines.vtt", "file"))):
                assert len(cues) == 3 and cues[1]["start"] == 8 and "mer" in cues[1]["text"], cues
            call("focus-close", visit=1)
            dual = asset("silent.mp4")
            dual["companion_audio"] = base + "music.m4a"
            info = call("focus-open", visit=2, asset=dual, start=0)
            assert info["video"] and info["audio"], info
            # An old stop may arrive after a new editor is already active.
            call("focus-stop", visit=1, playback=20)
            call("focus-stop", visit=2, playback=2)
            # An earlier listen arriving late must not launch an audio process.
            call("focus-listen", visit=2, playback=1, start=0, end=-1)
            assert max(call("focus-wave", visit=2, start=5, end=7)) > 5
            call("focus-close", visit=2)
            for visit, name in enumerate(("film.m3u8", "film.mpd"), 3):
                info = call("focus-open", visit=visit, asset=asset(name, "playlist"), start=9)
                assert info["from"] == 8 and 15.9 < info["duration"] < 16.2, info
                assert call("focus-frame", visit=visit, start=9.5).startswith("iVBOR")
                call("focus-close", visit=visit)
            info = call("focus-open", visit=5, asset=asset("film.mp4?token=old"),
                        page=base + "refresh.html", start=0)
            assert info["video"] and info["audio"], info
            call("focus-close", visit=5)
            info = call("focus-open", visit=6, asset=asset("long.mp4"), start=36.25)
            assert 34 < info["from"] <= 36.25 and 66 < info["to"] < 67 and 79 < info["duration"] < 81, info
            assert len(call("focus-film", visit=6, start=36.25, end=66.25)) == 8
            assert len(call("focus-wave", visit=6, start=36.25, end=66.25)) == 256
            call("focus-close", visit=6)
            print("PASS desktop film strip, real waveform, 12 fps loop, frame, sidecar, embedded, split audio and manifest seeks")
        finally:
            child.stdin.close()
            child.wait(10)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("ufd", type=Path)
    parser.add_argument("--ffmpeg", type=Path, default=shutil.which("ffmpeg"), required=not shutil.which("ffmpeg"))
    parser.add_argument("--scratch", type=Path)
    parser.add_argument("--dotnet", help="also exercise the Avalonia editor headlessly")
    parser.add_argument("--ui-only", action="store_true")
    parser.add_argument("--focus-language", choices=("zh-CN", "en", "fr"), default="zh-CN")
    args = parser.parse_args()
    ffmpeg = args.ffmpeg.resolve(strict=True)
    ffprobe = ffmpeg.with_name("ffprobe" + ffmpeg.suffix)
    os.environ["PATH"] = str(ffmpeg.parent) + os.pathsep + os.environ["PATH"]
    with tempfile.TemporaryDirectory(prefix="in-focus-", dir=args.scratch) as temp:
        root = Path(temp).resolve()
        cli = [str(args.ufd.resolve(strict=True)), "--data-dir", str(root / "data")]
        accept_fixture_policy(cli)
        if args.dotnet:
            (root / "data/settings.toml").write_text(
                f'interface_language = "{args.focus_language}"\n', encoding="utf-8")
            os.environ["UFD_TEST_FOCUS_LANGUAGE"] = args.focus_language
        make_media(root, ffmpeg)

        def rgb(path, at):
            return command(ffmpeg, "-nostdin", "-v", "error", "-ss", at, "-i", path,
                           "-frames:v", 1, "-vf", "scale=80:45", "-pix_fmt", "rgb24", "-f", "rawvideo", "-")

        reference = rgb(root / "film.mp4", 9)
        def frequency(path, at):
            # Decode from the beginning so an MP3 reservoir is populated before analysis.
            pcm = command(ffmpeg, "-nostdin", "-v", "error", "-i", path, "-ss", at, "-t", "0.5",
                          "-vn", "-ac", 1, "-ar", 8000, "-f", "u8", "-")
            assert len(pcm) > 3900
            return 2 * sum(a < 128 <= b for a, b in zip(pcm, pcm[1:]))

        def reject(name, source, start, *extra):
            dest = root / f"bad-{name}.mp4"
            result = subprocess.run([*cli, "--quiet", "get", str(source), "--allow-private",
                                     "--clip", str(start), str(start+2), "--export", "video",
                                     "-o", str(dest), *extra], stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, timeout=40)
            assert result.returncode != 0 and not dest.exists(), (name, result.stdout, result.stderr)
            print("PASS refused", name)

        def check(name, source, kind, ext, *args, audio=False, expected=reference):
            dest = root / f"out-{name}.{ext}"
            command(*cli, "--quiet", "get", source, "--allow-private", "--clip", 9, 11, "--export", kind,
                    "-o", dest, *args)
            assert dest.stat().st_size, name
            if kind == "subtitles":
                sub = dest.read_text(encoding="utf-8")
                assert "00:00:00,000 --> 00:00:01,000" in sub and "下一句" in sub and "Opening" not in sub, sub
            elif kind == "frame":
                assert dest.read_bytes()[:8] == b"\x89PNG\r\n\x1a\n"
            else:
                meta = json.loads(command(ffprobe, "-v", "error", "-show_entries",
                                          "format=duration:stream=codec_type", "-of", "json", dest))
                assert abs(float(meta["format"]["duration"]) - 2) < .1, (name, meta)
                tracks = [s["codec_type"] for s in meta["streams"]]
                assert ("audio" in tracks) == audio and ("video" in tracks) == (kind != "audio"), (name, tracks)
                if audio:
                    hz = frequency(dest, .5)
                    assert abs(hz - 1000) <= 8, (name, hz)
                if kind == "video":
                    frame = rgb(dest, 0)
                    assert len(expected) == len(frame) == 80 * 45 * 3
                    mae = sum(abs(a - b) for a, b in zip(frame, expected)) / len(frame)
                    assert mae < 4, (name, mae)
            digest = hashlib.sha256(dest.read_bytes()).hexdigest()
            print("PASS", name, dest.stat().st_size, digest[:12])

        with site(root) as (base, requests):
            if args.dotnet:
                output = root/"bin"
                project = Path(__file__).resolve().parent/"desktop-headless"/"Ufd.Desktop.Headless.csproj"
                subprocess.run([args.dotnet, "build", project, "--no-restore", "-c", "Release", "-o", output, "-warnaserror"], check=True, timeout=120)
                cli_path = Path(cli[0])
                shutil.copy2(cli_path, output/("ufd-cli" + cli_path.suffix))
                worker = cli_path.with_name("ufd-inspect.exe")
                if worker.is_file():
                    shutil.copy2(worker, output/worker.name)
                subprocess.run([args.dotnet, output/"Ufd.Desktop.Headless.dll", "--data-dir", cli[2],
                                "--fixture-url", base+"index.html", "--in-focus"], check=True, timeout=130)
                portions = [n for name, n in requests if name == "long.mp4"]
                full = (root / "long.mp4").stat().st_size
                assert portions and max(portions) < full and sum(portions) < 2 * full, (full, portions)
                print("PASS full-scale view and late zoom used only ranges", sum(portions), "of", full)
                for index, seconds in [(1, 2.958), (2, 2.0)]:
                    dest = root / "data" / "Downloads" / "speech" / f"海边-{index:02d}.mp4"
                    duration = float(command(ffprobe, "-v", "error", "-show_entries", "format=duration",
                                             "-of", "csv=p=0", dest))
                    assert abs(duration - seconds) < .06, (index, duration)
                leftover = [p.relative_to(root) for p in (root/"data/staging").rglob("*") if p.is_file()]
                assert not leftover, ("staging not clean", leftover)
                if args.ui_only:
                    return
            elif args.ui_only:
                parser.error("--ui-only requires --dotnet")
            split_manifests(root, ffmpeg)
            def packets(path, stream):
                return json.loads(command(ffprobe, "-v", "error", "-select_streams", stream,
                    "-show_entries", "packet=pts_time,dts_time,data_hash", "-show_data_hash", "sha256",
                    "-of", "json", path))["packets"]
            for name in ("pair.m3u8", "pair.mpd"):
                # fMP4 HLS carries an intentional video lead-in. Use its own
                # presentation clock, not the earlier flat MP4's first PTS.
                full = root / ("complete-" + name + ".mp4")
                command(*cli, "--quiet", "get", base + name, "--allow-private", "-o", full,
                        env={**os.environ, "PATH": os.path.join(os.environ.get("SystemRoot", ""), "System32")
                             if os.name == "nt" else "/nonexistent"})
                for stream in ("v", "a"):
                    before = packets(root / "film.mp4", stream)
                    after = packets(full, stream)
                    assert len(before) == len(after), (name, stream, len(before), len(after))
                    for p, q in zip(before, after):
                        assert p["data_hash"] == q["data_hash"], (name, stream, p, q)
                        for clock in ("pts_time", "dts_time"):
                            delta = float(q[clock]) - float(p[clock])
                            shift = (2 / 24 if stream == "v" else 1024 / 48000) if name.endswith("m3u8") else 0.
                            assert abs(delta - shift) < .00001, (name, stream, clock, delta, shift)
                requests.clear()
                check(name, base + name, "video", "mp4", audio=True,
                      expected=rgb(root / name, 9) if name.endswith(".m3u8") else reference)
                parts = [part for part, size in requests if part.endswith(".m4s")]
                if name.endswith(".m3u8"):
                    assert set(parts) == {"v-4.m4s", "v-5.m4s", "a-4.m4s", "a-5.m4s"}, parts
                else:
                    assert set(parts) == {f"part-{track}-{n}.m4s" for track in (0,1) for n in (5,6)}, parts
                assert len(parts) == 4, parts
                print("PASS split manifest", name, parts, flush=True)
            check("frame", root / "film.mp4", "frame", "png")
            check("gif", root / "film.mp4", "gif", "gif")
            check("mp3", root / "film.mp4", "audio", "mp3", audio=True)
            check("sidecar", root / "lines.vtt", "subtitles", "srt")
            check("embedded", root / "words.mp4", "subtitles", "srt")
            requests.clear()
            check("av", base + "silent.mp4", "video", "mp4", "--merge-audio", base + "music.m4a", audio=True)
            for track in ("silent.mp4", "music.m4a"):
                assert sum(n for name, n in requests if name == track) < (root / track).stat().st_size * .5, requests
            check("dash-av", base + "film.mpd", "video", "mp4", "--merge-audio", base + "music.m4a", audio=True)
            for mp4 in ("film.mp4", "tail.mp4", "play"):
                requests.clear()
                check("mp4-" + mp4, base + mp4, "video", "mp4", audio=True)
                used = sum(size for _, size in requests)
                full = (root / mp4).stat().st_size
                assert used < full * .5, (mp4, requests)
                print("PASS indexed", mp4, used, "of", full)
            for mode in ("weak", "hash"):
                requests.clear()
                payload = (root / "film.mp4").read_bytes()
                extra = ("--sha256", hashlib.sha256(payload).hexdigest()) if mode == "hash" else ()
                check("fallback-" + mode, base + "film.mp4?" + mode, "video", "mp4", *extra, audio=True)
                assert sum(size for _, size in requests) >= len(payload), (mode, requests)
            requests.clear()
            check("hls", base + "film.m3u8", "video", "mp4", audio=True)
            assert {n for n, _ in requests if n.endswith(".ts")} == {"part4.ts", "part5.ts"}, requests
            requests.clear()
            check("dash", base + "film.mpd", "video", "mp4")
            assert len({n for n, _ in requests if n.startswith("chunk-")}) == 2, requests
            session(cli, base)
        assert not any(path.is_file() for path in (root / "data/staging").rglob("*")), "leaked working files"
        with site(root) as (base, requests):
            reject("empty-video", root / "film.mp4", 55)
            reject("range-validator", base + "film.mp4?drift", 9)
            reject("clip-budget", base + "film.mp4", 9, "--max-bytes", "100000")
        print("PASS staging clean")


if __name__ == "__main__":
    main()
