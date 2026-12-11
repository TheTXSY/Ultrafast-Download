"""Compare native page discovery and selections with both binaries isolated from optional tools."""
import argparse
from collections import Counter
import functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
from policy_fixture import policy_version
import tempfile
import threading
from urllib.parse import urlsplit
import wave


PAGES = {
    "inline": """<title>School stage</title><video id="screen"></video><script>
        const movie = '/stage.mp4';
        jwplayer('screen').setup({playlist:[{title:'Opening',sources:[
            {file:movie, label:'720p', type:'video/mp4'}, {file:'/private.mp4',drm:{licenseUrl:'/key'}}]}]});
        videojs('sound').src({src:'/theme.wav',type:'audio/wav'});
        const manifest='/hls/primary'; const hls=new Hls(); hls.loadSource(manifest);
        dashjs.MediaPlayer().create().initialize(document.querySelector('video'), '/dash/main.mpd', true);
        const example="player.src('/string-decoy.mp4')"; // player.src('/comment-decoy.mp4')
        player.src('/dynamic.mp4' + unknown);
        </script>""",
    "external": """<base href="/lesson/"><script src="/vendor/player.js"></script>
        <script src="/scripts/main.js"></script><script src="/scripts/player-setup.js"></script>
        <script src="/scripts/player-setup.js"></script><script src="/scripts/audio.js"></script>""",
    "bad-script": """<script src="/error/player.js"></script><script src="/large/player.js"></script>""",
    "music": """<script>$('#play').jPlayer("setMedia", {title:'Piano',mp3:'/piano.mp3',oga:'/piano.oga'});
        new Howl({src:['/theme.wav','/music.webm']}); new Audio('/voice.aac');</script>""",
    "cards": """<meta property="og:video" content="/playout">
        <meta property="og:video:type" content="video/mp4">
        <meta property="og:video" content="/not-media"><meta property="og:video:type" content="text/html">
        <div itemscope itemtype="https://schema.org/AudioObject"><meta itemprop="contentUrl" content="/theme.wav"></div>
        <div itemscope itemtype="https://schema.org/Person"><meta itemprop="contentUrl" content="/unrelated.mp4"></div>""",
    "article": """<title>Assembly</title><link rel="alternate" type="application/json+oembed" href="/oembed">
        <iframe src="/embed/cover-only" allowfullscreen></iframe>""",
    "embed/player": """<video><source src="/stage.mp4" type="video/mp4"></video><audio src="/theme.wav"></audio>""",
    "embed/cover-only": """<iframe src="/article" allowfullscreen></iframe>""",
    "noise": """<script>const documentation = "hls.loadSource('/decoy.m3u8')";
        // jwplayer('v').setup({file:'/decoy.mp4'});
        jwplayer('v').setup({drm:{widevine:{url:'license'}},file:'/protected.mp4'});
        const audio = new Audio(makeUrl()); tracker.src = '/ad.mp4';
        </script><link rel="alternate" type="application/json+oembed" href="/bad-provider">""",
}
EXPECTED = {
    "external": {("video","/lesson/intro.mp4"), ("audio","/lesson/song.mp3")},
    "bad-script": set(),
    "inline": {("video", "/stage.mp4"), ("audio", "/theme.wav"), ("playlist", "/hls/primary"), ("playlist", "/dash/main.mpd")},
    "music": {("audio","/piano.mp3"),("audio","/piano.oga"),("audio","/theme.wav"),("audio","/music.webm"),("audio","/voice.aac")},
    "cards": {("video", "/playout"), ("audio", "/theme.wav")},
    "article": {("video", "/stage.mp4"), ("audio", "/theme.wav")}, "noise": set(),
}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--baseline", required=True, type=Path)
    ap.add_argument("--ufd", type=Path)
    ap.add_argument("--ffmpeg", required=True, type=Path)
    ap.add_argument("--scratch", required=True, type=Path)
    opt = ap.parse_args()
    opt.scratch.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=opt.scratch) as folder:
        root = Path(folder).resolve()
        subprocess.run([str(opt.ffmpeg.resolve()), "-v", "error", "-f", "lavfi", "-i",
                        "color=blue:s=96x64:r=10", "-t", "0.5", "-c:v", "libx264", str(root/"stage.mp4")],
                       check=True, timeout=30)
        with wave.open(str(root/"theme.wav"), "wb") as audio:
            audio.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
            audio.writeframes(b"\0\0" * 800)
        counter = Counter()

        class Handler(SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                key = urlsplit(self.path).path.lstrip("/")
                counter[key] += 1
                if key in PAGES:
                    body, mime = PAGES[key].encode(), "text/html"
                elif key in ("oembed", "bad-provider"):
                    payload = {"version":"1.0", "type":"video", "title":"Assembly player",
                               "html":'<iframe src="/embed/player" allowfullscreen></iframe>'}
                    if key == "bad-provider":
                        payload["type"] = "link"
                    body, mime = json.dumps(payload).encode(), "application/json"
                elif key in ("scripts/player-setup.js", "scripts/audio.js"):
                    code = "player.src('intro.mp4');" if key.endswith("setup.js") else "new Audio('song.mp3');"
                    body, mime = code.encode(), "text/javascript; charset=utf-8"
                elif key == "error/player.js":
                    body, mime = b"new Audio('/error.mp3');", "text/html"
                elif key == "large/player.js":
                    body, mime = b"new Audio('/oversized.mp3');" + b" "*(193*1024), "text/javascript"
                elif key == "playout":
                    body, mime = (root/"stage.mp4").read_bytes(), "video/mp4"
                else:
                    return super().do_GET()
                self.send_response(200)
                self.send_header("Content-Type", mime)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        handler = functools.partial(Handler, directory=root)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            base = f"http://127.0.0.1:{server.server_port}"
            try:
                for name, exe in [("baseline", opt.baseline), ("current", opt.ufd)]:
                    if not exe:
                        continue
                    store = root/name
                    env = dict(os.environ, PATH=os.path.join(os.environ.get("SystemRoot", ""), "System32") if os.name == "nt" else "/nonexistent")

                    def cli(*args):
                        p = subprocess.run([str(exe.resolve()), "--quiet", "--data-dir", str(store), *args],
                                           env=env, capture_output=True, encoding="utf8", errors="replace", timeout=30)
                        if p.returncode:
                            raise RuntimeError(p.stderr)
                        return p.stdout

                    cli("policy", "accept", "--version", policy_version(cli("policy", "show")))
                    found = {}
                    for page, expected in EXPECTED.items():
                        counter.clear()
                        assets = json.loads(cli("resolve", base+"/"+page, "--allow-private"))["assets"]
                        media = {(a["kind"],urlsplit(a["url"]).path) for a in assets if a["kind"] in ("audio","video","playlist")}
                        found[page] = len(media & expected)
                        if name == "current":
                            assert media == expected, (page, media, expected)
                            if page == "external":
                                assert counter == {page: 1, "scripts/player-setup.js": 1, "scripts/audio.js": 1}, counter
                            if page == "bad-script":
                                assert counter == {page: 1, "error/player.js": 1, "large/player.js": 1}, counter
                            if page == "article":
                                assert all(n == 1 for n in counter.values()), counter
                                for asset in assets:
                                    if asset["kind"] not in ("audio", "video"):
                                        continue
                                    path = urlsplit(asset["url"]).path.lstrip("/")
                                    output = root / ("selected-"+path)
                                    cli("get", asset["url"], "--allow-private", "--output", str(output))
                                    assert output.read_bytes() == (root/path).read_bytes()
                    assert not list((store/"components").iterdir())
                    print(name, json.dumps(found), flush=True)
            finally:
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
