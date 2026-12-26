"""Render the actual UFD desktop in memory and run it against a loopback fixture."""

import argparse
import base64
import http.server
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("core", type=Path, help="path to the packaged ufd-cli")
    parser.add_argument("--dotnet", default="dotnet")
    parser.add_argument("--video", type=Path, help="synthetic MP4 used to check the RTX settings dialog")
    parser.add_argument("--preview-tools", type=Path, help="directory with ffmpeg and ffprobe for video preview tests without encoding")
    parser.add_argument("--rtx-components", type=Path, help="installed component directory for a real RTX encode test")
    parser.add_argument("--visual-browser", type=Path, help="Chromium executable for a real browser-to-desktop picker test")
    parser.add_argument("--live-video", type=Path, help="synthetic video for an offscreen native WebView2 run")
    parser.add_argument("--stream-video", type=Path, help="fragmented H.264 MP4 for the embedded HLS fixture")
    parser.add_argument("--node", default="node")
    parser.add_argument("--languages", action="store_true", help="exercise both translations and language persistence")
    parser.add_argument("--patch-locales", action="store_true", help="restart in installed patch languages and exercise compact layouts")
    parser.add_argument("--install-processing", action="store_true",
                        help="Windows x64 only: download the pinned FFmpeg package into the disposable test store")
    args = parser.parse_args()
    if args.rtx_components and args.preview_tools:
        parser.error("--rtx-components already includes the preview tools")
    previews = bool(args.rtx_components or args.preview_tools)
    if previews and not args.video:
        parser.error("preview and encoding tests require a synthetic --video")
    if args.stream_video and not args.live_video:
        parser.error("--stream-video requires --live-video")
    cli = args.core.resolve(strict=True)
    project = Path(__file__).resolve().with_name("desktop-headless") / "Ufd.Desktop.Headless.csproj"
    wave = base64.b64decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQIAAAAAAA==")
    range_body = threading.Event()
    opening_range = threading.Event()
    trailing_segment = threading.Event()
    responses = {
        "/index.html": ("text/html", b'<title>Materials</title><audio src="theme.wav"></audio><a download href="notes.txt">Notes</a>'),
        "/theme.wav": ("audio/wav", wave),
        "/notes.txt": ("text/plain", b"Keep this item unchecked."),
        "/slow.bin": ("application/octet-stream", b"UFD-offscreen-test" * 65536),
    }
    attachment_path = "/export-session?item=notes"
    attachment_bytes = b"UFD compatibility fixture, delivered by a generated attachment.\n"
    if args.live_video:
        responses["/"] = ("text/html", b"<title>Session test</title><p>UFD</p>")
        live = b"""<!doctype html><meta charset="utf-8"><title>Live web fixture</title>
        <style>body{font:18px sans-serif;margin:18px} #stage{margin-top:650px;min-height:600px}
        video{width:280px;height:154px;background:#24484b;display:block} button{margin-bottom:12px}</style>
        <a href="/slides.pdf">Slides</a><section id="stage"><button id="start-film">Play</button>
        <button id="export-file">Export document</button></section>
        <script>
        addEventListener('DOMContentLoaded', () => {
          const film=document.createElement('video');
          film.id='film'; film.title='Live preview'; film.src='/live-test.mp4';
          film.muted=true; film.controls=true; film.loop=true;
          document.querySelector('#stage').append(film);
          document.querySelector('#start-film').onclick=()=>film.play();
          document.querySelector('#export-file').onclick=()=>location.href='/export-session?item=notes';
        });
        </script>"""
        responses["/live.html"] = ("text/html", live)
        responses["/live-test.mp4"] = ("video/mp4", args.live_video.read_bytes())
        responses["/crawler-only.mp4"] = responses["/live-test.mp4"]
        responses["/crawler-player.html"] = ("text/html", b"""<!doctype html><title>Crawler-backed player</title>
          <meta property="og:video" content="/crawler-only.mp4"><meta property="og:video:type" content="video/mp4">
          <video id="crawler-player" width="280" height="160" style="background:#24484b" muted></video>
          <script>document.querySelector('video').src=URL.createObjectURL(new MediaSource());</script>""")
        responses[attachment_path] = ("text/plain", attachment_bytes)
    if args.stream_video:
        fragmented = args.stream_video.read_bytes()
        start = 0
        while start + 8 <= len(fragmented) and fragmented[start + 4:start + 8] != b"moof":
            size = int.from_bytes(fragmented[start:start + 4], "big")
            if size < 8 or start + size > len(fragmented):
                break
            start += size
        if fragmented[start + 4:start + 8] != b"moof":
            parser.error("--stream-video must contain MP4 fragments")
        responses["/stream-host.html"] = ("text/html", b"""<!doctype html><title>Embedded stream</title>
            <iframe src="/embedded-stream" style="width:560px;height:230px"></iframe>""")
        responses["/embedded-stream"] = ("text/html", br"""<!doctype html><title>Stream frame</title>
            <video id="stream-film" title="Nested live stream" muted autoplay controls width="320" height="180"></video>
            <script>
            const video = document.querySelector('video');
            const source = new MediaSource();
            video.src = URL.createObjectURL(source);
            source.addEventListener('sourceopen', async () => {
                const text = await (await fetch('/catalog/live')).text();
                const init = text.match(/URI="([^"]+)"/)[1];
                const segment = text.split('\n').find(line => line.startsWith('/'));
                const buffer = source.addSourceBuffer('video/mp4; codecs="avc1.42C01E"');
                const [first, rest] = await Promise.all([init, segment].map(async path =>
                    new Uint8Array(await (await fetch(path)).arrayBuffer())));
                const bytes = new Uint8Array(first.length + rest.length);
                bytes.set(first); bytes.set(rest, first.length);
                buffer.addEventListener('updateend', () => { source.endOfStream(); video.play().catch(() => {}); }, {once:true});
                buffer.appendBuffer(bytes);
            }, {once:true});
            </script>""")
        responses["/catalog/live"] = ("application/vnd.apple.mpegurl",
                                      b'#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n'
                                      b'#EXT-X-MAP:URI="/media-init"\n#EXTINF:6.0,\n/media-fragment\n#EXT-X-ENDLIST\n')
        responses["/catalog/alternate"] = responses["/catalog/live"]
        responses["/media-init"] = ("video/mp4", fragmented[:start])
        responses["/media-fragment"] = ("video/mp4", fragmented[start:])
    if args.visual_browser:
        visual_page = """<!doctype html><meta charset="utf-8"><title>Visual materials fixture</title>
        <style nonce="fixture">
        body{background:#f5f6f3;font:15px sans-serif}
        h1{margin:10px 24px;font-size:25px;color:#183739}
        article,.cover,picture,iframe,canvas,#outside{position:absolute}
        article{left:32px;top:65px}.cover{left:42px;top:186px;width:255px;height:67px;background:#d4e7ee url(/cover.svg) center/cover}
        picture{left:42px;top:270px} img{display:block;width:245px;height:61px;object-fit:cover}
        iframe{left:368px;top:60px;width:130px;height:68px;border:2px solid #b8d5d0}
        canvas{left:373px;top:196px;background:#7db7b0}
        #outside{left:543px;top:70px}
        </style>
        <h1>Field notes</h1><article></article><div class="cover" aria-label="Background"></div>
        <picture><source media="(min-width:600px)" srcset="/wide.svg"><img src="/fallback.svg" alt="Responsive"></picture>
        <iframe src="/nested.html"></iframe><canvas width="137" height="83"></canvas><a id="outside" href="/outside.pdf">Outside</a>
        <script nonce="fixture" type="application/ld+json">
        {"@type":"VideoObject","contentUrl":"/native-only.mp4"}
        </script>
        <script nonce="fixture">
        setTimeout(() => {
          const video = document.createElement("video");
          video.controls = true;
          video.preload = "none";
          video.width = 256;
          video.height = 104;
          video.setAttribute("aria-label", "Dynamic episode");
          video.dataset.hls = "/episode.m3u8";
          document.querySelector('article').attachShadow({mode:'open'}).append(video);
        }, 100);
        </script>"""
        svg = b'<svg xmlns="http://www.w3.org/2000/svg" width="540" height="140"><rect width="540" height="140" fill="#b7d8d1"/><circle cx="76" cy="70" r="43" fill="#539790"/></svg>'
        responses.update({"/visual.html": ("text/html", visual_page.encode()),
                          "/nested.html": ("text/html", b'<a download href="/inside">Nested file</a>'),
                          "/inside": ("application/octet-stream", b"A file selected inside the nested document.\n"),
                          "/cover.svg": ("image/svg+xml", svg), "/wide.svg": ("image/svg+xml", svg),
                          "/fallback.svg": ("image/svg+xml", svg),
                          "/outside.pdf": ("application/pdf", b"%PDF-1.4\n%%EOF\n")})
    if args.video:
        media_type, page = responses["/index.html"]
        media = args.video.read_bytes()
        page += b'<video src="fixture.mp4"></video><video src="long-preview.mp4"></video>'
        responses["/fixture.mp4"] = ("video/mp4", media)
        opening_limit = 8 * 1024 * 1024
        apparent_size = 128 * 1024 * 1024
        responses["/long-preview.mp4"] = (
            "video/mp4",
            media + (apparent_size - len(media)).to_bytes(4, "big") + b"free"
            + bytes(opening_limit - len(media) - 8),
        )
        if previews:
            if args.rtx_components:
                ffmpeg = next(args.rtx_components.glob("*/ffmpeg.exe"))
                ffprobe = next(args.rtx_components.glob("*/ffprobe.exe"))
            else:
                suffix = ".exe" if cli.suffix == ".exe" else ""
                ffmpeg = (args.preview_tools / ("ffmpeg" + suffix)).resolve(strict=True)
                ffprobe = (args.preview_tools / ("ffprobe" + suffix)).resolve(strict=True)
            segment = subprocess.check_output(
                [str(ffmpeg), "-v", "error", "-i", str(args.video), "-c", "copy", "-f", "mpegts", "pipe:1"]
            )
            page += b'<video src="opening.m3u8"></video>'
            manifest = (b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n"
                        + b"#EXTINF:1.0,\nopening.ts\n" * 3
                        + b"#EXTINF:1.0,\ntrailing.ts\n#EXT-X-ENDLIST\n")
            responses["/opening.m3u8"] = ("application/vnd.apple.mpegurl", manifest)
            responses["/opening.ts"] = responses["/trailing.ts"] = ("video/mp2t", segment)
        responses["/index.html"] = (media_type, page)

    class Fixture(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def handle(self):
            try:
                super().handle()
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass

        def do_GET(self):
            if self.path not in responses:
                self.send_error(404)
                return
            media_type, body = responses[self.path]
            if self.path == "/long-preview.mp4":
                if self.headers.get("Range") != f"bytes=0-{opening_limit - 1}":
                    self.send_error(416)
                    return
                self.send_response(206)
                self.send_header("Content-Type", media_type)
                self.send_header("Content-Length", str(opening_limit))
                self.send_header("Content-Range", f"bytes 0-{opening_limit - 1}/{apparent_size}")
                self.end_headers()
                opening_range.set()
                self.wfile.write(body)
                return
            if self.path == "/trailing.ts":
                trailing_segment.set()
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", "")) if self.path == "/slow.bin" else None
            start, end = (int(match[1]), int(match[2])) if match else (0, len(body) - 1)
            if not 0 <= start <= end < len(body):
                self.send_error(416)
                return
            self.send_response(206 if match else 200)
            self.send_header("Content-Type", media_type)
            self.send_header("Content-Length", str(end - start + 1))
            if self.path == attachment_path:
                self.send_header("Content-Disposition", 'attachment; filename="meeting-notes.txt"')
            if self.path == "/visual.html":
                self.send_header("Content-Security-Policy",
                                 "require-trusted-types-for 'script'; script-src 'nonce-fixture'; style-src 'nonce-fixture'")
            if self.path == "/slow.bin":
                self.send_header("ETag", '"offscreen-bin-v1"')
            if match:
                self.send_header("Content-Range", f"bytes {start}-{end}/{len(body)}")
                if end > start:
                    range_body.set()
            self.end_headers()
            if self.path == "/slow.bin":
                for offset in range(start, end + 1, 16384):
                    self.wfile.write(body[offset:min(offset + 16384, end + 1)])
                    time.sleep(.035)
            else:
                self.wfile.write(body)

    with tempfile.TemporaryDirectory(prefix="ufd-offscreen-") as tmp:
        root = Path(tmp)
        output = root / "bin"
        if previews:
            components = root / "data" / "components"
            if args.rtx_components:
                encoder = next(args.rtx_components.glob("*/NVEncC64.exe"))
                shutil.copytree(encoder.parent, components / "NVEncC64")
            (components / "ffprobe").mkdir(parents=True)
            shutil.copy2(ffprobe, components / "ffprobe" / ffprobe.name)
            (components / "ffmpeg").mkdir()
            shutil.copy2(ffmpeg, components / "ffmpeg" / ffmpeg.name)
        subprocess.run(
            [args.dotnet, "build", str(project), "-c", "Release", "--no-restore", "-warnaserror", "-o", str(output)],
            check=True, timeout=120,
        )
        shutil.copy2(cli, output / ("ufd-cli.exe" if cli.suffix == ".exe" else "ufd-cli"))
        inspector = cli.with_name("ufd-inspect.exe")
        if cli.suffix == ".exe" and inspector.is_file():
            shutil.copy2(inspector, output / inspector.name)
        if args.patch_locales:
            from fixture_policy import accept_fixture_policy
            from smoke_patches import Session
            profile=root/"data"
            args_cli=[str(cli),"--data-dir",str(profile)]
            accept_fixture_policy(args_cli)
            for locale in ("de","ja","es","zh-TW"):
                session=Session(args_cli)
                try:
                    revision=session.call()["revision"]
                    session.call(action="install",plugin="lang-"+locale.lower(),revision=revision)
                    session.call("settings",patch_language=locale)
                finally:
                    session.close()
                subprocess.run([args.dotnet,str(output/"Ufd.Desktop.Headless.dll"),
                    "--data-dir",str(profile),"--patch-locale",locale],check=True,timeout=45)
            return
        if args.install_processing:
            from fixture_policy import accept_fixture_policy
            accept_fixture_policy([str(cli), "--data-dir", str(root / "data")])
            subprocess.run([args.dotnet, str(output / "Ufd.Desktop.Headless.dll"), "--data-dir",
                            str(root / "data"), "--check-install"], check=True, timeout=300)
            assert not any((root / "data/staging").iterdir())
            return
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                command = [args.dotnet, str(output / "Ufd.Desktop.Headless.dll"), "--data-dir", str(root / "data"),
                           "--fixture-url", f"http://127.0.0.1:{server.server_port}/index.html"]
                if args.live_video:
                    command.append("--live-native")
                    if args.languages:
                        command.append("--check-languages")
                    if args.stream_video:
                        command.append("--live-stream")
                    subprocess.run(command, check=True, timeout=140)
                    assert (root / "data" / "Downloads" / "meeting-notes.txt").read_bytes() == attachment_bytes
                    assert (root / "data" / "Downloads" / "crawler-only.mp4").read_bytes() == args.live_video.read_bytes()
                    assert not list((root / "data" / "web").glob("run-*")), "temporary browser profile was not cleaned up"
                    subprocess.run([*command, "--web-reopen"], check=True, timeout=60)
                    assert not list((root / "data" / "web").glob("run-*")), "session residue after second exit"
                    if args.stream_video:
                        assert (root / "data" / "Downloads" / "Nested live stream.mp4").read_bytes() == fragmented
                    return
                if args.languages:
                    declined = root / "declined"
                    subprocess.run([args.dotnet, str(output / "Ufd.Desktop.Headless.dll"), "--data-dir",
                                    str(declined), "--check-policy-decline"], check=True, timeout=55)
                    assert not (declined / "consent.json").exists(), "Declining created a consent receipt"
                    receipt = root / "data" / "consent.json"
                    receipt.parent.mkdir(parents=True, exist_ok=True)
                    receipt.write_text(json.dumps({"version": "3", "sha256": "a" * 64, "accepted_at": 1}))
                    localized = [*command, "--check-languages"]
                    subprocess.run(localized, check=True, timeout=85)
                    accepted = receipt.read_bytes()
                    subprocess.run([*localized, "--check-language-restart"], check=True, timeout=30)
                    assert accepted == receipt.read_bytes(), "Reading settings changed the policy receipt"
                    assert (root / "data" / "Downloads" / "theme.wav").read_bytes() == wave
                    return
                if args.video:
                    command.append("--check-vsr-dialog")
                if previews:
                    command.append("--check-previews")
                if args.rtx_components:
                    command.append("--check-vsr-encode")
                if args.visual_browser:
                    command.extend(["--visual-browser", str(args.visual_browser.resolve(strict=True)),
                                    "--node", args.node, "--smoke-extension",
                                    str(Path(__file__).resolve().with_name("smoke_extension.cjs")),
                                    "--extension", str(cli.parent / "browser-extension")])
                try:
                    subprocess.run(command, check=True, timeout=125 if previews or args.visual_browser else 85)
                except subprocess.CalledProcessError:
                    for record in (root / "data" / "tasks").glob("*.json"):
                        job = json.loads(record.read_text(encoding="utf-8"))
                        print(job["phase"], job["detail"])
                    raise
                subprocess.run([*command, "--check-removed-job"], check=True, timeout=30)
                assert (root / "data" / "Downloads" / "theme.wav").read_bytes() == wave
                assert range_body.is_set(), "The packaged core did not request the download in ranges."
                assert (root / "data" / "Downloads" / "slow.bin").read_bytes() == responses["/slow.bin"][1]
                if args.visual_browser:
                    nested = responses["/inside"][1]
                    assert any(p.is_file() and p.stat().st_size == len(nested) and p.read_bytes() == nested
                               for p in (root / "data" / "Downloads").iterdir()), "The selected nested file was not saved."
                if previews:
                    assert opening_range.is_set(), "Long preview did not request its bounded range."
                    assert not trailing_segment.is_set(), "The HLS preview fetched the trailing segment."
                    for name in ("long-preview.mp4", "opening.mp4"):
                        assert not (root / "data" / "Downloads" / name).exists(), f"Preview saved {name}."
                    leftover = [p.name for p in (root / "data" / "staging").iterdir()]
                    assert not leftover, f"Stale preview or download staging data: {leftover}"
                if args.rtx_components:
                    def dimensions(path):
                        result = subprocess.check_output([str(ffprobe), "-v", "error", "-select_streams", "v:0",
                                                          "-show_entries", "stream=width,height", "-of", "json", str(path)])
                        stream, = json.loads(result)["streams"]
                        return stream["width"], stream["height"]
                    output_video = root / "data" / "Downloads" / "fixture-NVIDIA超分.mkv"
                    assert dimensions(output_video) == tuple(2 * n for n in dimensions(args.video))
                    print("PASS real NVIDIA RTX 2x output dimensions.")
                print("PASS packaged Rust core delivered the expected bytes through the offscreen UI in UltraFast mode.")
            finally:
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
